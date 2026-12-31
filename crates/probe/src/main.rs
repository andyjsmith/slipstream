//! Headless client for testing a host: measures frame pacing and can replay a window drag.

use anyhow::{bail, Context, Result};
use clap::Parser;
use slip_net::{write_msg, Client, PairingKey};
use slip_proto::{ClientHello, audio, tiles, Auth, ClientMsg, MouseButton, ScreenMode, ServerMsg, Settings, TouchPhase, MAX_SCREENS};
use std::{io::Write, net::SocketAddr, path::PathBuf, time::{Duration, Instant}};

#[derive(Parser)]
struct Args {
    host: SocketAddr,
    #[arg(long, env = "SLIP_KEY", hide_env_values = true)]
    key: Option<PairingKey>,
    /// Log in with this account instead of a key. The password comes from SLIP_PASSWORD. Any host is
    /// trusted unless --fingerprint says which
    #[arg(long, conflicts_with = "key")]
    user: Option<String>,
    /// Accept only the host whose certificate has this SHA-256, with or without colons. Any other gets no password
    #[arg(long, value_parser = fingerprint, value_name = "HEX", conflicts_with = "key")]
    fingerprint: Option<[u8; 32]>,
    /// A virtual machine on the host
    #[arg(long, default_value = "")]
    machine: String,
    #[arg(long, default_value_t = 5.0)]
    seconds: f32,
    /// Hold the left button at this point and drag in circles, as "x,y" in 0..1
    #[arg(long, value_parser = point)]
    drag: Option<(f32, f32)>,
    /// Drag to this point and back instead. From 1 on, x is on the next screen
    #[arg(long, value_parser = point)]
    drag_to: Option<(f32, f32)>,
    /// Let go after this many seconds of dragging
    #[arg(long, default_value_t = f32::MAX)]
    drag_seconds: f32,
    /// Click these points one after another, as "x,y" in 0..1
    #[arg(long, value_parser = point)]
    click: Vec<(f32, f32)>,
    /// Then move the mouse by this much every 5 ms, as in games: "x,y" in its own steps
    #[arg(long, value_parser = point, allow_hyphen_values = true)]
    push: Option<(f32, f32)>,
    /// How many times
    #[arg(long, default_value_t = 100)]
    pushes: u32,
    /// Turn the mouse wheel by this many notches after the clicks; more than 0 is down
    #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
    wheel: i32,
    /// Which screen to click and drag on
    #[arg(long, default_value_t = 0)]
    on: u8,
    /// Click the middle and type "echo ok > FILE", to prove that the keyboard works
    #[arg(long)]
    type_file: Option<String>,
    /// Type this after the clicks; \n is Enter. SLIP_TYPE keeps it off the command line
    #[arg(long = "type", env = "SLIP_TYPE", hide_env_values = true)]
    typed: Option<String>,
    /// Press these keys together after the clicks, as evdev codes: 29,56,111 is Ctrl+Alt+Del
    #[arg(long, value_delimiter = ',')]
    chord: Vec<u16>,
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
    /// Most bandwidth to use, in megabits per second; 0 lets the host find out
    #[arg(long, default_value_t = 0)]
    bitrate_mbps: u32,
    /// Do not ask for exact pixels
    #[arg(long)]
    no_exact: bool,
    /// Screens to start with, side by side, as WxH[+DOWN|-UP][@SCALE][,WxH...]
    #[arg(long, value_parser = screens)]
    size: Option<Screens>,
    /// Screens to change to. Can be repeated; the changes are spread evenly over the run
    #[arg(long, value_parser = screens)]
    resize: Vec<Screens>,
    /// Make the first change halfway, and each further one this many milliseconds later
    #[arg(long)]
    resize_ms: Option<u64>,
    /// Put this text on the desktop's clipboard. Texts copied there are always printed
    #[arg(long)]
    copy: Option<String>,
    /// The size of the desktop: auto, viewer, or host
    #[arg(long, default_value = "auto")]
    fit: slip_proto::Fit,
    /// Touch these places, each x,y from 0 to 1: with one finger, or with two if there are two places
    #[arg(long, value_parser = point, num_args = 1..=2)]
    touch: Vec<(f32, f32)>,
    /// Move the fingers by this much, x,y from 0 to 1
    #[arg(long, value_parser = point, allow_hyphen_values = true)]
    swipe: Option<(f32, f32)>,
    /// Hold the fingers for this long before they are lifted
    #[arg(long, default_value_t = 80)]
    hold_ms: u64,
    /// Share a microphone that hears a tone of 440 Hz
    #[arg(long)]
    tone: bool,
    /// Share a camera that sees a white bar on blue, which moves to the right
    #[arg(long)]
    camera: bool,
    /// Pretend to be a slow viewer: wait this long before confirming each frame
    #[arg(long, default_value_t = 0)]
    ack_delay_ms: u64,
}

