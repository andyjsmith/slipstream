//! One window's picture: a thread that decodes frames as they arrive and draws them, with the controls on top.

use crate::video::{Surface, Video};
use anyhow::{Context, Result};
use slip_client::{link::{Shared, Update}, stills};
use slip_proto::{tiles, ClientMsg};
use std::{
    path::PathBuf,
    sync::{atomic::Ordering::Relaxed, mpsc, Arc},
    time::{Duration, Instant},
};

pub enum Job {
    Picture(Update),
    Resize((u32, u32)),
    Overlay(Overlay),
    /// Whether to decode on the GPU if possible.
    Hardware(bool),
    /// Everyone who needs the picture is gone.
    Quit,
}

/// What egui drew.
pub struct Overlay {
    pub shapes: Vec<egui::ClippedPrimitive>,
    pub textures: egui::TexturesDelta,
    pub pixels_per_point: f32,
    /// Pixels at the top that the picture has to leave free.
    pub top: u32,
}

#[cfg(not(windows))]
impl Overlay {
    /// Whether drawing the other one gives the same pixels.
    pub fn looks_like(&self, o: &Self) -> bool {
        let same = |(a, b): (&egui::ClippedPrimitive, &egui::ClippedPrimitive)| match (&a.primitive, &b.primitive) {
            (egui::epaint::Primitive::Mesh(m), egui::epaint::Primitive::Mesh(n)) => a.clip_rect == b.clip_rect && m == n,
            _ => false,
        };
        (self.top, self.pixels_per_point, self.shapes.len()) == (o.top, o.pixels_per_point, o.shapes.len()) && self.shapes.iter().zip(&o.shapes).all(same)
    }

    /// Where something is drawn, in pixels of the window.
    #[cfg(target_os = "linux")]
    pub fn places(&self) -> impl Iterator<Item = crate::layout::Area> + '_ {
        self.shapes.iter().map(|s| {
            let r = match &s.primitive {
                egui::epaint::Primitive::Mesh(m) => m.calc_bounds().intersect(s.clip_rect),
                _ => s.clip_rect,
            };
            let (x, y) = ((r.min.x * self.pixels_per_point).floor() as i32 - 1, (r.min.y * self.pixels_per_point).floor() as i32 - 1);
            let (x1, y1) = ((r.max.x * self.pixels_per_point).ceil() as i32 + 1, (r.max.y * self.pixels_per_point).ceil() as i32 + 1);
            crate::layout::Area { x, y, w: (x1 - x).max(0), h: (y1 - y).max(0) }
        })
    }
}

#[derive(Debug)]
pub enum Report {
    /// Whether the GPU can decode. None if nobody knows yet.
    Hardware(Option<bool>),
    Size((u32, u32)),
    Speed { fps: f32, mbps: f32, network_ms: f32, show_ms: f32 },
    Failed(String),
}

#[derive(Clone, Default)]
pub struct Options {
    pub no_gpu: bool,
    /// Decode on the GPU if possible.
    pub hardware: bool,
    pub stats: bool,
    pub snapshot: Option<PathBuf>,
}

/// Starts the thread for the window that shows this screen of the desktop.
pub fn start(
    surface: Surface, size: (u32, u32), screen: u8, shared: Arc<Shared>, options: Options, report: impl Fn(Report) + Send + 'static,
) -> std::io::Result<(mpsc::Sender<Job>, std::thread::JoinHandle<()>)> {
    let (jobs, rx) = mpsc::channel();
    let thread = std::thread::Builder::new().name(format!("screen {screen}")).spawn(move || {
        let r = Video::new(surface, size, options.no_gpu).and_then(|v| show(v, &rx, screen, &shared, options, &report));
        if let Err(e) = r {
            report(Report::Failed(format!("Cannot show the picture: {e:#}")));
        }
    })?;
    Ok((jobs, thread))
}

