use crate::{
    desktop::{self, Desktop, ScreenMode},
    codec::{CaptureSink, Captured, Encoder, EncoderSettings},
    native::{self, monotonic_us},
    screen::{Encoding, Screen, Work},
    Args,
};
use anyhow::{Context, Result};
use slip_net::{quinn::Connection, Identity};
use slip_proto::{
    audio, tiles::Packer, Auth, ClientMsg, Codec, CursorImage, FrameHeader, RejectKind, ServerMsg, Settings, StreamInfo, MAX_SCREENS,
};
use std::{
    sync::{atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed}, Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

/// The outer `None` means the desktop has not said yet; the inner one hides the cursor.
type Shape = Option<Option<CursorImage>>;

/// Where a desktop puts what it shows, one [`Sink`] per screen.
#[derive(Clone)]
pub struct Sinks {
    screens: Vec<Arc<Screen>>,
    cursor: Arc<watch::Sender<Shape>>,
    /// The screen the pointer was last on, as only that one knows its shape.
    pointer: Arc<AtomicUsize>,
}

impl Sinks {
    pub fn on(&self, screen: usize) -> Sink {
        Sink { all: self.clone(), index: screen.min(self.screens.len() - 1) }
    }
}

/// Sends one screen's pictures and cursor shapes on to the rest of the host.
#[derive(Clone)]
pub struct Sink {
    all: Sinks,
    index: usize,
}

impl CaptureSink for Sink {
    fn frame(&mut self, f: Captured<'_>) {
        self.all.screens[self.index].update(&f);
    }
    fn cursor(&mut self, c: Option<CursorImage>) {
        // A screen the pointer has left reports it as hidden.
        if c.is_some() {
            self.all.pointer.store(self.index, Relaxed);
        } else if self.all.pointer.load(Relaxed) != self.index {
            return;
        }
        self.all.cursor.send_if_modified(|old| {
            let new = Some(c);
            let changed = *old != new;
            if changed {
                *old = new;
            }
            changed
        });
    }
}

#[derive(Default)]
struct Stats {
    frames: u32,
    bytes: usize,
    exact_bytes: usize,
    encode_ms: Vec<f32>,
}

struct Viewer {
    id: u64,
    conn: Connection,
    audio: bool,
}

/// What the desktop should be, kept for when it has to be opened again.
#[derive(Clone, PartialEq)]
struct Wanted {
    screens: Vec<ScreenMode>,
    fps: u32,
}

/// Shared by every part of the host.
pub struct Host {
    screens: Vec<Arc<Screen>>,
    viewer: Mutex<Option<Viewer>>,
    next_viewer: AtomicU64,
    stats: Mutex<Stats>,
    info: Mutex<StreamInfo>,
    wanted: Mutex<Wanted>,
    /// Ways into the desktop being shared. They lead nowhere while there is none.
    mode: Mutex<std::sync::mpsc::Sender<Wanted>>,
    input: Mutex<mpsc::UnboundedSender<ClientMsg>>,
    paste: Mutex<mpsc::UnboundedSender<String>>,
    /// The newest text copied on the desktop.
    copied: Arc<watch::Sender<Arc<str>>>,
    cursor: watch::Receiver<Shape>,
    args: Args,
}

impl Host {
    fn viewer(&self) -> std::sync::MutexGuard<'_, Option<Viewer>> {
        self.viewer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn conn(&self, viewer: u64) -> Option<Connection> {
        self.viewer().as_ref().filter(|v| v.id == viewer).map(|v| v.conn.clone())
    }

    fn fps(&self, s: &Settings) -> u32 {
        if s.fps == 0 { self.args.fps } else { s.fps.min(self.args.fps) }
    }

    /// Asks the desktop for screens and for the refresh rate the viewer can use, and sends the viewer those screens.
    fn request_mode(&self, viewer: u64, screens: Option<Vec<ScreenMode>>, settings: &Settings) {
        let max = self.info.lock().unwrap_or_else(|e| e.into_inner()).max_screens as usize;
        let mut m = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut new) = screens.filter(|s| !s.is_empty()) {
            new.truncate(max);
            slip_proto::tidy_screens(&mut new);
            if self.args.fixed_size {
                // The number may change, the sizes not.
                for (n, old) in new.iter_mut().zip(&m.screens) {
                    *n = *old;
                }
            }
            m.screens = new;
        }
        m.fps = self.fps(settings);
        let _ = self.mode.lock().unwrap_or_else(|e| e.into_inner()).send(m.clone());
        for (i, s) in self.screens.iter().enumerate() {
            match (i < m.screens.len(), s.has(viewer)) {
                (true, false) => s.attach(viewer, *settings),
                (false, true) => s.detach(viewer),
                _ => {}
            }
        }
    }

    pub fn info(&self) -> StreamInfo {
        self.info.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn send_input(&self, m: ClientMsg) {
        let _ = self.input.lock().unwrap_or_else(|e| e.into_inner()).send(m);
    }

    fn encoder_settings(&self, s: &Settings, threads: u32) -> EncoderSettings {
        let mbps = if s.bitrate_mbps == 0 { self.args.bitrate_mbps } else { s.bitrate_mbps.min(self.args.bitrate_mbps) };
        EncoderSettings {
            fps: self.fps(s),
            threads,
            max_kbps: mbps * 1000,
            // Quality 1 to 100 becomes x264's CRF 40 to 10. Lower is sharper.
            quality: 40.0 - f32::from(s.quality.clamp(1, 100)) * 0.3,
        }
    }
}

/// Hands an open desktop to threads of its own. The receiver gets the reason once it stops being shared.
fn attach(host: &Arc<Host>, desktop: Desktop, sinks: &Sinks, again: bool) -> Result<mpsc::Receiver<Result<()>>> {
    let (done_tx, done) = mpsc::channel::<Result<()>>(4);
    let spawn = |name: &str, f: Box<dyn FnOnce() -> Result<()> + Send>| {
        let tx = done_tx.clone();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            let _ = tx.blocking_send(f());
        })
    };
    {
        let mut i = host.info.lock().unwrap_or_else(|e| e.into_inner());
        (i.max_screens, i.desktop) = (desktop.max_screens as u32, desktop.name.clone().into());
    }
    let (capture, sinks) = (desktop.capture, sinks.clone());
    spawn("capture", Box::new(move || {
        capture(sinks)?;
        anyhow::bail!("the desktop stopped sharing its screen")
    }))?;
    let (input, input_rx) = mpsc::unbounded_channel();
    let run_input = desktop.input;
    spawn("input", Box::new(move || run_input(input_rx)))?;
    if !host.args.no_clipboard {
        let (paste, paste_rx) = mpsc::unbounded_channel();
        let (run, copied) = (desktop.clipboard, host.copied.clone());
        std::thread::Builder::new().name("clipboard".into()).spawn(move || {
            // Without it everything else still works.
            if let Err(e) = run(paste_rx, Arc::new(move |t| drop(copied.send_replace(t.into())))) {
                eprintln!("the clipboard is not shared: {e:#}");
            }
        })?;
        *host.paste.lock().unwrap_or_else(|e| e.into_inner()) = paste;
    }
    let (mode, mode_rx) = std::sync::mpsc::channel::<Wanted>();
    let mut set_mode = desktop.set_mode;
    std::thread::Builder::new().name("mode".into()).spawn(move || {
        let mut last = None;
        let mut next = mode_rx.recv().ok();
        let mut tries = 0;
        while let Some(m) = next.take() {
            let newer = mode_rx.try_iter().last();
            if newer.is_some() {
                (next, tries) = (newer, 0);
                continue;
            }
            if last.as_ref() != Some(&m) {
                let sizes = || m.screens.iter().map(|s| format!("{}x{}", s.width, s.height)).collect::<Vec<_>>().join(" + ");
                match set_mode(&m.screens, m.fps) {
                    Ok(()) => last = Some(m),
                    // A desktop that was just opened may not be ready yet.
                    Err(e) if tries < 10 => {
                        if tries == 0 {
                            eprintln!("trying {} again: {e:#}", sizes());
                        }
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(200));
                        next = Some(m);
                        continue;
                    }
                    Err(e) => eprintln!("could not change to {} at {} Hz: {e:#}", sizes(), m.fps),
                }
            }
            tries = 0;
            next = mode_rx.recv().ok();
        }
    })?;
    if again {
        let _ = mode.send(host.wanted.lock().unwrap_or_else(|e| e.into_inner()).clone());
    }
    // Replacing the old ends lets the previous desktop's threads finish.
    *host.input.lock().unwrap_or_else(|e| e.into_inner()) = input;
    *host.mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    Ok(done)
}