/// Sends moving pictures until the host wants no more.
async fn film(conn: slip_net::quinn::Connection, m: slip_proto::CameraMode) {
    let send = async {
        let (mut tx, mut rx) = conn.open_bi().await?;
        write_msg(&mut tx, &slip_proto::Opening::Camera(m)).await?;
        let (w, h) = (m.width as usize, m.height as usize);
        let mut tick = tokio::time::interval(Duration::from_secs(1) / m.fps);
        for i in 0usize.. {
            tick.tick().await;
            let bar = i * 8 % w;
            let row: Vec<u8> = (0..w).flat_map(|x| if (bar..bar + 64).contains(&x) { [255; 3] } else { [0, 0, 255] }).collect();
            let mut file = vec![];
            jpeg_encoder::Encoder::new(&mut file, 80).encode(&row.repeat(h), w as u16, h as u16, jpeg_encoder::ColorType::Rgb)?;
            tx.write_all(&(file.len() as u32).to_le_bytes()).await?;
            tx.write_all(&file).await?;
            rx.read_exact(&mut [0]).await?;
        }
        anyhow::Ok(())
    };
    if let Err(e) = send.await {
        println!("the camera stopped: {e}");
    }
}

fn fingerprint(s: &str) -> Result<[u8; 32], String> {
    slip_net::unhex(s).ok_or_else(|| "an identity is 64 hex characters".into())
}

fn point(s: &str) -> Result<(f32, f32), String> {
    let (x, y) = s.split_once(',').ok_or("expected x,y")?;
    Ok((x.parse().map_err(|_| "bad x")?, y.parse().map_err(|_| "bad y")?))
}

#[derive(Clone)]
struct Screens(Vec<ScreenMode>);

fn screens(s: &str) -> Result<Screens, String> {
    let mut x = 0;
    let one = |s: &str| {
        let (size, scale) = s.split_once('@').unwrap_or((s, "0"));
        let (w, h) = size.split_once('x').ok_or("expected WxH")?;
        let n = |s: &str| s.parse::<u32>().map_err(|_| format!("bad number {s}"));
        let (h, y) = h.split_at(h.find(['+', '-']).unwrap_or(h.len()));
        let y = if y.is_empty() { 0 } else { y.parse().map_err(|_| format!("bad number {y}"))? };
        let m = ScreenMode { x, y, width: n(w)?, height: n(h)?, scale: n(scale)? };
        x += m.width as i32;
        Ok::<_, String>(m)
    };
    s.split(',').map(one).collect::<Result<_, _>>().map(Screens)
}

/// The screen that clicks and drags happen on.
static ON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn at(x: f32, y: f32) -> ClientMsg {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
    let next = (x.ceil() - 1.0).max(0.0);
    ClientMsg::MouseMove { screen: ON.load(std::sync::atomic::Ordering::Relaxed) + next as u8, x: c(x - next), y: c(y) }
}

