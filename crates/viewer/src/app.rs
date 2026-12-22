use crate::{
    layout::desktop_size,
    prefs::Prefs,
    sound,
    video::Video,
    window::{self, Handle},
    Args,
};
use anyhow::{Context, Result};
use slip_net::{write_msg, Client, Frame};
use slip_proto::{tiles, ClientMsg, ServerMsg};
use std::{
    sync::{atomic::{AtomicU64, Ordering::Relaxed}, mpsc, Arc},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

enum Job {
    Frame(Frame, Instant),
    Resize((u32, u32)),
}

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

    let (jobs, job_rx) = mpsc::channel();
    let (input_tx, input_rx) = unbounded_channel();
    let (feedback_tx, feedback_rx) = unbounded_channel();
    let resize = jobs.clone();
    let handle = window::create(prefs, input_tx, Box::new(move |s| drop(resize.send(Job::Resize(s)))))?;
    // The desktop starts at the size it will be shown at.
    let shown_at = if args.fullscreen { window::monitor_size(handle.hwnd()) } else { window::client_size(handle.hwnd()) };
    let size = prefs.auto_resize.then(|| desktop_size(shown_at));
    let mut client = rt.block_on(Client::connect(addr, &args.key, prefs.settings, size))?;
    let info = client.info.clone();
    println!("connected to {addr}, which allows up to {} FPS", info.max_fps);
    window::connected(handle.hwnd(), (info.width, info.height), size, info.max_fps);
    rt.spawn(sound::run(client.conn.clone()));

    let rtt_us = Arc::new(AtomicU64::new(0));
    let (conn, rtt) = (client.conn.clone(), rtt_us.clone());
    let mut frames = client.frames();
    rt.spawn(async move {
        while let Some(f) = frames.recv().await {
            if jobs.send(Job::Frame(f, Instant::now())).is_err() {
                return;
            }
        }
    });
    let ended = conn.clone();
    rt.spawn(async move {
        while let Ok(Some(msg)) = slip_net::read_msg::<ServerMsg>(&mut client.control).await {
            if let ServerMsg::Cursor(c) = msg {
                handle.cursor(c);
            }
        }
        handle.ended(format!("The session has ended: {}", ended.closed().await));
        drop(client);
    });
    rt.spawn(send_all(conn.clone(), input_rx));
    rt.spawn(send_all(conn.clone(), feedback_rx));
    let c = conn.clone();
    rt.spawn(async move {
        loop {
            rtt.store(c.rtt().as_micros() as u64, Relaxed);
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });

    let fullscreen = args.fullscreen;
    let size = window::client_size(handle.hwnd());
    std::thread::Builder::new().name("video".into()).spawn(move || {
        let r = Video::new(handle.hwnd(), size, args.no_gpu).and_then(|v| show(v, &job_rx, &feedback_tx, handle, &rtt_us, &args));
        if let Err(e) = r {
            handle.ended(format!("Video failed: {e:#}"));
        }
    })?;
    window::run(handle, fullscreen)?;
    conn.close(0u32.into(), b"viewer closed");
    // Lets the goodbye reach the host, so it does not wait for a timeout.
    std::thread::sleep(Duration::from_millis(50));
    Ok(())
}

/// Writes messages in order on a stream of their own. Mouse positions that are already outdated are skipped.
async fn send_all(conn: slip_net::quinn::Connection, mut rx: UnboundedReceiver<ClientMsg>) -> Result<()> {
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
        write_msg(&mut s, &msg).await?;
    }
}

fn show(
    mut video: Video, jobs: &mpsc::Receiver<Job>, feedback: &UnboundedSender<ClientMsg>, window: Handle, rtt_us: &AtomicU64,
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
                                let _ = feedback.send(ClientMsg::RequestKeyframe);
                            }
                        }
                    }
                    if !h.tiles.is_empty() {
                        video.exact(&h.tiles, &tiles::unpack(&h.tiles, h.width, h.height, pixels)?)?;
                        paint = true;
                    }
                    let _ = feedback.send(ClientMsg::Ack { seq: h.seq });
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
                shown as f32 / secs, bytes as f32 * 8e-6 / secs, rtt_us.load(Relaxed) as f32 / 1e3,
            );
            if args.stats {
                println!(
                    "{line} | slowest: total {:.1}, waiting {:.1}, decode {:.1}, present {:.1} | longest gap {:.1} ms | {merged} skipped",
                    max(&times), worst[0], worst[1], worst[2], max(&gaps),
                );
            }
            window.title(format!("Slipstream - {line}  (Ctrl+Alt+Enter: full screen, Ctrl+Alt+M: menu)"));
            (since, shown, bytes) = (Instant::now(), 0, 0);
            (worst, merged) = ([0.0; 3], 0);
            times.clear();
            gaps.clear();
        }
    }
}
