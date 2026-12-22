use crate::{
    layout::desktop_size,
    prefs::Prefs,
    sound,
    video::Video,
    window::{self, Handle},
    Args,
};
use anyhow::{Context, Result};
use slip_net::{quinn::{Connection, ConnectionError}, write_msg, Client, Frame, PairingKey};
use slip_proto::{tiles, ClientMsg, ScreenMode, ServerMsg, Settings};
use std::{
    sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, mpsc, Arc},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

enum Job {
    Frame(Frame, Instant),
    Resize((u32, u32)),
    /// Frames of a new connection follow.
    Restart,
}

/// Whether texts copied on one side go to the other.
pub static SHARE_CLIPBOARD: AtomicBool = AtomicBool::new(true);

pub fn run(args: Args) -> Result<()> {
    window::run_promptly();
    let rt = tokio::runtime::Runtime::new()?;
    let _in_runtime = rt.enter();
    let addr = rt.block_on(crate::resolve(&args.host))?;
    let mut prefs = Prefs::load();
    let s = &mut prefs.settings;
    s.fps = args.fps.unwrap_or(s.fps);
    s.quality = args.quality.unwrap_or(s.quality);
    s.bitrate_mbps = args.bitrate_mbps.unwrap_or(s.bitrate_mbps);
    s.audio = args.sound.unwrap_or(s.audio);
    prefs.auto_resize = args.auto_resize.unwrap_or(prefs.auto_resize);
    SHARE_CLIPBOARD.store(prefs.clipboard, Relaxed);

    let (jobs, job_rx) = mpsc::channel();
    let (input, input_rx) = unbounded_channel();
    let (feedback_tx, feedback) = unbounded_channel();
    let (retry_tx, retry) = unbounded_channel();
    let resize = jobs.clone();
    let handle = window::create(prefs, input.clone(), retry_tx, Box::new(move |s| drop(resize.send(Job::Resize(s)))))?;
    // The desktop starts at the size it will be shown at.
    let shown_at = if args.fullscreen { window::monitor_size(handle.hwnd()) } else { window::client_size(handle.hwnd()) };
    let size = prefs.auto_resize.then(|| desktop_size(shown_at));
    let client = rt.block_on(Client::connect(addr, &args.key, prefs.settings, &screens(size)))?;
    println!("connected to {addr}, which allows up to {} FPS", client.info.max_fps);
    window::connected(handle.hwnd(), size.unwrap_or(shown_at), size, client.info.max_fps);

    let (paste, paste_rx) = unbounded_channel();
    std::thread::Builder::new().name("clipboard".into()).spawn(move || {
        let copied = move |t| {
            if SHARE_CLIPBOARD.load(Relaxed) {
                let _ = input.send(ClientMsg::Clipboard(t));
            }
        };
        if let Err(e) = slip_clipboard::windows::run(paste_rx, Arc::new(copied)) {
            eprintln!("the clipboard is not shared: {e:#}");
        }
    })?;
    let link = Arc::new(LinkState::default());
    let sessions = Sessions {
        host: args.host.clone(),
        key: args.key.clone(),
        wanted: (prefs.settings, size),
        input: input_rx,
        feedback,
        retry,
        jobs,
        paste,
        sound: sound::start(),
        handle,
        link: link.clone(),
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = rt.spawn(sessions.run(client, stopped));

    let fullscreen = args.fullscreen;
    let size = window::client_size(handle.hwnd());
    std::thread::Builder::new().name("video".into()).spawn(move || {
        let r = Video::new(handle.hwnd(), size, args.no_gpu).and_then(|v| show(v, &job_rx, &feedback_tx, handle, &link, &args));
        if let Err(e) = r {
            handle.ended(format!("Video failed: {e:#}"));
        }
    })?;
    window::run(handle, fullscreen)?;
    drop(stop);
    // Lets the goodbye reach the host, so it does not wait for a timeout.
    let _ = rt.block_on(tokio::time::timeout(Duration::from_millis(500), running));
    Ok(())
}

/// What the video thread shows about the connection.
#[derive(Default)]
struct LinkState {
    rtt_us: AtomicU64,
    lost: AtomicBool,
}

/// Keeps the viewer connected, with a new connection whenever the old one breaks.
struct Sessions {
    host: String,
    key: PairingKey,
    /// Settings and desktop size last asked for, for the next connection.
    wanted: (Settings, Option<(u32, u32)>),
    input: UnboundedReceiver<ClientMsg>,
    feedback: UnboundedReceiver<ClientMsg>,
    retry: UnboundedReceiver<()>,
    jobs: mpsc::Sender<Job>,
    paste: UnboundedSender<String>,
    sound: sound::Player,
    handle: Handle,
    link: Arc<LinkState>,
}

impl Sessions {
    async fn run(mut self, mut client: Client, mut stop: tokio::sync::oneshot::Receiver<()>) {
        loop {
            let conn = client.conn.clone();
            let why = tokio::select! {
                why = self.session(client) => why,
                _ = &mut stop => {
                    conn.close(slip_net::close::DONE.into(), b"viewer closed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    return;
                }
            };
            let code = match &why {
                ConnectionError::ApplicationClosed(c) => u32::try_from(c.error_code.into_inner()).ok(),
                _ => None,
            };
            println!("disconnected: {why}");
            self.link.lost.store(true, Relaxed);
            match code {
                // Taking the desktop back by itself would start a fight between two viewers.
                Some(slip_net::close::REPLACED) => self.ask_first("Another viewer has taken over this desktop. Take it back?").await,
                Some(slip_net::close::STOPPED) => self.ask_first("Sharing was stopped on the remote desktop. Connect again?").await,
                _ => {}
            }
            self.handle.title("Slipstream - connection lost, connecting again...".into());
            client = tokio::select! {
                c = self.reconnect() => match c {
                    Ok(c) => c,
                    Err(e) => return self.handle.ended(format!("Could not connect again: {e:#}")),
                },
                _ = &mut stop => return,
            };
            println!("connected again");
            self.link.lost.store(false, Relaxed);
        }
    }

    async fn ask_first(&mut self, question: &str) {
        self.handle.stopped(question.into());
        // Closing the window instead ends the whole program.
        let _ = self.retry.recv().await;
    }

    /// Tries until the host answers. Fails only if it refuses.
    async fn reconnect(&mut self) -> Result<Client> {
        loop {
            // What was typed and clicked meanwhile was not meant for the desktop as it will be.
            while let Ok(m) = self.input.try_recv() {
                note(&mut self.wanted, &m);
            }
            while self.feedback.try_recv().is_ok() {}
            let attempt = async {
                let addr = crate::resolve(&self.host).await?;
                Client::connect(addr, &self.key, self.wanted.0, &screens(self.wanted.1)).await
            };
            match attempt.await {
                Ok(c) => {
                    let _ = self.jobs.send(Job::Restart);
                    return Ok(c);
                }
                Err(e) if e.is::<slip_net::Refused>() => return Err(e),
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    }

    /// Runs one connection to its end and says why it ended.
    async fn session(&mut self, mut client: Client) -> ConnectionError {
        let conn = client.conn.clone();
        let mut frames = client.frames();
        let Self { wanted, input, feedback, jobs, paste, sound, handle, link, .. } = self;
        let pictures = async {
            while let Some(f) = frames.recv().await {
                if jobs.send(Job::Frame(f, Instant::now())).is_err() {
                    return;
                }
            }
        };
        let messages = async {
            while let Ok(Some(msg)) = slip_net::read_msg::<ServerMsg>(&mut client.control).await {
                match msg {
                    ServerMsg::Cursor(c) => handle.cursor(c),
                    ServerMsg::Clipboard(t) if SHARE_CLIPBOARD.load(Relaxed) => drop(paste.send(t)),
                    _ => {}
                }
            }
        };
        let timing = async {
            loop {
                link.rtt_us.store(conn.rtt().as_micros() as u64, Relaxed);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        let all = async {
            tokio::join!(
                pictures, messages, sound.feed(&conn), timing,
                send_all(&conn, input, |m| note(wanted, m)),
                send_all(&conn, feedback, |_| {}),
            )
        };
        tokio::select! {
            why = conn.closed() => why,
            _ = all => unreachable!("the timing never ends"),
        }
    }
}

/// A single screen of this size, or whatever the desktop has.
pub fn screens(size: Option<(u32, u32)>) -> Vec<ScreenMode> {
    size.map(|(width, height)| ScreenMode { width, height, ..Default::default() }).into_iter().collect()
}

/// Remembers what the next connection should start with.
fn note(wanted: &mut (Settings, Option<(u32, u32)>), msg: &ClientMsg) {
    match msg {
        ClientMsg::Settings(s) => wanted.0 = *s,
        ClientMsg::Screens(s) => wanted.1 = s.first().map(|s| (s.width, s.height)),
        _ => {}
    }
}

/// Writes messages in order on a stream of their own. Mouse positions that are already outdated are skipped.
async fn send_all(conn: &Connection, rx: &mut UnboundedReceiver<ClientMsg>, mut seen: impl FnMut(&ClientMsg)) -> Result<()> {
    let mut s = conn.open_uni().await?;
    let mut next = None;
    loop {
        let Some(mut msg) = (match next.take() {
            Some(m) => Some(m),
            None => rx.recv().await,
        }) else {
            return Ok(());
        };
        while matches!(msg, ClientMsg::MouseMove { .. }) {
            match rx.try_recv() {
                Ok(m @ ClientMsg::MouseMove { .. }) => msg = m,
                Ok(m) => {
                    next = Some(m);
                    break;
                }
                Err(_) => break,
            }
        }
        seen(&msg);
        write_msg(&mut s, &msg).await?;
    }
}

fn show(
    mut video: Video, jobs: &mpsc::Receiver<Job>, feedback: &UnboundedSender<ClientMsg>, window: Handle, link: &LinkState,
    args: &Args,
) -> Result<()> {
    println!("decoding on the {}", video.describe());
    let started = Instant::now();
    let (mut since, mut shown, mut bytes) = (Instant::now(), 0u32, 0usize);
    let (mut times, mut gaps, mut last) = (vec![], vec![], None::<Instant>);
    // Slowest wait for this thread, decode and present, in milliseconds.
    let mut worst = [0f32; 3];
    let ms = |t: Instant| t.elapsed().as_secs_f32() * 1e3;
    let mut merged = 0u32;
    let mut waiting_for_key = false;
    let mut failures = 0;
    let mut snapshot = args.snapshot.clone();
    loop {
        let first = match jobs.recv_timeout(Duration::from_millis(500)) {
            Ok(j) => Some(j),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        // Every frame must be decoded, but only the newest one is worth showing.
        let (mut paint, mut arrived) = (false, None);
        for job in first.into_iter().chain(std::iter::from_fn(|| jobs.try_recv().ok())) {
            match job {
                Job::Resize(s) => {
                    video.resize(s)?;
                    paint = true;
                }
                Job::Restart => {
                    video.reset();
                    waiting_for_key = true;
                }
                Job::Frame(f, at) => {
                    let h = &f.header;
                    bytes += f.data.len();
                    if video.size() != Some((h.width, h.height)) {
                        video.set_size((h.width, h.height))?;
                        window.picture((h.width, h.height));
                    }
                    let (data, pixels) = f.data.split_at(h.video_len as usize);
                    if !data.is_empty() && (!waiting_for_key || h.keyframe) {
                        worst[0] = worst[0].max(ms(at));
                        let t = Instant::now();
                        let decoded = tiles::unpack_blocks(&h.changed, h.width, h.height).and_then(|c| video.decode(data, c));
                        worst[1] = worst[1].max(ms(t));
                        match decoded {
                            Ok(new) => {
                                waiting_for_key = false;
                                failures = 0;
                                paint |= new;
                                merged += (new && arrived.is_some()) as u32;
                                arrived = new.then_some(at).or(arrived);
                            }
                            Err(e) => {
                                failures += 1;
                                anyhow::ensure!(failures < 5, "decoder keeps failing: {e:#}");
                                eprintln!("frame {}: {e:#}; asking for a fresh picture", f.header.seq);
                                video.reset();
                                waiting_for_key = true;
                                let _ = feedback.send(ClientMsg::RequestKeyframe { screen: 0 });
                            }
                        }
                    }
                    if !h.tiles.is_empty() {
                        video.exact(&h.tiles, &tiles::unpack(&h.tiles, h.width, h.height, pixels)?)?;
                        paint = true;
                    }
                    let _ = feedback.send(ClientMsg::Ack { screen: h.screen, seq: h.seq });
                }
            }
        }
        if paint {
            let t = Instant::now();
            video.present()?;
            worst[2] = worst[2].max(ms(t));
        }
        if let Some(at) = arrived {
            let now = Instant::now();
            shown += 1;
            times.push((now - at).as_secs_f32() * 1e3);
            if let Some(l) = last.replace(now) {
                gaps.push((now - l).as_secs_f32() * 1e3);
            }
        }
        if snapshot.is_some() && started.elapsed() > Duration::from_secs(3) {
            video.save(&snapshot.take().context("no path")?)?;
        }
        let secs = since.elapsed().as_secs_f32();
        if secs >= 1.0 {
            let max = |v: &[f32]| v.iter().copied().fold(0.0, f32::max);
            let avg = times.iter().fold(0.0, |a, t| a + t) / times.len().max(1) as f32;
            let line = format!(
                "{:.0} FPS, {:.1} Mbps, network {:.1} ms, decode and show {avg:.1} ms",
                shown as f32 / secs, bytes as f32 * 8e-6 / secs, link.rtt_us.load(Relaxed) as f32 / 1e3,
            );
            if args.stats {
                println!(
                    "{line} | slowest: total {:.1}, waiting {:.1}, decode {:.1}, present {:.1} | longest gap {:.1} ms | {merged} skipped",
                    max(&times), worst[0], worst[1], worst[2], max(&gaps),
                );
            }
            if !link.lost.load(Relaxed) {
                window.title(format!("Slipstream - {line}  (Ctrl+Alt+Enter: full screen, Ctrl+Alt+M: menu)"));
            }
            (since, shown, bytes) = (Instant::now(), 0, 0);
            (worst, merged) = ([0.0; 3], 0);
            times.clear();
            gaps.clear();
        }
    }
}