async fn open(args: &Args) -> Result<Desktop> {
    #[cfg(target_os = "linux")]
    if let Some(control) = &args.qemu {
        // With the service, viewers come only while it runs.
        let desktop = desktop::qemu::open(control, args.inner.is_none()).await?;
        if args.inner.is_some() {
            crate::service::become_nobody()?;
        }
        return Ok(desktop);
    }
    desktop::open(args.fps).await
}

/// Opens the desktop again after its sharing ended, for example with GNOME's stop button.
async fn reopen(args: &Args) -> Result<Desktop> {
    let mut tries = 0;
    loop {
        // A desktop that is shutting down needs a moment to do so.
        tokio::time::sleep(Duration::from_millis(700)).await;
        match open(args).await {
            Ok(d) => return Ok(d),
            Err(e) if tries == 5 => return Err(e.context("the desktop is gone")),
            Err(_) => tries += 1,
        }
    }
}

/// Where viewers come from.
pub enum Door {
    /// Anyone on the network, with this identity.
    Network(Identity),
    /// Those the system's own host has let in. Each comes with an open socket.
    #[cfg(target_os = "linux")]
    Inner(std::os::unix::net::UnixListener),
}

pub fn host_name() -> String {
    #[cfg(windows)]
    return std::env::var("COMPUTERNAME").unwrap_or_default();
    #[cfg(not(windows))]
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string()
}

