use crate::{
    desktop::{self, Desktop, Rate, ScreenMode},
    devices::Microphone,
    usb_camera::Camera,
    codec::{CaptureSink, Captured, Encoder, GpuEncoder, EncoderSettings, Gpu, Limit},
    native::{self, monotonic_us},
    still::Still,
    screen::{that_fit, Encoding, Pace, Screen, Work},
    transfers, Args, EncodeOn,
};
use anyhow::{Context, Result};
use slip_clipboard::Copied;
use slip_net::{quinn::{Connection, ConnectionError, RecvStream, SendStream}, transfer::{self, Shelf}, Identity};
use slip_proto::{
    CameraMode,
    audio, tiles::{Packer, Tile}, Auth, ClientMsg, Codec, CursorImage, Fit, FrameHeader, Mode, Offer, Opening, RejectKind, ServerMsg, Settings, StreamInfo, Warning, MAX_SCREENS,
};
use std::{
    sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed}, Arc, Mutex},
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
    fn until_taken(&mut self) {
        self.all.screens[self.index].until_taken();
    }
    #[cfg(windows)]
    fn forget(&mut self) {
        self.all.screens[self.index].forget();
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
    shown_ms: Vec<f32>,
    /// What the network can do, while the bandwidth is automatic.
    link_mbps: f32,
}

struct Viewer {
    id: u64,
    conn: Connection,
    audio: bool,
    /// Its devices that the desktop may use.
    offer: Offer,
}

/// The most frames per second for viewers that want to save something.
const FRUGAL_FPS: u32 = 60;

/// What the desktop should be, kept for when it has to be opened again.
#[derive(Clone, PartialEq)]
struct Wanted {
    screens: Vec<ScreenMode>,
    rate: Rate,
    fit: Fit,
}

/// The screens to set up. The number is always the one that was asked for.
/// `own` are the computer's real monitors, and `now` what the desktop has.
fn fitting(want: &[ScreenMode], fit: Fit, own: &[ScreenMode], now: &[ScreenMode]) -> Vec<ScreenMode> {
    let keep = match fit {
        Fit::Viewer => &[],
        Fit::Host if own.is_empty() => now,
        _ => own,
    };
    let mut all: Vec<_> = keep.iter().take(want.len()).copied().collect();
    if !all.is_empty() {
        slip_proto::tidy_screens(&mut all);
    }
    for w in &want[all.len()..] {
        // More than the computer has. These go to the right of those that it does.
        let x = if all.is_empty() || keep.is_empty() { w.x } else { all.iter().map(|s| s.x + s.width as i32).max().unwrap_or(0) };
        let y = if keep.is_empty() { w.y } else { 0 };
        all.push(ScreenMode { x, y, ..*w });
    }
    all
}

/// Shared by every part of the host.
pub struct Host {
    screens: Vec<Arc<Screen>>,
    viewer: Mutex<Option<Viewer>>,
    /// The last viewer ended the connection itself, so it is not coming back.
    left: AtomicBool,
    next_viewer: AtomicU64,
    stats: Mutex<Stats>,
    info: Mutex<StreamInfo>,
    wanted: Mutex<Wanted>,
    /// Ways into the desktop being shared. They lead nowhere while there is none.
    mode: Mutex<std::sync::mpsc::Sender<Wanted>>,
    input: Mutex<mpsc::UnboundedSender<ClientMsg>>,
    paste: Mutex<mpsc::UnboundedSender<Copied>>,
    /// What was copied last on the desktop.
    copied: Arc<watch::Sender<Option<Copied>>>,
    shelf: Shelf,
    /// What makes this desktop slow or awkward.
    warnings: Arc<watch::Sender<Vec<Warning>>>,
    cursor: watch::Receiver<Shape>,
    microphone: Arc<Microphone>,
    camera: Arc<Camera>,
    /// When each screen last had something to send.
    busy: [AtomicU64; MAX_SCREENS],
    args: Args,
}

impl Host {
    fn viewer(&self) -> std::sync::MutexGuard<'_, Option<Viewer>> {
        self.viewer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn paste(&self, c: Copied) {
        let _ = self.paste.lock().unwrap_or_else(|e| e.into_inner()).send(c);
    }

    fn conn(&self, viewer: u64) -> Option<Connection> {
        self.viewer().as_ref().filter(|v| v.id == viewer).map(|v| v.conn.clone())
    }

    fn send(&self, rt: &tokio::runtime::Handle, viewer: u64, header: FrameHeader, body: Vec<u8>) {
        if let Some(conn) = self.conn(viewer) {
            rt.spawn(async move {
                // A failure here means the connection is ending, which `serve` handles.
                let _ = slip_net::send_frame(&conn, &header, &body).await;
            });
        }
    }