/// Evdev code and shift state for the characters the typing test needs.
fn key_for(c: char) -> Option<(u16, bool)> {
    let row = |s: &str, base: u16| s.find(c).map(|i| (base + i as u16, false));
    match c {
        'A'..='Z' => key_for(c.to_ascii_lowercase()).map(|(k, _)| (k, true)),
        ' ' => Some((57, false)),
        '\n' => Some((28, false)),
        '>' => Some((52, true)),
        _ => row("1234567890-", 2).or(row("qwertyuiop", 16)).or(row("asdfghjkl", 30)).or(row("zxcvbnm,./", 44)),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let a = Args::parse();
    ON.store(a.on, std::sync::atomic::Ordering::Relaxed);
    let settings = Settings { fps: a.fps, quality: a.quality, exact: !a.no_exact, bitrate_mbps: a.bitrate_mbps, fit: a.fit, ..Default::default() };
    let first = a.size.map(|s| s.0).unwrap_or_default();
    let dialed = Client::dial(a.host, a.key.as_ref().map(|k| k.fingerprint).or(a.fingerprint)).await?;
    let auth = match (a.user, &a.key) {
        (Some(user), _) => Auth::Password { user, password: std::env::var("SLIP_PASSWORD").context("SLIP_PASSWORD is not set")? },
        (None, Some(k)) => Auth::Token(k.token),
        _ => bail!("either --key or --user is needed"),
    };
    let mut client = dialed.login(ClientHello { machine: a.machine, settings, screens: first, ..ClientHello::new(auth) }, |w| println!("host: {w}")).await?;
    println!("connected: {:?}", client.info);
    let mut frames = client.frames();
    let mut acks = client.conn.open_uni().await?;
    let mut input = client.conn.open_uni().await?;
    let recorded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if a.camera {
        let size = |width, height| slip_proto::CameraMode { width, height, fps: 30 };
        write_msg(&mut acks, &ClientMsg::Offer(slip_proto::Offer { camera: vec![size(1280, 720), size(1920, 1080), size(640, 480)], ..Default::default() })).await?;
    }
    let mut filming: Option<tokio::task::JoinHandle<()>> = None;
    if a.tone {
        write_msg(&mut acks, &ClientMsg::Offer(slip_proto::Offer { microphone: true, ..Default::default() })).await?;
        let (conn, on) = (client.conn.clone(), recorded.clone());
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(5));
            for seq in 0u32.. {
                tick.tick().await;
                let at = |i: u32| (seq * 240 + i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0;
                let samples: Vec<i16> = (0..480).map(|i| (at(i).sin() * 12_000.0) as i16).collect();
                if on.load(std::sync::atomic::Ordering::Relaxed) && conn.send_datagram(slip_proto::audio::encode(seq, &samples).into()).is_err() {
                    break;
                }
            }
        });
    }
    if let Some(t) = &a.copy {
        write_msg(&mut acks, &ClientMsg::Clipboard(t.clone())).await?;
    }
    let mut dump = a.dump.as_ref().map(std::fs::File::create).transpose()?;

    let (drag_seconds, drag_to) = (a.drag_seconds, a.drag_to);
    let (drag, clicks, chord) = (a.drag, a.click.clone(), a.chord.clone());
    let (push, pushes) = (a.push, a.pushes);
    let (touch, swipe, hold) = (a.touch.clone(), a.swipe, a.hold_ms);
    let (middle, wheel) = (a.type_file.is_some(), a.wheel);
    let text = a.type_file.as_ref().map(|f| format!("echo ok > {f}\n")).or(a.typed.as_ref().map(|t| t.replace("\\n", "\n")));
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
        let mut put = async |phase, by: f32| {
            let swipe = swipe.unwrap_or_default();
            for (finger, (x, y)) in touch.iter().enumerate() {
                let ClientMsg::MouseMove { screen, x, y } = at(x + swipe.0 * by, y + swipe.1 * by) else { continue };
                write_msg(&mut input, &ClientMsg::Touch { screen, finger: finger as u8, phase, x, y }).await?;
            }
            anyhow::Ok(())
        };
        if !touch.is_empty() {
            put(TouchPhase::Down, 0.0).await?;
            for i in 1..=30 {
                if swipe.is_some() {
                    tokio::time::sleep(Duration::from_millis(12)).await;
                    put(TouchPhase::Move, i as f32 / 30.0).await?;
                }
            }
            tokio::time::sleep(Duration::from_millis(hold)).await;
            put(TouchPhase::Up, 1.0).await?;
        }
        for (code, pressed) in chord.iter().map(|c| (*c, true)).chain(chord.iter().rev().map(|c| (*c, false))) {
            write_msg(&mut input, &ClientMsg::Key { code, pressed }).await?;
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        for _ in 0..wheel.abs() {
            write_msg(&mut input, &ClientMsg::Wheel { dx: 0, dy: wheel.signum() * 120 }).await?;
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        if let Some((dx, dy)) = push {
            for _ in 0..pushes {
                write_msg(&mut input, &ClientMsg::MouseMotion { dx: dx as i32, dy: dy as i32 }).await?;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        if let Some(text) = text {
            if middle {
                write_msg(&mut input, &at(0.5, 0.5)).await?;
                write_msg(&mut input, &click(true)).await?;
                write_msg(&mut input, &click(false)).await?;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            for c in text.chars() {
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
                if start.elapsed().as_secs_f32() > drag_seconds {
                    write_msg(&mut input, &click(false)).await?;
                    break;
                }
                let t = start.elapsed().as_secs_f32() * 3.0;
                let (dx, dy) = match drag_to {
                    Some(to) => ((to.0 - x) * (1.0 - t.cos()) / 2.0, (to.1 - y) * (1.0 - t.cos()) / 2.0),
                    None => (0.15 * t.sin(), 0.15 * (1.0 - t.cos())),
                };
                write_msg(&mut input, &at(x + dx, y + dy)).await?;
            }
        }
        std::future::pending::<()>().await;
        anyhow::Ok(())
    });

    let mut sound = (0u32, 0i16);
    let (mut exact, mut still) = ((0usize, 0usize), (0usize, 0usize));
    // Frames with moves, areas and pixels; and pixels that came as video.
    let (mut moved, mut painted) = ((0usize, 0usize, 0usize), 0usize);
    let mut pictures: Vec<((u32, u32), Vec<u8>)> = vec![((0, 0), vec![]); MAX_SCREENS];
    let even = Duration::from_secs_f32(a.seconds / (a.resize.len() + 1) as f32);
    let (first_step, step) = a.resize_ms.map_or((even, even), |ms| (Duration::from_secs_f32(a.seconds / 2.0), Duration::from_millis(ms)));
    let mut next_resize = tokio::time::Instant::now() + first_step;
    let mut resize = a.resize.into_iter().peekable();
    let mut asked = None;
    let end = tokio::time::Instant::now() + Duration::from_secs_f32(a.seconds);
    // The first second holds the opening keyframe and the start of the drag.
    let warm = Instant::now() + Duration::from_secs(1);
    let (mut count, mut bytes, mut keys, mut cursors, mut hidden) = (0u32, 0usize, 0u32, 0u32, 0u32);
    let (mut gaps, mut host, mut last) = (vec![], vec![], None::<Instant>);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => break,
            _ = tokio::time::sleep_until(next_resize), if resize.peek().is_some() => {
                let new = resize.next().context("just checked")?.0;
                next_resize += step;
                write_msg(&mut acks, &ClientMsg::Screens(new)).await?;
                asked = Some(Instant::now());
            }
            d = client.conn.read_datagram() => {
                if let Some((_, s)) = audio::decode(&d?) {
                    sound = (sound.0 + 1, s.iter().fold(sound.1, |m, s| m.max(s.saturating_abs())));
                }
            }
            msg = slip_net::read_known::<ServerMsg>(&mut client.control) => {
                let msg = msg?.with_context(|| format!("host ended the session: {:?}", client.conn.close_reason()))?;
                match msg {
                    ServerMsg::Microphone(on) => {
                        println!("the desktop {} the microphone", if on { "records from" } else { "does not use" });
                        recorded.store(on, std::sync::atomic::Ordering::Relaxed);
                    }
                    ServerMsg::Accepts(a) => println!("{a:?}"),
                    ServerMsg::Camera(mode) => {
                        println!("the desktop films: {mode:?}");
                        filming.take().into_iter().for_each(|t| t.abort());
                        filming = mode.map(|m| tokio::spawn(film(client.conn.clone(), m)));
                    }
                    ServerMsg::Cursor(Some(_)) => cursors += 1,
                    ServerMsg::Cursor(None) => hidden += 1,
                    ServerMsg::Clipboard(t) => println!("copied on the desktop: {} bytes, {:?}", t.len(), t.chars().take(60).collect::<String>()),
                    _ => {}
                }
            }
            f = frames.recv() => {
                let f = f.context("connection lost")?;
                let now = Instant::now();
                let h = &f.header;
                let (video, image, px) = slip_client::stills::split(h, &f.data)?;
                let (shape, canvas) = &mut pictures[usize::from(h.screen)];
                if *shape != (h.width, h.height) {
                    *shape = (h.width, h.height);
                    *canvas = [255, 0, 255].repeat((h.width * h.height) as usize);
                    let after = asked.map(|t: Instant| format!(" {} ms after asking", t.elapsed().as_millis())).unwrap_or_default();
                    println!("screen {} is {}x{}{after}", h.screen, h.width, h.height);
                }
                tiles::check_moves(&h.moves, h.width, h.height)?;
                if !h.moves.is_empty() {
                    let rows = |t: tiles::Tile| (t.y..t.y + t.h).map(move |y| (y * h.width + t.x) as usize * 3..(y * h.width + t.x + t.w) as usize * 3);
                    let lifted: Vec<Vec<u8>> = h.moves.iter().flat_map(|m| rows(m.from())).map(|r| canvas[r].to_vec()).collect();
                    h.moves.iter().flat_map(|m| rows(m.to)).zip(lifted).for_each(|(r, px)| canvas[r].copy_from_slice(&px));
                    moved = (moved.0 + 1, moved.1 + h.moves.len(), moved.2 + h.moves.iter().map(|m| (m.to.w * m.to.h) as usize).sum::<usize>());
                }
                // Video is not decoded here, so its areas are unknown until exact pixels come.
                for t in tiles::unpack_blocks(&h.changed, h.width, h.height)? {
                    painted += (t.w * t.h) as usize;
                    for y in t.y..t.y + t.h {
                        let at = (y * h.width + t.x) as usize * 3;
                        canvas[at..at + t.w as usize * 3].chunks_exact_mut(3).for_each(|p| p.copy_from_slice(&[255, 0, 255]));
                    }
                }
                let s = slip_client::stills::decode(h, image)?;
                for (t, at) in &s.parts {
                    still = (still.0 + (t.w * t.h) as usize, still.1);
                    for (y, row) in s.rows(t, *at).enumerate() {
                        let at = ((t.y as usize + y) * h.width as usize + t.x as usize) * 3;
                        canvas[at..].chunks_exact_mut(3).zip(row.chunks_exact(4)).for_each(|(to, p)| to.copy_from_slice(&[p[2], p[1], p[0]]));
                    }
                }
                still.1 += image.len();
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
                write_msg(&mut acks, &ClientMsg::Ack { screen: f.header.screen, seq: f.header.seq }).await?;
                keys += f.header.keyframe as u32;
                if f.header.video_len == 0 && f.header.stills_len == 0 && f.header.moves.is_empty() { continue }
                if now < warm { continue }
                count += 1;
                bytes += f.data.len();
                host.push(f.header.host_us as f32 / 1e3);
                if let Some(l) = last.replace(now) { gaps.push((now - l).as_secs_f32() * 1e3); }
            }
        }
    }
    client.conn.close(0u32.into(), b"done");
    for (i, (shape, canvas)) in pictures.iter().enumerate().filter(|(_, p)| !p.1.is_empty()) {
        if let Some(path) = &a.shot {
            // The first screen gets the name as given, the others a number before the ending.
            let path = if i == 0 { path.clone() } else { path.with_extension(format!("{i}.ppm")) };
            let mut f = std::fs::File::create(path)?;
            write!(f, "P6 {} {} 255\n", shape.0, shape.1)?;
            f.write_all(canvas)?;
        }
    }
    let secs = (a.seconds - 1.0).max(0.1);
    let stat = |v: &mut Vec<f32>| {
        v.sort_by(f32::total_cmp);
        let q = |p: usize| v.get((v.len() * p / 100).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0);
        format!("p50 {:.1} p95 {:.1} p99 {:.1} max {:.1}", q(50), q(95), q(99), q(100))
    };
    println!(
        "fps {:.1} | gap ms {} | drawn-to-sent ms {} | {:.1} Mbps | keyframes {keys} | cursor shapes {cursors}, hidden {hidden} | rtt {:.1} ms",
        count as f32 / secs, stat(&mut gaps), stat(&mut host), bytes as f32 * 8e-6 / secs, client.conn.rtt().as_secs_f32() * 1e3,
    );
    println!("moved: {:.1} Mpixel in {} areas of {} frames | video: {:.1} Mpixel", moved.2 as f32 / 1e6, moved.1, moved.0, painted as f32 / 1e6);
    println!("still images: {:.1} Mpixel in {:.2} MB", still.0 as f32 / 1e6, still.1 as f32 / 1e6);
    println!(
        "exact: {:.1} Mpixel in {:.2} MB | sound: {} packets, loudest {}",
        exact.0 as f32 / 1e6, exact.1 as f32 / 1e6, sound.0, sound.1
    );
    Ok(())
}