pub async fn run(args: Args, door: Door) -> Result<()> {
    let mut desktop = open(&args).await?;
    let name = desktop.name.clone();
    let screens: Vec<_> = (0..MAX_SCREENS).map(|_| Arc::new(Screen::new(args.max_in_flight, args.fps))).collect();
    let (cursor_tx, cursor) = watch::channel(None);
    let sinks = Sinks { screens: screens.clone(), cursor: Arc::new(cursor_tx), pointer: Default::default() };
    let threads = args.threads.unwrap_or_else(|| {
        // Leave a core for the desktop itself. More than four slices costs quality and gains little.
        std::thread::available_parallelism().map_or(1, |n| n.get() as u32).saturating_sub(1).clamp(1, 4)
    });
    let host = Arc::new(Host {
        screens,
        viewer: Mutex::new(None),
        next_viewer: AtomicU64::new(1),
        stats: Mutex::default(),
        info: Mutex::new(StreamInfo { max_fps: args.fps, codec: Codec::H264, max_screens: 1, host: host_name(), desktop: String::new() }),
        wanted: Mutex::new(Wanted { screens: desktop.screens.clone(), fps: args.fps.min(60) }),
        mode: Mutex::new(std::sync::mpsc::channel().0),
        input: Mutex::new(mpsc::unbounded_channel().0),
        paste: Mutex::new(mpsc::unbounded_channel().0),
        copied: Arc::new(watch::channel("".into()).0),
        cursor,
        args,
    });
    let mut keep = std::mem::replace(&mut desktop.keep, Box::new(()));
    let sizes = desktop.screens.iter().map(|s| format!("{}x{}", s.width, s.height)).collect::<Vec<_>>().join(" + ");
    let mut done = attach(&host, desktop, &sinks, false)?;
    let (encoder_tx, mut encoder_done) = mpsc::channel(MAX_SCREENS);
    for i in 0..MAX_SCREENS {
        let (h, rt, tx) = (host.clone(), tokio::runtime::Handle::current(), encoder_tx.clone());
        std::thread::Builder::new().name(format!("encode {i}")).spawn(move || {
            let _ = tx.blocking_send(encode_loop(&h, i, threads, &rt));
        })?;
    }
    if !host.args.no_audio {
        let h = host.clone();
        // Sound is a nicety: without it everything else still works.
        std::thread::Builder::new().name("audio".into()).spawn(move || {
            if let Err(e) = audio_loop(&h) {
                eprintln!("no sound: {e:#}");
            }
        })?;
    }

    let (viewers_tx, mut viewers) = mpsc::channel::<slip_net::Accepted>(4);
    let endpoint;
    match door {
        Door::Network(id) => {
            let e = slip_net::listen((host.args.bind, host.args.port).into(), &id)?;
            eprintln!("ready on {}: {name}, {sizes}, up to {} FPS, {threads} encoder threads", e.local_addr()?, host.args.fps);
            endpoint = Some(e.clone());
            let (id, host) = (Arc::new(id), host.clone());
            tokio::spawn(async move {
                while let Some(incoming) = e.accept().await {
                    let (id, host, tx) = (id.clone(), host.clone(), viewers_tx.clone());
                    tokio::spawn(async move {
                        match let_in(incoming, &id, &host).await {
                            Ok(a) => drop(tx.send(a).await),
                            Err(e) => eprintln!("viewer: {e:#}"),
                        }
                    });
                }
            });
        }
        #[cfg(target_os = "linux")]
        Door::Inner(listener) => {
            eprintln!("ready: {name}, {sizes}, up to {} FPS, {threads} encoder threads", host.args.fps);
            endpoint = None;
            crate::service::inner(listener, host.clone(), viewers_tx)?;
        }
    }
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let (mut last_captured, mut alone) = (0, 0);
    loop {
        tokio::select! {
            Some(accepted) = viewers.recv() => {
                let host = host.clone();
                tokio::spawn(async move {
                    if let Err(e) = serve(accepted, &host).await {
                        eprintln!("viewer: {e:#}");
                    }
                });
            }
            ended = encoder_done.recv() => return ended.context("the encoder is gone")?,
            ended = done.recv() => {
                match ended {
                    Some(Err(e)) => eprintln!("{e:#}"),
                    _ => eprintln!("the desktop is no longer shared"),
                }
                let why = if host.args.is_machine() { "The virtual machine was switched off." } else { "Sharing was stopped on the remote desktop." };
                if let Some(v) = host.viewer().as_ref() {
                    v.conn.close(slip_net::close::STOPPED.into(), why.as_bytes());
                }
                if host.args.is_served_machine() {
                    // The service starts another one when it is needed.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    return Ok(());
                }
                drop(std::mem::replace(&mut keep, Box::new(())));
                let mut desktop = reopen(&host.args).await?;
                keep = std::mem::replace(&mut desktop.keep, Box::new(()));
                done = attach(&host, desktop, &sinks, true)?;
                eprintln!("ready again");
            }
            _ = tick.tick() => {
                alone = if host.viewer().is_some() { 0 } else { alone + 1 };
                if alone > 30 && host.args.is_served_machine() {
                    return Ok(());
                }
                let captured = host.screens.iter().map(|s| s.captured()).sum::<u64>();
                let drawn = captured - std::mem::replace(&mut last_captured, captured);
                let mut s = std::mem::take(&mut *host.stats.lock().unwrap());
                if host.args.stats && (s.frames > 0 || s.exact_bytes > 0) {
                    s.encode_ms.sort_by(f32::total_cmp);
                    let n = s.encode_ms.len();
                    eprintln!(
                        "drawn {drawn} sent {} fps | encode ms avg {:.1} p95 {:.1} | video {:.1} exact {:.1} Mbps",
                        s.frames, s.encode_ms.iter().sum::<f32>() / n.max(1) as f32,
                        s.encode_ms.get((n * 95 / 100).min(n.max(1) - 1)).copied().unwrap_or(0.0),
                        s.bytes as f32 * 8e-6, s.exact_bytes as f32 * 8e-6,
                    );
                }
            }
            () = told_to_stop(&host.args) => {
                if let Some(v) = host.viewer().as_ref() {
                    v.conn.close(slip_net::close::DONE.into(), b"host stopped");
                }
                if let Some(e) = &endpoint {
                    e.wait_idle().await;
                }
                return Ok(());
            }
        }
    }
}