    /// The connection of the viewer that is there now, and its devices.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn printer(&self) -> Option<(Connection, Offer)> {
        self.viewer().as_ref().map(|v| (v.conn.clone(), v.offer.clone()))
    }

    fn fps(&self, s: &Settings) -> u32 {
        let most = if s.mode == Mode::Speed { self.args.fps } else { self.args.fps.min(FRUGAL_FPS) };
        if s.fps == 0 { most } else { s.fps.min(most) }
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
        m.rate = Rate { fps: self.fps(settings), low_cpu: settings.mode == Mode::LowCpu };
        m.fit = if self.args.fixed_size { Fit::Viewer } else { settings.fit };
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

    /// How much a screen may send at the moment, and how fast. The screens that show something share what there is.
    fn allowance(&self, viewer: u64, screen: usize, s: &Settings, pixels: u32) -> (Limit, Pace) {
        let now = monotonic_us();
        self.busy[screen].store(now, Relaxed);
        let busy = self.busy.iter().filter(|b| now.saturating_sub(b.load(Relaxed)) < 500_000 && b.load(Relaxed) > 0).count();
        let link = self.conn(viewer).and_then(|c| slip_net::link(&c));
        let fps = self.fps(s);
        let on_the_way = link.map_or(0, |l| (l.round_trip.as_secs_f32() * fps as f32) as u64);
        let (Settings { bitrate_mbps: 0, .. }, Some(link)) = (s, link) else {
            // Set by hand, so that is what it is, whatever the network says.
            let kbps = s.bitrate_mbps.min(self.args.bitrate_mbps).max(1) * 1000 / busy.max(1) as u32;
            return (Limit { kbps, burst: 4.0 }, Pace { on_the_way, ..Pace::default() });
        };
        self.stats.lock().unwrap().link_mbps = link.bits_per_second as f32 / 1e6;
        auto_allowance(link.bits_per_second, busy as u32, self.args.bitrate_mbps * 1000, fps, pixels, on_the_way)
    }

    fn encoder_settings(&self, s: &Settings, threads: u32) -> EncoderSettings {
        EncoderSettings {
            fps: self.fps(s),
            threads,
            thorough: s.mode == Mode::LowBandwidth,
            // Quality 1 to 100 becomes x264's CRF 40 to 10. Lower is sharper.
            quality: 40.0 - f32::from(s.quality.clamp(1, 100)) * 0.3,
        }
    }
}

