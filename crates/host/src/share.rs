use crate::{
    desktop::{self, Desktop, Mode},
    codec::{CaptureSink, Captured, Encoder, EncoderSettings},
    native::{self, monotonic_us},
    screen::{Encoding, Screen, Work},
    Args,
};
use anyhow::{Context, Result};
use slip_net::{quinn::Connection, Identity};
use slip_proto::{audio, tiles::Packer, ClientMsg, Codec, CursorImage, FrameHeader, ServerMsg, Settings, StreamInfo};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

/// The outer `None` means the desktop has not said yet; the inner one hides the cursor.
type Shape = Option<Option<CursorImage>>;

/// Sends captured pictures and cursor shapes on to the rest of the host.
pub struct Sink {
    screen: Arc<Screen>,
    cursor: Arc<watch::Sender<Shape>>,
}

impl CaptureSink for Sink {
    fn frame(&mut self, f: Captured<'_>) {
        self.screen.update(&f);
    }
    fn cursor(&mut self, c: Option<CursorImage>) {
        self.cursor.send_if_modified(|old| {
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

/// Shared by every part of the host.
struct Host {
    screen: Arc<Screen>,
    viewer: Mutex<Option<Viewer>>,
    stats: Mutex<Stats>,
    /// What the desktop should be, kept for when it has to be opened again.
    wanted: Mutex<Mode>,
    /// Ways into the desktop being shared. They lead nowhere while there is none.
    mode: Mutex<std::sync::mpsc::Sender<Mode>>,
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

    /// Asks the desktop for a size and for the refresh rate the viewer can use.
    fn request_mode(&self, size: Option<(u32, u32)>, settings: &Settings) {
        let mut m = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((w, h)) = size.filter(|_| !self.args.fixed_size) {
            (m.width, m.height) = (w.clamp(320, 7680) & !1, h.clamp(200, 4320) & !1);
        }
        m.fps = self.fps(settings);
        let _ = self.mode.lock().unwrap_or_else(|e| e.into_inner()).send(*m);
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
fn attach(host: &Arc<Host>, desktop: Desktop, cursor: &Arc<watch::Sender<Shape>>, again: bool) -> Result<mpsc::Receiver<Result<()>>> {
    let (done_tx, done) = mpsc::channel::<Result<()>>(4);
    let spawn = |name: &str, f: Box<dyn FnOnce() -> Result<()> + Send>| {
        let tx = done_tx.clone();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            let _ = tx.blocking_send(f());
        })
    };
    let (capture, sink) = (desktop.capture, Sink { screen: host.screen.clone(), cursor: cursor.clone() });
    spawn("capture", Box::new(move || {
        capture(sink)?;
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
    let (mode, mode_rx) = std::sync::mpsc::channel::<Mode>();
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
            if last != Some(m) {
                match set_mode(m) {
                    Ok(()) => last = Some(m),
                    // A desktop that was just opened may not be ready yet.
                    Err(_) if tries < 10 => {
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(200));
                        next = Some(m);
                        continue;
                    }
                    Err(e) => eprintln!("could not change the screen to {}x{} at {} Hz: {e:#}", m.width, m.height, m.fps),
                }
            }
            tries = 0;
            next = mode_rx.recv().ok();
        }
    })?;
    if again {
        let _ = mode.send(*host.wanted.lock().unwrap_or_else(|e| e.into_inner()));
    }
    // Replacing the old ends lets the previous desktop's threads finish.
    *host.input.lock().unwrap_or_else(|e| e.into_inner()) = input;
    *host.mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    Ok(done)
}

/// Opens the desktop again after its sharing ended, for example with GNOME's stop button.
async fn reopen(fps: u32) -> Result<Desktop> {
    let mut tries = 0;
    loop {
        // A desktop that is shutting down needs a moment to do so.
        tokio::time::sleep(Duration::from_millis(700)).await;
        match desktop::open(fps).await {
            Ok(d) => return Ok(d),
            Err(e) if tries == 5 => return Err(e.context("the desktop is gone")),
            Err(_) => tries += 1,
        }
    }
}

pub async fn run(args: Args, id: Identity) -> Result<()> {
    let mut desktop = desktop::open(args.fps).await?;
    let (name, (width, height)) = (desktop.name, desktop.size);
    let screen = Arc::new(Screen::new(args.max_in_flight, args.fps));
    let (cursor_tx, cursor) = watch::channel(None);
    let cursor_tx = Arc::new(cursor_tx);
    let threads = args.threads.unwrap_or_else(|| {
        // Leave a core for the desktop itself. More than four slices costs quality and gains little.
        std::thread::available_parallelism().map_or(1, |n| n.get() as u32).saturating_sub(1).clamp(1, 4)
    });
    let host = Arc::new(Host {
        screen,
        viewer: Mutex::new(None),
        stats: Mutex::default(),
        wanted: Mutex::new(Mode { width, height, fps: args.fps.min(60) }),
        mode: Mutex::new(std::sync::mpsc::channel().0),
        input: Mutex::new(mpsc::unbounded_channel().0),
        paste: Mutex::new(mpsc::unbounded_channel().0),
        copied: Arc::new(watch::channel("".into()).0),
        cursor,
        args,
    });
    let mut keep = std::mem::replace(&mut desktop.keep, Box::new(()));
    let mut done = attach(&host, desktop, &cursor_tx, false)?;
    let (encoder_tx, mut encoder_done) = mpsc::channel(1);
    let (h, rt) = (host.clone(), tokio::runtime::Handle::current());
    std::thread::Builder::new().name("encode".into()).spawn(move || {
        let _ = encoder_tx.blocking_send(encode_loop(&h, threads, &rt));
    })?;
    if !host.args.no_audio {
        let h = host.clone();
        // Sound is a nicety: without it everything else still works.
        std::thread::Builder::new().name("audio".into()).spawn(move || {
            if let Err(e) = audio_loop(&h) {
                eprintln!("no sound: {e:#}");
            }
        })?;
    }

    let endpoint = slip_net::listen((host.args.bind, host.args.port).into(), &id)?;
    eprintln!(
        "ready on {}: {name}, {width}x{height}, up to {} FPS, {threads} encoder threads",
        endpoint.local_addr()?, host.args.fps
    );
    let id = Arc::new(id);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut last_captured = 0;
    loop {
        tokio::select! {
            incoming = endpoint.accept() => {
                let incoming = incoming.context("network endpoint closed")?;
                let (id, host) = (id.clone(), host.clone());
                tokio::spawn(async move {
                    if let Err(e) = serve(incoming, &id, &host).await {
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
                if let Some(v) = host.viewer().as_ref() {
                    v.conn.close(slip_net::close::STOPPED.into(), b"sharing was stopped on the desktop");
                }
                drop(std::mem::replace(&mut keep, Box::new(())));
                let mut desktop = reopen(host.args.fps).await?;
                keep = std::mem::replace(&mut desktop.keep, Box::new(()));
                done = attach(&host, desktop, &cursor_tx, true)?;
                eprintln!("ready again");
            }
            _ = tick.tick() => {
                let captured = host.screen.captured();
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
            _ = tokio::signal::ctrl_c() => {
                endpoint.close(slip_net::close::DONE.into(), b"host stopped");
                endpoint.wait_idle().await;
                return Ok(());
            }
        }
    }
}

fn encode_loop(host: &Host, threads: u32, rt: &tokio::runtime::Handle) -> Result<()> {
    let mut enc = Encoding::new();
    let mut encoder: Option<(Encoder, (usize, usize), EncoderSettings)> = None;
    let mut packer = Packer::new()?;
    let send = |viewer: u64, header: FrameHeader, body: Vec<u8>| {
        if let Some(conn) = host.conn(viewer) {
            rt.spawn(async move {
                // A failure here means the connection is ending, which `serve` handles.
                let _ = slip_net::send_frame(&conn, &header, &body).await;
            });
        }
    };
    loop {
        let work = host.screen.next(&mut enc);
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
                send(viewer, FrameHeader { seq, keyframe, host_us, width, height, video_len, changed, tiles: vec![] }, data);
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
                host.screen.exact_sent(viewer, Duration::from_micros(data.len() as u64 * 8000 / u64::from(kbps.max(1))));
                send(viewer, FrameHeader { seq, width, height, tiles, ..Default::default() }, data);
            }
        }
    }
}

fn audio_loop(host: &Host) -> Result<()> {
    let mut buf: Vec<i16> = Vec::with_capacity(audio::SAMPLES_PER_PACKET * 8);
    let (mut seq, mut quiet) = (0u32, 0u32);
    native::audio(|samples| {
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
    })
}

async fn serve(incoming: slip_net::quinn::Incoming, id: &Identity, host: &Arc<Host>) -> Result<()> {
    let from = incoming.remote_address();
    let Mode { width, height, .. } = *host.wanted.lock().unwrap();
    let info = StreamInfo { width, height, max_fps: host.args.fps, codec: Codec::H264 };
    let slip_net::Accepted { conn, mut control, hello } = slip_net::accept(incoming, id, &info).await?;
    eprintln!("viewer connected from {from}: {:?}, size {:?}", hello.settings, hello.size);
    let viewer = {
        let mut current = host.viewer();
        // The connection is stored before the lock is released, so the first frame finds it.
        let id = host.screen.attach(hello.settings);
        if let Some(old) = current.replace(Viewer { id, conn: conn.clone(), audio: hello.settings.audio }) {
            old.conn.close(slip_net::close::REPLACED.into(), b"another viewer connected");
        }
        id
    };
    // Whatever the previous viewer held down must not stay stuck.
    host.send_input(ClientMsg::ReleaseAll);
    host.request_mode(hello.size, &hello.settings);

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
                        ClientMsg::Ack { seq } => host.screen.ack(viewer, seq),
                        ClientMsg::RequestKeyframe => host.screen.request_keyframe(viewer),
                        ClientMsg::Settings(s) => {
                            if let Some(v) = host.viewer().as_mut().filter(|v| v.id == viewer) {
                                v.audio = s.audio;
                            }
                            *settings.lock().unwrap() = s;
                            host.screen.configure(viewer, s);
                            host.request_mode(None, &s);
                        }
                        ClientMsg::Resize { width, height } => {
                            let s = *settings.lock().unwrap();
                            host.request_mode(Some((width, height)), &s);
                        }
                        ClientMsg::Clipboard(t) => {
                            if t.len() <= slip_clipboard::MAX_TEXT {
                                let _ = host.paste.lock().unwrap_or_else(|e| e.into_inner()).send(t);
                            }
                        }
                        other => host.send_input(other),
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
    host.screen.detach(viewer);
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