async fn told_to_stop(args: &Args) {
    #[cfg(windows)]
    if args.at_screen {
        return crate::service::told_to_stop().await;
    }
    #[cfg(not(windows))]
    let _ = args;
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut s) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = s.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn encode_loop(host: &Host, screen: usize, threads: u32, rt: &tokio::runtime::Handle) -> Result<()> {
    let mut enc = Encoding::new();
    let mut encoder: Option<(Encoder, (usize, usize), EncoderSettings)> = None;
    let mut packer = Packer::new()?;
    let source = &host.screens[screen];
    let screen = screen as u8;
    let send = |viewer: u64, header: FrameHeader, body: Vec<u8>| {
        if let Some(conn) = host.conn(viewer) {
            rt.spawn(async move {
                // A failure here means the connection is ending, which `serve` handles.
                let _ = slip_net::send_frame(&conn, &header, &body).await;
            });
        }
    };
    loop {
        let work = source.next(&mut enc);
        let (width, height) = (enc.picture.width as u32, enc.picture.height as u32);
        match work {
            Work::Video { viewer, seq, mut keyframe, pts_us, mut changed, settings } => {
                let t = Instant::now();
                let (size, wanted) = ((enc.picture.width, enc.picture.height), host.encoder_settings(&settings, threads));
                if encoder.as_ref().is_none_or(|(_, s, w)| (*s, *w) != (size, wanted)) {
                    // Dropped first, so there are never two sets of encoder threads.
                    drop(encoder.take());
                    encoder = Some((Encoder::new(size.0, size.1, &wanted)?, size, wanted));
                    if !keyframe {
                        keyframe = true;
                        changed = slip_proto::tiles::pack_blocks(enc.unchanged.iter().map(|_| true));
                    }
                }
                let (x, ..) = encoder.as_mut().expect("just made");
                let (data, keyframe) = x.encode(&mut enc.picture, &mut enc.unchanged, keyframe)?;
                {
                    let mut s = host.stats.lock().unwrap();
                    s.frames += 1;
                    s.bytes += data.len();
                    s.encode_ms.push(t.elapsed().as_secs_f32() * 1e3);
                }
                let host_us = monotonic_us().saturating_sub(pts_us).min(u32::MAX.into()) as u32;
                let video_len = data.len() as u32;
                send(viewer, FrameHeader { screen, seq, keyframe, host_us, width, height, video_len, changed, tiles: vec![] }, data);
            }
            Work::Exact { viewer, seq, tiles } => {
                let mut rest = &enc.pixels[..];
                let rows = tiles.iter().flat_map(|t| {
                    let (tile, after) = rest.split_at((t.w * t.h * 4) as usize);
                    rest = after;
                    tile.chunks_exact(t.w as usize * 4)
                });
                let data = packer.pack(rows)?;
                enc.packed(data.len());
                host.stats.lock().unwrap().exact_bytes += data.len();
                let kbps = encoder.as_ref().map_or(100_000, |(.., s)| s.max_kbps);
                source.exact_sent(viewer, Duration::from_micros(data.len() as u64 * 8000 / u64::from(kbps.max(1))));
                send(viewer, FrameHeader { screen, seq, width, height, tiles, ..Default::default() }, data);
            }
        }
    }
}

