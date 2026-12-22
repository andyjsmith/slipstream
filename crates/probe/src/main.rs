//! Headless client for testing a host: measures frame pacing and can replay a window drag.

use anyhow::{Context, Result};
use clap::Parser;
use slip_net::{write_msg, Client, PairingKey};
use slip_proto::{audio, tiles, ClientMsg, MouseButton, ServerMsg, Settings};
use std::{io::Write, net::SocketAddr, path::PathBuf, time::{Duration, Instant}};

#[derive(Parser)]
struct Args {
    host: SocketAddr,
    #[arg(long, env = "SLIP_KEY", hide_env_values = true)]
    key: PairingKey,
    #[arg(long, default_value_t = 5.0)]
    seconds: f32,
    /// Hold the left button at this point and drag in circles, as "x,y" in 0..1
    #[arg(long, value_parser = point)]
    drag: Option<(f32, f32)>,
    /// Click these points one after another, as "x,y" in 0..1
    #[arg(long, value_parser = point)]
    click: Vec<(f32, f32)>,
    /// Click the middle and type "echo ok > FILE", to prove that the keyboard works
    #[arg(long)]
    type_file: Option<String>,
    /// Write the received H.264 stream to this file
    #[arg(long)]
    dump: Option<PathBuf>,
    /// Save the exact pixels received by the end as a PPM image; areas never refined are pink
    #[arg(long)]
    shot: Option<PathBuf>,
    #[arg(long, default_value_t = 60)]
    fps: u32,
    #[arg(long, default_value_t = 75)]
    quality: u8,
    /// Do not ask for exact pixels
    #[arg(long)]
    no_exact: bool,
    /// Desktop size to start with, as WxH
    #[arg(long, value_parser = size)]
    size: Option<(u32, u32)>,
    /// Desktop size to change to halfway
    #[arg(long, value_parser = size)]
    resize: Option<(u32, u32)>,
    /// Put this text on the desktop's clipboard. Texts copied there are always printed
    #[arg(long)]
    copy: Option<String>,
    /// Pretend to be a slow viewer: wait this long before confirming each frame
    #[arg(long, default_value_t = 0)]
    ack_delay_ms: u64,
}

fn point(s: &str) -> Result<(f32, f32), String> {
    let (x, y) = s.split_once(',').ok_or("expected x,y")?;
    Ok((x.parse().map_err(|_| "bad x")?, y.parse().map_err(|_| "bad y")?))
}

fn size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WxH")?;
    Ok((w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?))
}

fn at(x: f32, y: f32) -> ClientMsg {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
    ClientMsg::MouseMove { x: c(x), y: c(y) }
}

