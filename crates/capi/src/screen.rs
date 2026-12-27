//! One screen: a thread that decodes its frames as they arrive and hands the picture to the program.

use crate::{Program, SlipPicture, SlipRect};
use anyhow::Result;
use slip_client::{canvas::Canvas, link::{Shared, Update}, stills};
use slip_proto::{tiles::{self, Tile}, ClientMsg};
use std::{
    sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, mpsc, Arc},
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub const MAX_TEXT: usize = 1 << 20;

#[derive(Default)]
pub struct State {
    /// Width and height in one, so that they always belong together.
    size: AtomicU64,
    /// Frames per second and megabits per second, as the bits of two floats.
    speed: AtomicU64,
    pub on_gpu: AtomicBool,
}

impl State {
    pub fn size(&self) -> (u32, u32) {
        let s = self.size.load(Relaxed);
        ((s >> 32) as u32, s as u32)
    }
    pub fn speed(&self) -> (f32, f32) {
        let s = self.speed.load(Relaxed);
        (f32::from_bits((s >> 32) as u32), f32::from_bits(s as u32))
    }
}

pub fn start(screen: usize, shared: &Arc<Shared>, program: Program, gpu: bool) -> std::io::Result<(Arc<State>, JoinHandle<()>)> {
    let state = Arc::<State>::default();
    let (to, updates) = mpsc::channel();
    let (st, sh) = (state.clone(), shared.clone());
    let thread = std::thread::Builder::new().name(format!("slip screen {screen}")).spawn(move || run(screen as u8, &sh, program, gpu, &st, &updates))?;
    shared.show_on(screen, Some(Box::new(move |u| to.send(u).is_ok())));
    Ok((state, thread))
}

fn run(screen: u8, shared: &Shared, program: Program, gpu: bool, state: &State, updates: &mpsc::Receiver<Update>) {
    let mut canvas = Canvas::new(gpu);
    let mut waiting_for_key = true;
    let mut last_asked = None::<Instant>;
    let (mut since, mut shown, mut bytes) = (Instant::now(), 0u32, 0usize);
    loop {
        let first = match updates.recv_timeout(Duration::from_millis(500)) {
            Ok(u) => Some(u),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let mut changed: Vec<Tile> = vec![];
        let mut done = vec![];
        // Every frame must be decoded, but only the newest picture is worth handing over.
        for u in first.into_iter().chain(std::iter::from_fn(|| updates.try_recv().ok())) {
            match u {
                Update::Restart | Update::Clear => {
                    canvas.reset();
                    waiting_for_key = true;
                }
                Update::Frame(f, _) => {
                    let h = &f.header;
                    bytes += f.data.len();
                    let mut frame = || -> Result<()> {
                        if canvas.set_size((h.width, h.height))? {
                            state.size.store(u64::from(h.width) << 32 | u64::from(h.height), Relaxed);
                            changed = vec![Tile { x: 0, y: 0, w: h.width, h: h.height }];
                        }
                        let (data, image, pixels) = stills::split(h, &f.data)?;
                        if !waiting_for_key {
                            tiles::check_moves(&h.moves, h.width, h.height)?;
                            canvas.shift(&h.moves);
                            changed.extend(h.moves.iter().map(|m| m.to));
                        }
                        if !data.is_empty() && (!waiting_for_key || h.keyframe) {
                            let blocks = tiles::unpack_blocks(&h.changed, h.width, h.height)?;
                            changed.extend(canvas.decode(data, blocks)?);
                            waiting_for_key = false;
                        }
                        if !image.is_empty() && !waiting_for_key {
                            let s = stills::decode(h, image)?;
                            canvas.stills(&s)?;
                            changed.extend(s.parts.iter().map(|p| p.0));
                        }
                        if !h.tiles.is_empty() {
                            canvas.exact(&h.tiles, &tiles::unpack(&h.tiles, h.width, h.height, pixels)?)?;
                            changed.extend(&h.tiles);
                        }
                        Ok(())
                    };
                    if let Err(e) = frame() {
                        canvas.reset();
                        waiting_for_key = true;
                        // Not over and over, should the decoder never like what it gets.
                        if last_asked.is_none_or(|t| t.elapsed() > Duration::from_millis(200)) {
                            eprintln!("frame {}: {e:#}; asking for a fresh picture", h.seq);
                            shared.feedback(ClientMsg::RequestKeyframe { screen });
                            last_asked = Some(Instant::now());
                        }
                    }
                    done.push(h.seq);
                }
            }
        }
        if !changed.is_empty() {
            let (width, height) = canvas.size();
            let rects: Vec<_> = changed.iter().map(|t| SlipRect { x: t.x, y: t.y, width: t.w, height: t.h }).collect();
            let p = SlipPicture {
                screen: screen.into(), width, height, stride: width as usize * 4, pixels: canvas.pixels().as_ptr(), changed: rects.as_ptr(),
                changed_count: rects.len(),
            };
            (program.picture)(program.data, &p);
            shown += 1;
            state.on_gpu.store(canvas.describe() != "CPU", Relaxed);
        }
        // Only now, so that a program that cannot keep up gets fewer frames instead of old ones.
        done.into_iter().for_each(|seq| shared.feedback(ClientMsg::Ack { screen, seq }));
        let secs = since.elapsed().as_secs_f32();
        if secs >= 1.0 {
            let (fps, mbps) = (shown as f32 / secs, bytes as f32 * 8e-6 / secs);
            state.speed.store(u64::from(fps.to_bits()) << 32 | u64::from(mbps.to_bits()), Relaxed);
            (since, shown, bytes) = (Instant::now(), 0, 0);
        }
    }
}