fn audio_loop(host: &Host) -> Result<()> {
    let mut buf: Vec<i16> = Vec::with_capacity(audio::SAMPLES_PER_PACKET * 8);
    let (mut seq, mut quiet) = (0u32, 0u32);
    let on_samples = |samples: &[i16]| {
        buf.extend_from_slice(samples);
        while buf.len() >= audio::SAMPLES_PER_PACKET {
            let packet: Vec<i16> = buf.drain(..audio::SAMPLES_PER_PACKET).collect();
            quiet = if packet.iter().all(|s| *s == 0) { quiet + 1 } else { 0 };
            seq = seq.wrapping_add(1);
            // After a tenth of a second of silence there is nothing worth sending.
            if quiet > 20 {
                continue;
            }
            if let Some(v) = host.viewer().as_ref().filter(|v| v.audio) {
                let _ = v.conn.send_datagram(audio::encode(seq, &packet).into());
            }
        }
    };
    #[cfg(target_os = "linux")]
    if host.args.qemu.is_some() {
        return desktop::qemu::audio(on_samples);
    }
    native::audio(on_samples)
}

/// Checks who is there.
async fn let_in(incoming: slip_net::quinn::Incoming, id: &Identity, host: &Arc<Host>) -> Result<slip_net::Accepted> {
    let knock = slip_net::greet(incoming, Codec::H264).await?;
    if !knock.hello.machine.is_empty() {
        return Err(knock.reject(RejectKind::Other, "This host does not offer virtual machines.").await);
    }
    let mut guest = None;
    let refused = match &knock.hello.auth {
        Auth::Token(t) => (!id.is_token(t)).then(|| "Wrong pairing key.".to_string()),
        Auth::Password { .. } if host.args.no_login => Some("This host takes only its pairing key.".into()),
        Auth::Password { user, password } => {
            let (user, password) = (user.clone(), password.clone());
            tokio::task::spawn_blocking(move || crate::login::check(&user, &password)).await?.map(|g| guest = g).err()
        }
    };
    match refused {
        Some(why) => Err(knock.reject(RejectKind::Login, &why).await),
        None => {
            #[cfg(windows)]
            if let Some(guest) = guest {
                let conn = knock.conn.clone();
                tokio::spawn(async move {
                    while tokio::time::timeout(Duration::from_millis(250), conn.closed()).await.is_err() {
                        if !crate::login::may_stay(&guest) {
                            conn.close(slip_net::close::NOT_ALLOWED.into(), crate::login::TAKEN.as_bytes());
                        }
                    }
                });
            }
            #[cfg(not(windows))]
            let _ = guest;
            knock.welcome(host.info()).await
        }
    }
}