/// Evdev code and shift state for the characters the typing test needs.
fn key_for(c: char) -> Option<(u16, bool)> {
    let row = |s: &str, base: u16| s.find(c).map(|i| (base + i as u16, false));
    match c {
        ' ' => Some((57, false)),
        '\n' => Some((28, false)),
        '>' => Some((52, true)),
        _ => row("1234567890-", 2).or(row("qwertyuiop", 16)).or(row("asdfghjkl", 30)).or(row("zxcvbnm,./", 44)),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let a = Args::parse();
    let settings = Settings { fps: a.fps, quality: a.quality, exact: !a.no_exact, ..Default::default() };
    let mut client = Client::connect(a.host, &a.key, settings, a.size).await?;
    println!("connected: {:?}", client.info);
    let mut frames = client.frames();
    let mut acks = client.conn.open_uni().await?;
    let mut input = client.conn.open_uni().await?;
    if let Some(t) = &a.copy {
        write_msg(&mut acks, &ClientMsg::Clipboard(t.clone())).await?;
    }
    let mut dump = a.dump.as_ref().map(std::fs::File::create).transpose()?;

    let (drag, text, clicks) = (a.drag, a.type_file.clone(), a.click.clone());
    tokio::spawn(async move {
        let click = |pressed| ClientMsg::MouseButton { button: MouseButton::Left, pressed };
        tokio::time::sleep(Duration::from_millis(500)).await;
        for (x, y) in clicks {
            for m in [at(x, y), click(true), click(false)] {
                write_msg(&mut input, &m).await?;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if let Some(file) = text {
            write_msg(&mut input, &at(0.5, 0.5)).await?;
            write_msg(&mut input, &click(true)).await?;
            write_msg(&mut input, &click(false)).await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            for c in format!("echo ok > {file}\n").chars() {
                let (code, shift) = key_for(c).with_context(|| format!("cannot type {c:?}"))?;
                for (code, pressed) in [(42, true), (code, true), (code, false), (42, false)] {
                    if code != 42 || shift {
                        write_msg(&mut input, &ClientMsg::Key { code, pressed }).await?;
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
        if let Some((x, y)) = drag {
            write_msg(&mut input, &at(x, y)).await?;
            tokio::time::sleep(Duration::from_millis(100)).await;
            write_msg(&mut input, &click(true)).await?;
            let start = Instant::now();
            // 500 Hz, like a gaming mouse, so that the mouse never limits the frame rate.
            let mut tick = tokio::time::interval(Duration::from_millis(2));
            loop {
                tick.tick().await;
                let t = start.elapsed().as_secs_f32() * 3.0;
                write_msg(&mut input, &at(x + 0.15 * t.sin(), y + 0.15 * (1.0 - t.cos()))).await?;
            }
        }
        std::future::pending::<()>().await;
        anyhow::Ok(())
    });

    let mut sound = (0u32, 0i16);
    let mut exact = (0usize, 0usize);
    let mut shape = (0, 0);
    let mut canvas: Vec<u8> = vec![];
    let half = tokio::time::Instant::now() + Duration::from_secs_f32(a.seconds / 2.0);
    let mut resize = a.resize;
    let mut asked = None;
    let end = tokio::time::Instant::now() + Duration::from_secs_f32(a.seconds);
    // The first second holds the opening keyframe and the start of the drag.
    let warm = Instant::now() + Duration::from_secs(1);
    let (mut count, mut bytes, mut keys, mut cursors) = (0u32, 0usize, 0u32, 0u32);
    let (mut gaps, mut host, mut last) = (vec![], vec![], None::<Instant>);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => break,
            _ = tokio::time::sleep_until(half), if resize.is_some() => {
                let (width, height) = resize.take().context("just checked")?;
                write_msg(&mut acks, &ClientMsg::Resize { width, height }).await?;
                asked = Some(Instant::now());
            }
            d = client.conn.read_datagram() => {
                if let Some((_, s)) = audio::decode(&d?) {
                    sound = (sound.0 + 1, s.iter().fold(sound.1, |m, s| m.max(s.saturating_abs())));
                }
            }
            msg = slip_net::read_msg::<ServerMsg>(&mut client.control) => {
                let msg = msg?.with_context(|| format!("host ended the session: {:?}", client.conn.close_reason()))?;
                match msg {
                    ServerMsg::Cursor(Some(_)) => cursors += 1,
                    ServerMsg::Clipboard(t) => println!("copied on the desktop: {} bytes, {:?}", t.len(), t.chars().take(60).collect::<String>()),
                    _ => {}
                }
            }
            f = frames.recv() => {
                let f = f.context("connection lost")?;
                let now = Instant::now();
                let h = &f.header;
                let (video, px) = f.data.split_at(h.video_len as usize);
                if shape != (h.width, h.height) {
                    shape = (h.width, h.height);
                    canvas = [255, 0, 255].repeat((h.width * h.height) as usize);
                    let after = asked.map(|t: Instant| format!(" {} ms after asking", t.elapsed().as_millis())).unwrap_or_default();
                    println!("picture is {}x{}{after}", h.width, h.height);
                }
                tiles::unpack_blocks(&h.changed, h.width, h.height)?;
                if !h.tiles.is_empty() {
                    let bgra = tiles::unpack(&h.tiles, h.width, h.height, px)?;
                    exact = (exact.0 + bgra.len() / 4, exact.1 + px.len());
                    let mut from = bgra.chunks_exact(4);
                    for t in &h.tiles {
                        for y in t.y..t.y + t.h {
                            let at = (y * h.width + t.x) as usize * 3;
                            for (to, p) in canvas[at..at + t.w as usize * 3].chunks_exact_mut(3).zip(&mut from) {
                                to.copy_from_slice(&[p[2], p[1], p[0]]);
                            }
                        }
                    }
                }
                if let Some(d) = &mut dump { d.write_all(video)?; }
                if a.ack_delay_ms > 0 { tokio::time::sleep(Duration::from_millis(a.ack_delay_ms)).await; }
                write_msg(&mut acks, &ClientMsg::Ack { seq: f.header.seq }).await?;
                keys += f.header.keyframe as u32;
                if f.header.video_len == 0 { continue }
                if now < warm { continue }
                count += 1;
                bytes += f.data.len();
                host.push(f.header.host_us as f32 / 1e3);
                if let Some(l) = last.replace(now) { gaps.push((now - l).as_secs_f32() * 1e3); }
            }
        }
    }
    client.conn.close(0u32.into(), b"done");
    if let Some(path) = &a.shot {
        let mut f = std::fs::File::create(path)?;
        write!(f, "P6 {} {} 255\n", shape.0, shape.1)?;
        f.write_all(&canvas)?;
    }
    let secs = (a.seconds - 1.0).max(0.1);
    let stat = |v: &mut Vec<f32>| {
        v.sort_by(f32::total_cmp);
        let q = |p: usize| v.get((v.len() * p / 100).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0);
        format!("p50 {:.1} p95 {:.1} p99 {:.1} max {:.1}", q(50), q(95), q(99), q(100))
    };
    println!(
        "fps {:.1} | gap ms {} | drawn-to-sent ms {} | {:.1} Mbps | keyframes {keys} | cursor shapes {cursors} | rtt {:.1} ms",
        count as f32 / secs, stat(&mut gaps), stat(&mut host), bytes as f32 * 8e-6 / secs, client.conn.rtt().as_secs_f32() * 1e3,
    );
    println!(
        "exact: {:.1} Mpixel in {:.2} MB | sound: {} packets, loudest {}",
        exact.0 as f32 / 1e6, exact.1 as f32 / 1e6, sound.0, sound.1
    );
    Ok(())
}