fn show(
    mut video: Video, jobs: &mpsc::Receiver<Job>, screen: u8, shared: &Shared, options: Options, report: &dyn Fn(Report),
) -> Result<()> {
    let (mut since, mut shown, mut bytes) = (Instant::now(), 0u32, 0usize);
    let (mut times, mut gaps, mut last) = (vec![], vec![], None::<Instant>);
    // Slowest wait for this thread, decode and present, in milliseconds.
    let mut worst = [0f32; 3];
    let ms = |t: Instant| t.elapsed().as_secs_f32() * 1e3;
    let mut merged = 0u32;
    // A window that joins in the middle needs a whole picture first.
    let mut waiting_for_key = true;
    let mut failures = 0;
    let mut first_frame = None::<Instant>;
    let mut snapshot = options.snapshot.clone();
    let (mut how, mut can, mut hardware) = (String::new(), None, options.hardware);
    video.use_hardware(hardware);
    shared.feedback(ClientMsg::RequestKeyframe { screen });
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
                Job::Quit => return Ok(()),
                Job::Resize(s) => {
                    video.resize(s)?;
                    paint = true;
                }
                Job::Overlay(o) => {
                    paint |= video.overlay(o)?;
                }
                Job::Hardware(on) => {
                    if on != hardware {
                        hardware = on;
                        video.use_hardware(on);
                        waiting_for_key = true;
                        shared.feedback(ClientMsg::RequestKeyframe { screen });
                    }
                }
                Job::Picture(Update::Restart) => {
                    video.reset();
                    waiting_for_key = true;
                }
                Job::Picture(Update::Clear) => {
                    video.clear();
                    (waiting_for_key, first_frame) = (true, None);
                    paint = true;
                }
                Job::Picture(Update::Frame(f, at)) => {
                    let h = &f.header;
                    bytes += f.data.len();
                    first_frame.get_or_insert(at);
                    if video.size() != Some((h.width, h.height)) {
                        video.set_size((h.width, h.height))?;
                        report(Report::Size((h.width, h.height)));
                    }
                    let (data, image, pixels) = stills::split(h, &f.data)?;
                    if !h.moves.is_empty() && !waiting_for_key && video.behind() {
                        // The decoder still holds part of what would be moved.
                        video.reset();
                        waiting_for_key = true;
                        shared.feedback(ClientMsg::RequestKeyframe { screen });
                    }
                    if !h.moves.is_empty() && !waiting_for_key {
                        tiles::check_moves(&h.moves, h.width, h.height)?;
                        video.shift(&h.moves)?;
                        paint = true;
                        if data.is_empty() && image.is_empty() {
                            arrived = Some(at);
                        }
                    }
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
                                eprintln!("frame {}: {e:#}; asking for a fresh picture", h.seq);
                                video.reset();
                                waiting_for_key = true;
                                shared.feedback(ClientMsg::RequestKeyframe { screen });
                            }
                        }
                        let now = video.describe();
                        if now != how {
                            println!("screen {screen}: decoding on the {now}");
                            how = now;
                        }
                        if video.hardware() != can {
                            can = video.hardware();
                            report(Report::Hardware(can));
                        }
                    }
                    if !image.is_empty() && !waiting_for_key {
                        video.stills(&stills::decode(h, image)?)?;
                        (paint, arrived) = (true, Some(at));
                    }
                    if !h.tiles.is_empty() {
                        video.exact(&h.tiles, &tiles::unpack(&h.tiles, h.width, h.height, pixels)?)?;
                        paint = true;
                    }
                    shared.feedback(ClientMsg::Ack { screen, seq: h.seq });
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
        if snapshot.is_some() && first_frame.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
            video.save(&snapshot.take().context("no path")?)?;
        }
        let secs = since.elapsed().as_secs_f32();
        if secs >= 1.0 {
            let max = |v: &[f32]| v.iter().copied().fold(0.0, f32::max);
            let show_ms = times.iter().fold(0.0, |a, t| a + t) / times.len().max(1) as f32;
            let (fps, mbps) = (shown as f32 / secs, bytes as f32 * 8e-6 / secs);
            let network_ms = shared.rtt_us.load(Relaxed) as f32 / 1e3;
            if options.stats && first_frame.is_some() {
                println!(
                    "screen {screen}: {fps:.0} FPS, {mbps:.1} Mbps, network {network_ms:.1} ms, decode and show {show_ms:.1} ms | slowest: \
                     total {:.1}, waiting {:.1}, decode {:.1}, present {:.1} | longest gap {:.1} ms | {merged} skipped",
                    max(&times), worst[0], worst[1], worst[2], max(&gaps),
                );
            }
            report(Report::Speed { fps, mbps, network_ms, show_ms });
            (since, shown, bytes) = (Instant::now(), 0, 0);
            (worst, merged) = ([0.0; 3], 0);
            times.clear();
            gaps.clear();
        }
    }
}