async fn serve(accepted: slip_net::Accepted, host: &Arc<Host>) -> Result<()> {
    let slip_net::Accepted { conn, mut control, hello } = accepted;
    let from = conn.remote_address();
    eprintln!("viewer connected from {from}: {:?}, {:?}", hello.settings, hello.screens);
    let viewer = host.next_viewer.fetch_add(1, Relaxed);
    {
        let mut current = host.viewer();
        if let Some(old) = current.replace(Viewer { id: viewer, conn: conn.clone(), audio: hello.settings.audio }) {
            old.conn.close(slip_net::close::REPLACED.into(), b"another viewer connected");
        }
    }
    // Whatever the previous viewer held down must not stay stuck.
    host.send_input(ClientMsg::ReleaseAll);
    host.request_mode(viewer, Some(hello.screens), &hello.settings);

    let mut cursor = host.cursor.clone();
    // Only what is copied from now on: connecting must not replace the viewer's clipboard.
    let mut copied = host.copied.subscribe();
    let shapes = async {
        cursor.mark_changed();
        loop {
            tokio::select! {
                r = cursor.changed() => {
                    r?;
                    let shape = cursor.borrow_and_update().clone();
                    if let Some(shape) = shape {
                        slip_net::write_msg(&mut control, &ServerMsg::Cursor(shape)).await?;
                    }
                }
                r = copied.changed() => {
                    r?;
                    let text = copied.borrow_and_update().to_string();
                    slip_net::write_msg(&mut control, &ServerMsg::Clipboard(text)).await?;
                }
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let settings = Arc::new(Mutex::new(hello.settings));
    let streams = async {
        while let Ok(mut rx) = conn.accept_uni().await {
            let (host, settings) = (host.clone(), settings.clone());
            tokio::spawn(async move {
                while let Ok(Some(msg)) = slip_net::read_msg::<ClientMsg>(&mut rx).await {
                    match msg {
                        ClientMsg::Ack { screen, seq } => {
                            if let Some(s) = host.screens.get(usize::from(screen)) {
                                s.ack(viewer, seq);
                            }
                        }
                        ClientMsg::RequestKeyframe { screen } => {
                            if let Some(s) = host.screens.get(usize::from(screen)) {
                                s.request_keyframe(viewer);
                            }
                        }
                        ClientMsg::Settings(s) => {
                            if let Some(v) = host.viewer().as_mut().filter(|v| v.id == viewer) {
                                v.audio = s.audio;
                            }
                            *settings.lock().unwrap() = s;
                            host.screens.iter().for_each(|x| x.configure(viewer, s));
                            host.request_mode(viewer, None, &s);
                        }
                        ClientMsg::Screens(screens) if host.conn(viewer).is_some() => {
                            let s = *settings.lock().unwrap();
                            host.request_mode(viewer, Some(screens), &s);
                        }
                        ClientMsg::Clipboard(t) => {
                            if t.len() <= slip_clipboard::MAX_TEXT {
                                let _ = host.paste.lock().unwrap_or_else(|e| e.into_inner()).send(t);
                            }
                        }
                        // A viewer that was replaced has no say anymore.
                        other if host.conn(viewer).is_some() => host.send_input(other),
                        _ => {}
                    }
                }
            });
        }
    };
    let ended = tokio::select! {
        r = shapes => r,
        () = streams => Ok(()),
    };
    if conn.close_reason().is_none() {
        conn.close(slip_net::close::ERROR.into(), b"host error");
    }
    host.screens.iter().for_each(|s| s.detach(viewer));
    let mut current = host.viewer();
    if current.as_ref().is_some_and(|v| v.id == viewer) {
        *current = None;
        host.send_input(ClientMsg::ReleaseAll);
    }
    drop(current);
    eprintln!("viewer {from} disconnected: {}", conn.close_reason().map_or("unknown".into(), |e| e.to_string()));
    // A cursor write fails when the viewer just leaves, which is no error worth reporting.
    let _ = ended;
    Ok(())
}