/// The bandwidth for one of `busy` screens on a link of this speed, and the frame rate that leaves each frame enough of it.
fn auto_allowance(bits_per_second: f64, busy: u32, most_kbps: u32, fps: u32, pixels: u32, on_the_way: u64) -> (Limit, Pace) {
    // Not all of it: what waits in line on the way makes everything late.
    let kbps = ((bits_per_second * 0.8 / 1000.0) as u32).clamp(1000, most_kbps.max(1000)) / busy.max(1);
    // Below this many bits for a pixel, fewer but better frames are nicer to look at.
    let enough = (kbps as f32 * 1000.0 / (pixels.max(1) as f32 * 0.03)) as u32;
    let slower = enough.clamp(10, fps.max(10)).min(fps);
    // The encoder counts on the full rate and shares the bandwidth out accordingly. A frame may use more than its share,
    // but not so much that it takes long to arrive.
    let burst = (0.07 * slower as f32).clamp(1.0, 4.0);
    (Limit { kbps: (u64::from(kbps) * u64::from(fps) / u64::from(slower.max(1))) as u32, burst }, Pace { fps: slower, on_the_way })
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
    #[cfg(target_os = "linux")]
    let agent = desktop::agent::AGENT.get().is_some();
    #[cfg(not(target_os = "linux"))]
    let agent = false;
    // The agent also has things to say about files.
    if !host.args.no_clipboard || agent {
        let (paste, paste_rx) = mpsc::unbounded_channel();
        let (run, copied) = (desktop.clipboard, host.copied.clone());
        std::thread::Builder::new().name("clipboard".into()).spawn(move || {
            // Without it everything else still works.
            if let Err(e) = run(paste_rx, Arc::new(move |c| drop(copied.send_replace(Some(c))))) {
                eprintln!("the clipboard is not shared: {e:#}");
            }
        })?;
        *host.paste.lock().unwrap_or_else(|e| e.into_inner()) = paste;
    }
    let alone = desktop.alone;
    let (mode, mode_rx) = std::sync::mpsc::channel::<Wanted>();
    let (mut set_mode, mut own, first_size) = (desktop.set_mode, desktop.own, desktop.screens);
    std::thread::Builder::new().name("mode".into()).spawn(move || {
        // What the desktop is for certain. A change that failed can be half done, so after that it is nothing: the next
        // wish must be carried out even if it is the one from before, such as to undo what a viewer needed.
        let mut last = None;
        let mut next = mode_rx.recv().ok();
        let mut tries = 0;
        let mut size = first_size;
        while let Some(mut m) = next.take() {
            let newer = mode_rx.try_iter().last();
            if newer.is_some() {
                (next, tries) = (newer, 0);
                continue;
            }
            // From here on these are the real sizes, so that a viewer whose wishes change nothing changes nothing.
            // The displays of Macs have so many pixels that drawing them leaves little time for the encoder.
            let fit = if cfg!(target_os = "macos") && m.fit == Fit::Auto { Fit::Viewer } else { m.fit };
            m = Wanted { screens: fitting(&m.screens, fit, &own(), &size), fit: Fit::Viewer, ..m };
            let mut failed = false;
            if last.as_ref() != Some(&m) {
                last = None;
                let sizes = || m.screens.iter().map(|s| format!("{}x{}", s.width, s.height)).collect::<Vec<_>>().join(" + ");
                match set_mode(&m.screens, m.rate) {
                    Ok(()) => {
                        if !m.screens.is_empty() {
                            size.clone_from(&m.screens);
                        }
                        last = Some(m.clone());
                    }
                    // A desktop that was just opened may not be ready yet.
                    Err(e) if tries < 10 && !m.screens.is_empty() => {
                        if tries == 0 {
                            eprintln!("trying {} again: {e:#}", sizes());
                        }
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(200));
                        next = Some(m);
                        continue;
                    }
                    Err(e) => {
                        failed = true;
                        // Only once, however often it is tried.
                        match m.screens.is_empty() {
                            _ if tries > 10 => {}
                            true => eprintln!("the computer's own monitors stay off: {e:#}"),
                            false => eprintln!("could not change to {} at {} Hz: {e:#}", sizes(), m.rate.fps),
                        }
                    }
                }
            }
            // Windows can refuse for a while, such as when monitors are just waking up, and macOS to lock the screen.
            if cfg!(any(windows, target_os = "macos")) && failed && (m.screens.is_empty() || tries < 30) {
                tries = tries.max(10) + 1;
                next = match mode_rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(newer) => {
                        tries = 0;
                        Some(newer)
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Some(m),
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
                };
                continue;
            }
            tries = 0;
            next = if alone { wait_or_darken(&mode_rx, &last, &mut set_mode) } else { mode_rx.recv().ok() };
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

/// Waits for the next wish. Meanwhile it sees to it that the computer's own screens stay off: a monitor that is plugged
/// in, or that comes back after losing its signal, makes the desktop use it again.
fn wait_or_darken(
    wishes: &std::sync::mpsc::Receiver<Wanted>, last: &Option<Wanted>, set_mode: &mut dyn FnMut(&[ScreenMode], Rate) -> Result<()>,
) -> Option<Wanted> {
    let mut tries = 0;
    loop {
        match wishes.recv_timeout(Duration::from_secs(1)) {
            Ok(m) => return Some(m),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        #[cfg(target_os = "linux")]
        if let (true, Some(m)) = (crate::seat::screens_on(), last) {
            if tries < 5 {
                let _ = set_mode(&m.screens, m.rate);
            } else if tries == 5 {
                eprintln!("a screen of the computer cannot be turned off, so the desktop may be seen there");
            }
            tries += 1;
        } else {
            tries = 0;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (last, &set_mode, &mut tries);
    }
}

async fn open(args: &Args) -> Result<Desktop> {
    #[cfg(target_os = "linux")]
    if let Some(control) = &args.qemu {
        // With the service, viewers come only while it runs.
        let desktop = desktop::qemu::open(control, args.inner.is_none(), !args.no_clipboard || !args.no_files, !args.no_clipboard).await?;
        if args.inner.is_some() {
            crate::service::become_nobody()?;
        }
        return Ok(desktop);
    }
    #[cfg(windows)]
    return desktop::windows::open(if args.at_screen { args.local_monitors } else { crate::LocalMonitors::Off }, args.local_sound);
    #[cfg(target_os = "macos")]
    return desktop::mac::open(!args.fixed_size, args.keep_screen);
    #[cfg(target_os = "linux")]
    desktop::open(args.fps, args.borrowed()).await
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
    #[cfg(target_os = "macos")]
    return native::host_name();
    #[cfg(target_os = "linux")]
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string()
}

pub async fn run(args: Args, door: Door) -> Result<()> {
    let warnings = Arc::new(watch::channel(vec![]).0);
    #[cfg(target_os = "linux")]
    if let Some(control) = args.qemu.as_ref().filter(|_| args.is_served_machine()) {
        // Before opening it, which gives up root's rights.
        let w = warnings.clone();
        crate::machines::look_over(control, move |found| drop(w.send_replace(found)));
    }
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
        left: AtomicBool::new(false),
        next_viewer: AtomicU64::new(1),
        stats: Mutex::default(),
        info: Mutex::new(StreamInfo { max_fps: args.fps, codec: Codec::H264, max_screens: 1, host: host_name(), desktop: String::new() }),
        wanted: Mutex::new(Wanted { screens: desktop.screens.clone(), rate: Rate { fps: args.fps.min(60), low_cpu: false }, fit: Fit::Auto }),
        mode: Mutex::new(std::sync::mpsc::channel().0),
        input: Mutex::new(mpsc::unbounded_channel().0),
        paste: Mutex::new(mpsc::unbounded_channel().0),
        copied: Arc::new(watch::channel(None).0),
        shelf: Shelf::default(),
        warnings,
        cursor,
        microphone: Arc::new(Microphone::new()),
        camera: Arc::new(Camera::new()),
        busy: Default::default(),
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

    #[cfg(target_os = "linux")]
    if host.args.is_machine() && !host.args.no_microphone {
        let _ = crate::desktop::qemu::MICROPHONE.set(host.microphone.clone());
    }
    if !host.args.no_microphone && !host.args.is_machine() {
        let m = host.microphone.clone();
        std::thread::Builder::new().name("microphone".into()).spawn(move || {
            if let Err(e) = m.run() {
                eprintln!("no microphone: {e:#}");
            }
        })?;
    }

    if !host.args.no_camera {
        let (c, machine, rt) = (host.camera.clone(), host.args.is_machine(), tokio::runtime::Handle::current());
        std::thread::Builder::new().name("camera".into()).spawn(move || {
            c.run(|c, modes| {
                #[cfg(target_os = "linux")]
                if machine {
                    return rt.block_on(crate::desktop::qemu::camera(c, modes));
                }
                let _ = (&rt, machine);
                crate::usb::camera(c, modes)
            })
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
            if let Some(path) = host.args.inner.as_ref().filter(|_| !host.args.no_printer && !host.args.is_machine()) {
                crate::printer::listen(&crate::printer::path(path), host.clone())?;
            }
            crate::service::inner(listener, host.clone(), viewers_tx)?;
        }
    }
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let (mut last_captured, mut alone, mut resting) = (0, 0, false);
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
                if host.args.borrowed().is_some() {
                    return give_back(&host, "The desktop was locked or closed.").await;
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
                let given_up = {
                    let viewer = host.viewer();
                    alone = if viewer.is_some() { 0 } else { alone + 1 };
                    resting &= alone > 0;
                    // A connection that breaks gets the time to come back.
                    let given_up = alone > if host.left.load(Relaxed) { 1 } else { 15 };
                    if cfg!(not(target_os = "linux")) && given_up && !std::mem::replace(&mut resting, true) {
                        // While no new viewer can get in between. No screens means that the desktop is not needed.
                        let rate = Rate { fps: 60, low_cpu: false };
                        let _ = host.mode.lock().unwrap_or_else(|e| e.into_inner()).send(Wanted { screens: vec![], rate, fit: Fit::Viewer });
                    }
                    given_up
                };
                if alone > 30 && host.args.is_served_machine() {
                    return Ok(());
                }
                if given_up && host.args.borrowed().is_some() {
                    return give_back(&host, "").await;
                }
                let captured = host.screens.iter().map(|s| s.captured()).sum::<u64>();
                let drawn = captured - std::mem::replace(&mut last_captured, captured);
                #[cfg(windows)]
                if alone == 0 {
                    crate::desktop::virtual_display::watch(host.args.stats);
                }
                let mut s = std::mem::take(&mut *host.stats.lock().unwrap());
                if host.args.stats && (s.frames > 0 || s.exact_bytes > 0) {
                    let p95 = |v: &mut Vec<f32>| {
                        v.sort_by(f32::total_cmp);
                        v.get((v.len() * 95 / 100).min(v.len().max(1) - 1)).copied().unwrap_or(0.0)
                    };
                    let (encode, shown) = (p95(&mut s.encode_ms), p95(&mut s.shown_ms));
                    let link = if s.link_mbps > 0.0 { format!(" of {:.0}", s.link_mbps) } else { String::new() };
                    let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
                    eprintln!(
                        "drawn {drawn} sent {} fps | encode ms avg {:.1} p95 {encode:.1} | drawn to shown ms avg {:.1} p95 {shown:.1} | video {:.1} exact {:.1} Mbps{link}",
                        s.frames, avg(&s.encode_ms), avg(&s.shown_ms),
                        s.bytes as f32 * 8e-6, s.exact_bytes as f32 * 8e-6,
                    );
                }
            }
            () = told_to_stop(&host.args) => {
                if host.args.borrowed().is_some() {
                    return give_back(&host, "Somebody at the computer took it back, or the service was stopped.").await;
                }
                // A viewer that came back by itself would get a new desktop right after its user logged out of this one.
                let (code, why) = if host.args.is_served() { (slip_net::close::STOPPED, "You logged out, or the host was stopped.") } else { (slip_net::close::DONE, "host stopped") };
                if let Some(v) = host.viewer().as_ref() {
                    v.conn.close(code.into(), why.as_bytes());
                }
                match &endpoint {
                    Some(e) => e.wait_idle().await,
                    // The goodbye has to get out.
                    None => tokio::time::sleep(Duration::from_millis(300)).await,
                }
                return Ok(());
            }
        }
    }
}

/// Ends sharing a desktop that was there before. It is locked while its screens still belong to the viewer, so that
/// nobody at the computer sees it open.
async fn give_back(host: &Host, why: &str) -> Result<()> {
    if let Some(v) = host.viewer().as_ref() {
        v.conn.close(slip_net::close::STOPPED.into(), why.as_bytes());
    }
    #[cfg(target_os = "linux")]
    if let Some(id) = host.args.borrowed().map(String::from) {
        let locked = tokio::task::spawn_blocking(move || crate::seat::lock(&id, desktop::x11_seems_locked)).await?;
        if !locked {
            eprintln!("the desktop could not be locked: it seems to have no screen lock");
        }
    }
    // The goodbye has to get out.
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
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

/// What sends a frame on its way once it is encoded: the picture, and whether it is a keyframe.
type Finish = Box<dyn FnOnce(Vec<u8>, bool) -> Result<()> + Send>;

struct Job {
    slot: usize,
    viewer: u64,
    seq: u64,
    keyframe: bool,
    limit: Limit,
    finish: Finish,
}

/// Encodes on a graphics card, with a thread that waits for it. Meanwhile the next picture can be prepared.
struct Line {
    gpu: Gpu,
    encoder: Arc<GpuEncoder>,
    /// `None` only while this ends.
    jobs: Option<std::sync::mpsc::Sender<Job>>,
    free: std::sync::mpsc::Receiver<usize>,
    unused: Vec<usize>,
    failed: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Line {
    fn new(host: &Arc<Host>, screen: usize, gpu: Gpu, encoder: GpuEncoder) -> Result<Self> {
        let (jobs, todo) = std::sync::mpsc::channel::<Job>();
        let (give, free) = std::sync::mpsc::channel();
        let (encoder, failed) = (Arc::new(encoder), Arc::new(AtomicBool::new(false)));
        let (card, bad, host) = (encoder.clone(), failed.clone(), host.clone());
        let thread = std::thread::Builder::new().name(format!("encode {screen} wait")).spawn(move || {
            for job in todo {
                // What follows a lost picture builds on it.
                if !bad.load(Relaxed) {
                    match card.encode(job.slot, job.keyframe, job.limit) {
                        Ok((data, keyframe)) => {
                            let _ = give.send(job.slot);
                            if let Err(e) = (job.finish)(data, keyframe) {
                                eprintln!("{e:#}");
                            }
                            continue;
                        }
                        Err(e) => {
                            eprintln!("{e:#}");
                            bad.store(true, Relaxed);
                        }
                    }
                }
                let _ = give.send(job.slot);
                // It will never arrive, and must not be waited for.
                host.screens[screen].ack(job.viewer, job.seq);
                host.screens[screen].request_keyframe(job.viewer);
            }
        })?;
        Ok(Self { gpu, encoder, jobs: Some(jobs), free, unused: (0..GpuEncoder::SLOTS).collect(), failed, thread: Some(thread) })
    }

    /// Room for a picture. With `alone`, only once nothing else is on its way.
    fn slot(&mut self, alone: bool) -> Result<usize> {
        self.unused.extend(self.free.try_iter());
        while self.unused.len() < if alone { GpuEncoder::SLOTS } else { 1 } {
            self.unused.push(self.free.recv().context("the graphics card's thread is gone")?);
        }
        Ok(self.unused.remove(0))
    }

    fn put(&self, job: Job) -> Result<()> {
        self.jobs.as_ref().and_then(|j| j.send(job).ok()).context("the graphics card's thread is gone")
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        // It ends when there is nothing left to do.
        self.jobs = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

enum AnyEncoder {
    Processor(Encoder),
    Card(Line),
}

/// On a graphics card if there is one that works, otherwise on the processor. Remembers those that do not.
fn new_encoder(host: &Arc<Host>, screen: usize, broken: &mut Vec<(Gpu, (usize, usize))>, size: (usize, usize), s: &EncoderSettings, limit: Limit) -> Result<AnyEncoder> {
    let on = host.args.encoder;
    // With time for it, x264 makes smaller pictures than graphics cards do.
    if on == EncodeOn::Gpu || on == EncodeOn::Auto && !s.thorough {
        for gpu in Gpu::ALL {
            if broken.contains(&(gpu, size)) {
                continue;
            }
            match GpuEncoder::new(gpu, size.0, size.1, s, limit) {
                Ok(e) => {
                    eprintln!("encoding on the graphics card: {}", e.name());
                    return Ok(AnyEncoder::Card(Line::new(host, screen, gpu, e)?));
                }
                Err(e) => {
                    if on == EncodeOn::Gpu {
                        eprintln!("cannot encode with {gpu:?}: {e:#}");
                    }
                    broken.push((gpu, size));
                }
            }
        }
    }
    eprintln!("encoding on the processor");
    Ok(AnyEncoder::Processor(Encoder::new(size.0, size.1, s, limit)?))
}

fn encode_loop(host: &Arc<Host>, screen: usize, threads: u32, rt: &tokio::runtime::Handle) -> Result<()> {
    let mut enc = Encoding::new();
    let mut encoder: Option<(AnyEncoder, (usize, usize), EncoderSettings)> = None;
    // Graphics cards that failed at this size.
    let mut broken: Vec<(Gpu, (usize, usize))> = vec![];
    let mut packer = Packer::new()?;
    let source = &host.screens[screen];
    let (index, screen) = (screen, screen as u8);
    let mut limit = Limit { kbps: host.args.bitrate_mbps * 1000, burst: 4.0 };
    // What the network takes in one second.
    let mut bytes_per_second = 0u64;
    let mut automatic = false;
    loop {
        // On a slow network, how large the last picture is decides when to take the next.
        let slow = automatic && bytes_per_second < 12_500_000;
        let slot = match &mut encoder {
            Some((AnyEncoder::Card(line), ..)) => Some(line.slot(slow)?),
            _ => None,
        };
        let work = source.next(&mut enc);
        let (width, height) = (enc.picture.width as u32, enc.picture.height as u32);
        match work {
            Work::Video { viewer, seq, mut keyframe, pts_us, mut changed, mut moves, mut stills, settings } => {
                let t = Instant::now();
                let (size, wanted) = ((enc.picture.width, enc.picture.height), host.encoder_settings(&settings, threads));
                let (new, pace) = host.allowance(viewer, index, &settings, width * height);
                source.pace(viewer, pace);
                bytes_per_second = u64::from(new.kbps) * 125 * u64::from(pace.fps.min(wanted.fps)) / u64::from(wanted.fps);
                // Small changes are not worth the encoder's trouble.
                enc.room = (bytes_per_second / u64::from(pace.fps.min(wanted.fps)).max(1)) as usize;
                let changed_much = !(0.9..1.1).contains(&(new.kbps as f32 / limit.kbps as f32)) || new.burst != limit.burst;
                if changed_much {
                    limit = new;
                }
                if let Some((AnyEncoder::Card(line), ..)) = &encoder {
                    if line.failed.load(Relaxed) {
                        // Drivers restart, and cards go away. The processor is always there.
                        eprintln!("the graphics card stopped encoding");
                        broken.push((line.gpu, size));
                        encoder = None;
                    }
                }
                let mut slot = slot;
                if encoder.as_ref().is_none_or(|(_, s, w)| (*s, *w) != (size, wanted)) {
                    // Dropped first, so there are never two sets of encoder threads.
                    drop(encoder.take());
                    let mut new = new_encoder(host, index, &mut broken, size, &wanted, limit)?;
                    slot = if let AnyEncoder::Card(line) = &mut new { Some(line.slot(false)?) } else { None };
                    encoder = Some((new, size, wanted));
                    if !keyframe {
                        (keyframe, changed, moves, stills) = (true, enc.whole(), vec![], vec![]);
                    }
                }
                automatic = settings.bitrate_mbps == 0;
                let still = if stills.is_empty() { None } else { Some(Still::new(enc.bgra(), size, &stills)?) };
                // 90 for the viewer's usual 75, where text looks about as good as in video.
                let quality = 60 + settings.quality.clamp(1, 100) / 5 * 2;
                let (sender, tokio, prepared, bytes_per_second) = (host.clone(), rt.clone(), enc.prepared, bytes_per_second.max(1));
                let finish: Finish = Box::new(move |mut data: Vec<u8>, keyframe| {
                    let host = sender;
                    let video_len = data.len() as u32;
                    if let Some(s) = &still {
                        data.extend(s.encode(quality)?);
                    }
                    {
                        let mut s = host.stats.lock().unwrap();
                        s.frames += 1;
                        s.bytes += data.len();
                        s.encode_ms.push((prepared + t.elapsed()).as_secs_f32() * 1e3);
                    }
                    host.screens[index].sent(viewer, false, Duration::from_micros(data.len() as u64 * 1_000_000 / bytes_per_second), automatic);
                    let host_us = monotonic_us().saturating_sub(pts_us).min(u32::MAX.into()) as u32;
                    let stills_len = data.len() as u32 - video_len;
                    let header = FrameHeader {
                        screen, seq, keyframe, host_us, width, height, video_len, changed, moves, stills_len, stills, tiles: vec![],
                    };
                    host.send(&tokio, viewer, header, data);
                    Ok(())
                });
                let empty = !keyframe && !enc.unchanged.contains(&0);
                if let (Some((AnyEncoder::Card(line), ..)), Some(slot), true) = (&mut encoder, slot, empty) {
                    line.unused.push(slot);
                }
                match &mut encoder.as_mut().expect("just made").0 {
                    // Often nothing is left to encode after a move. Meanwhile the next picture can be prepared. Viewers put
                    // them in order.
                    _ if empty => drop(rt.spawn_blocking(move || if let Err(e) = finish(vec![], false) { eprintln!("{e:#}") })),
                    AnyEncoder::Processor(x) => {
                        x.limit(limit)?;
                        let (data, keyframe) = x.encode(&mut enc.picture, &mut enc.unchanged, keyframe)?;
                        finish(data, keyframe)?;
                    }
                    AnyEncoder::Card(line) => {
                        let slot = slot.context("no room on the graphics card")?;
                        if let Err(e) = line.encoder.upload(slot, &enc.picture, &enc.unchanged) {
                            eprintln!("{e:#}");
                            line.failed.store(true, Relaxed);
                        }
                        line.put(Job { slot, viewer, seq, keyframe, limit, finish })?;
                    }
                }
            }
            Work::Exact { viewer, seq, mut tiles } => {
                if let (Some((AnyEncoder::Card(line), ..)), Some(slot)) = (&mut encoder, slot) {
                    line.unused.push(slot);
                }
                let per_second = if bytes_per_second == 0 { 12_500_000 } else { bytes_per_second };
                // A fortieth of a second, so that video never waits long.
                let most = (per_second as usize / 40).clamp(6 << 10, 96 << 10);
                let data = loop {
                    let data = pack(&mut packer, &enc.pixels, &tiles)?;
                    let fit = that_fit(&tiles, data.len(), most);
                    if fit == tiles.len() {
                        break data;
                    }
                    let rest = tiles.split_off(fit);
                    source.put_back(&mut enc, &tiles, &rest);
                };
                enc.packed(data.len(), most);
                host.stats.lock().unwrap().exact_bytes += data.len();
                source.sent(viewer, true, Duration::from_micros(data.len() as u64 * 1_000_000 / per_second), automatic);
                host.send(rt, viewer, FrameHeader { screen, seq, width, height, tiles, ..Default::default() }, data);
            }
        }
    }
}

/// The exact pixels of the first tiles, whose pixels follow each other.
fn pack(packer: &mut Packer, mut pixels: &[u8], tiles: &[Tile]) -> Result<Vec<u8>> {
    packer.pack(tiles.iter().flat_map(|t| {
        let (tile, after) = pixels.split_at((t.w * t.h * 4) as usize);
        pixels = after;
        tile.chunks_exact(t.w as usize * 4)
    }))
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
            let (user, password, from) = (user.clone(), password.clone(), knock.conn.remote_address().ip());
            tokio::task::spawn_blocking(move || crate::login::check(from, &user, &password)).await?.map(|g| guest = g).err()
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

/// Which of the viewer's devices programs here can get.
fn accepts(args: &Args) -> slip_proto::Accepts {
    let machine = args.is_machine();
    #[cfg(target_os = "linux")]
    let agent = !machine || crate::desktop::agent::AGENT.get().is_some();
    #[cfg(not(target_os = "linux"))]
    let agent = true;
    let clipboard = !args.no_clipboard;
    // The agents in virtual machines cannot put files on the clipboard.
    let more = slip_proto::Accepts {
        images: clipboard && agent,
        files: clipboard && !machine && !args.no_files,
        drops: agent && !args.no_files,
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    return slip_proto::Accepts {
        microphone: !args.no_microphone && (!args.is_machine() || crate::desktop::qemu::RECORDS.load(Relaxed)),
        printer: args.inner.is_some() && !args.no_printer && !args.is_machine() && crate::printer::possible(),
        camera: !args.no_camera && if machine { crate::desktop::qemu::USB.get().is_some() } else { crate::usb::camera_possible() },
        usb: if machine { !args.no_usb && crate::desktop::qemu::USB.get().is_some() } else { crate::usb::possible() },
        ..more
    };
    #[cfg(windows)]
    return slip_proto::Accepts {
        microphone: !args.no_microphone && crate::usb::possible(),
        camera: !args.no_camera && crate::usb::possible(),
        usb: args.usb && crate::usb::possible(),
        ..more
    };
    #[cfg(target_os = "macos")]
    return slip_proto::Accepts { microphone: !args.no_microphone && crate::native::has_microphone(), ..more };
}

/// What was copied, on its way to the other side. Ends when this is dropped.
struct Copying(tokio::task::AbortHandle);
impl Drop for Copying {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Copying {
    fn start(conn: &Connection, what: Copied, offer: Offer, args: &Args, notices: mpsc::UnboundedSender<String>) -> Self {
        let (conn, files) = (conn.clone(), offer.files && !args.no_files);
        let task = tokio::spawn(async move {
            let sent = match what {
                Copied::Image(png) if offer.images => transfer::send_image(&conn, &png).await,
                Copied::Files(paths) if files => transfers::send_copied(&conn, paths).await,
                _ => Ok(()),
            };
            if let Err(e) = sent {
                let _ = notices.send(format!("What was copied there did not arrive: {e:#}"));
            }
        });
        Self(task.abort_handle())
    }
}

/// Takes the USB devices that a viewer attaches, and files and images from it. Ends with the connection.
async fn attached(conn: &Connection, host: &Arc<Host>, viewer: u64) {
    // The newest copy replaces the one before it, even if that is still on its way.
    let mut copying: Option<Copying> = None;
    while let Ok((mut tx, mut rx)) = conn.accept_bi().await {
        if host.conn(viewer).is_none() {
            continue;
        }
        let Ok(Some(what)) = slip_net::read_msg::<Opening>(&mut rx).await else { continue };
        let copied = !matches!(&what, Opening::Usb(_) | Opening::Camera(_) | Opening::Files(slip_proto::Files { dropped: true, .. }));
        let host = host.clone();
        let task = tokio::spawn(async move {
            let done = match what {
                #[cfg(target_os = "linux")]
                Opening::Usb(d) if host.args.is_machine() && accepts(&host.args).usb => {
                    return crate::desktop::qemu::usb(d, tx, rx).await.unwrap_or_else(|e| eprintln!("a USB device was not attached, or is gone: {e:#}"))
                }
                Opening::Usb(d) if accepts(&host.args).usb => return crate::usb::serve(d, tx, rx).await.unwrap_or_else(|e| eprintln!("a USB device was not attached, or is gone: {e:#}")),
                // An error means that the viewer stopped, or is gone.
                Opening::Camera(mode) => return film(mode, &mut tx, &mut rx, &host, viewer).await.unwrap_or_default(),
                Opening::Usb(_) => Err(anyhow::anyhow!("this host does not take USB devices; the option --usb of its service allows them")),
                Opening::Image if accepts(&host.args).images => transfer::receive_image(&mut rx).await.map(|png| host.paste(Copied::Image(png.into()))),
                Opening::Files(f) if f.dropped && accepts(&host.args).drops => transfers::receive_dropped(&mut rx, f).await,
                Opening::Files(f) if !f.dropped && accepts(&host.args).files => {
                    transfers::receive_copied(&mut rx, f, host.shelf.clone()).await.map(|files| host.paste(Copied::Files(files)))
                }
                _ => Err(anyhow::anyhow!("this host does not take that")),
            };
            transfer::answer(&mut tx, &done).await;
        });
        if copied {
            copying = Some(Copying(task.abort_handle()));
        }
    }
    drop(copying);
}

/// Takes in what the viewer's camera films, until a program here stops filming or wants another size.
async fn film(mode: CameraMode, tx: &mut SendStream, rx: &mut RecvStream, host: &Host, viewer: u64) -> Result<()> {
    while host.conn(viewer).is_some() && *host.camera.filming.borrow() == Some(mode) {
        let mut length = [0u8; 4];
        rx.read_exact(&mut length).await?;
        let length = u32::from_le_bytes(length) as usize;
        anyhow::ensure!(length <= slip_proto::MAX_CAMERA_PICTURE, "the picture is too large");
        let mut picture = vec![0; length];
        rx.read_exact(&mut picture).await?;
        host.camera.show(mode, picture);
        // The viewer has only a few on the way at a time, so that a slow network makes them fewer and not late.
        tx.write_all(&[1]).await?;
    }
    Ok(())
}

async fn serve(accepted: slip_net::Accepted, host: &Arc<Host>) -> Result<()> {
    let slip_net::Accepted { conn, mut control, hello } = accepted;
    let from = conn.remote_address();
    eprintln!("viewer connected from {from}: {:?}, {:?}", hello.settings, hello.screens);
    let viewer = host.next_viewer.fetch_add(1, Relaxed);
    {
        let mut current = host.viewer();
        if let Some(old) = current.replace(Viewer { id: viewer, conn: conn.clone(), audio: hello.settings.audio, offer: Offer::default() }) {
            old.conn.close(slip_net::close::REPLACED.into(), b"another viewer connected");
        }
    }
    host.microphone.offer(false);
    host.camera.offer(vec![]);
    // Whatever the previous viewer held down must not stay stuck.
    host.send_input(ClientMsg::ReleaseAll);
    host.request_mode(viewer, Some(hello.screens), &hello.settings);

    let mut cursor = host.cursor.clone();
    // Only what is copied from now on: connecting must not replace the viewer's clipboard.
    let mut copied = host.copied.subscribe();
    let mut warnings = host.warnings.subscribe();
    let mut recording = host.microphone.recording.subscribe();
    // It may have begun with the viewer before.
    recording.mark_changed();
    let mut filming = host.camera.filming.subscribe();
    let (notices_tx, mut notices) = mpsc::unbounded_channel();
    let shapes = async {
        let mut giving: Option<Copying> = None;
        slip_net::write_msg(&mut control, &ServerMsg::Accepts(accepts(&host.args))).await?;
        cursor.mark_changed();
        if !warnings.borrow().is_empty() {
            warnings.mark_changed();
        }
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
                    let new = copied.borrow_and_update().clone();
                    // Whatever was on its way is old now.
                    drop(giving.take());
                    let offer = host.viewer().as_ref().filter(|v| v.id == viewer).map(|v| v.offer.clone()).unwrap_or_default();
                    match new {
                        Some(Copied::Text(text)) => slip_net::write_msg(&mut control, &ServerMsg::Clipboard(text)).await?,
                        Some(c) => giving = Some(Copying::start(&conn, c, offer, &host.args, notices_tx.clone())),
                        None => {}
                    }
                }
                Some(text) = notices.recv() => slip_net::write_msg(&mut control, &ServerMsg::Notice(text)).await?,
                r = warnings.changed() => {
                    r?;
                    let all = warnings.borrow_and_update().clone();
                    slip_net::write_msg(&mut control, &ServerMsg::Warnings(all)).await?;
                }
                r = recording.changed() => {
                    r?;
                    recording.mark_unchanged();
                    slip_net::write_msg(&mut control, &ServerMsg::Microphone(host.microphone.in_use())).await?;
                }
                r = filming.changed() => {
                    r?;
                    let mode = *filming.borrow_and_update();
                    slip_net::write_msg(&mut control, &ServerMsg::Camera(mode)).await?;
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
                while let Ok(Some(msg)) = slip_net::read_known::<ClientMsg>(&mut rx).await {
                    match msg {
                        ClientMsg::Ack { screen, seq } => {
                            if let Some(s) = host.screens.get(usize::from(screen)) {
                                if let Some(drawn_us) = s.ack(viewer, seq) {
                                    let ms = monotonic_us().saturating_sub(drawn_us) as f32 / 1e3;
                                    host.stats.lock().unwrap().shown_ms.push(ms);
                                }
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
                        ClientMsg::Clipboard(t) if t.len() <= slip_clipboard::MAX_TEXT => host.paste(Copied::Text(t)),
                        ClientMsg::Clipboard(_) => {}
                        ClientMsg::Offer(o) => {
                            if let Some(v) = host.viewer().as_mut().filter(|v| v.id == viewer) {
                                host.microphone.offer(o.microphone);
                                host.camera.offer(if accepts(&host.args).camera { o.camera.clone() } else { vec![] });
                                v.offer = o;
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
    let heard = async {
        while let Ok(packet) = conn.read_datagram().await {
            if host.conn(viewer).is_some() {
                host.microphone.heard(&packet);
            }
        }
    };
    let ended = tokio::select! {
        r = shapes => r,
        () = streams => Ok(()),
        () = heard => Ok(()),
        () = attached(&conn, host, viewer) => Ok(()),
    };
    if conn.close_reason().is_none() {
        conn.close(slip_net::close::ERROR.into(), b"host error");
    }
    host.screens.iter().for_each(|s| s.detach(viewer));
    let mut current = host.viewer();
    if current.as_ref().is_some_and(|v| v.id == viewer) {
        *current = None;
        host.left.store(matches!(conn.close_reason(), Some(ConnectionError::ApplicationClosed(_))), Relaxed);
        host.microphone.offer(false);
        host.camera.offer(vec![]);
        host.send_input(ClientMsg::ReleaseAll);
    }
    drop(current);
    eprintln!("viewer {from} disconnected: {}", conn.close_reason().map_or("unknown".into(), |e| e.to_string()));
    // A cursor write fails when the viewer just leaves, which is no error worth reporting.
    let _ = ended;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_monitors_keep_their_size() {
        let at = |x, width, height, scale| ScreenMode { x, y: 0, width, height, scale };
        let (phone, own, was) = ([at(0, 2220, 1080, 200)], [at(0, 3440, 1440, 100), at(-1920, 1920, 1080, 100)], [at(0, 1280, 800, 0)]);
        assert_eq!(fitting(&phone, Fit::Auto, &own, &was), own[..1]);
        assert_eq!(fitting(&phone, Fit::Host, &own, &was), own[..1]);
        assert_eq!(fitting(&phone, Fit::Viewer, &own, &was), phone);
        // Virtual machines have none.
        assert_eq!(fitting(&phone, Fit::Auto, &[], &was), phone);
        assert_eq!(fitting(&phone, Fit::Host, &[], &was), was);
        // Two displays here, and one or two there.
        let two = [at(0, 2560, 1440, 125), at(2560, 1280, 1024, 100)];
        assert_eq!(fitting(&two, Fit::Auto, &own, &was), own);
        assert_eq!(fitting(&two, Fit::Auto, &own[..1], &was), [own[0], at(3440, 1280, 1024, 100)]);
        assert_eq!(fitting(&two, Fit::Viewer, &own, &was), two);
        // The computer's own monitors are wanted back.
        assert_eq!(fitting(&[], Fit::Auto, &own, &was), []);
    }

    #[test]
    fn bandwidth_follows_the_link() {
        let hd = 1920 * 1080;
        let (l, p) = auto_allowance(1e9, 1, 500_000, 60, hd, 0);
        assert_eq!((l.kbps, l.burst, p.fps), (500_000, 4.0, 60));
        let (l, p) = auto_allowance(10e6, 1, 500_000, 60, hd, 0);
        assert_eq!((l.kbps, p.fps), (8000, 60));
        // On a really slow one there are fewer frames, and each gets more than a sixtieth of a second's worth.
        let (l, p) = auto_allowance(2e6, 1, 500_000, 60, hd, 3);
        assert_eq!((p.fps, p.on_the_way), (25, 3));
        assert!((1500..1700).contains(&(l.kbps * p.fps / 60)), "{l:?}");
        // Two screens share it, and nothing goes below what is any use.
        assert_eq!(auto_allowance(20e6, 2, 500_000, 60, hd, 0).0.kbps, 8000);
        assert_eq!(auto_allowance(1.0, 1, 500_000, 60, hd, 0).1.fps, 16);
    }
}
