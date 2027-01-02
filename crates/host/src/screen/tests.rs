use super::*;
use crate::codec::{Encoder, EncoderSettings, Limit};
use std::sync::Arc;

const W: usize = 64;
const H: usize = 48;

fn shot<'a>(bgra: &'a [u8], w: usize, h: usize, rects: &'a [Rect]) -> Captured<'a> {
    Captured { bgra, stride: w * 4, width: w, height: h, first_row: 0, rects, pts_us: 1 }
}

fn settings(fps: u32, exact: bool) -> Settings {
    Settings { fps, exact, ..Default::default() }
}

fn seq_of(w: &Work) -> u64 {
    match w {
        Work::Video { seq, .. } | Work::Exact { seq, .. } => *seq,
    }
}

#[test]
fn rects_map_to_blocks_and_are_clipped() {
    let r = |x, y, w, h| blocks_of(&Rect { x, y, w, h }, 4, 3);
    assert_eq!(r(0, 0, 16, 16), Some(((0, 1), (0, 1))));
    assert_eq!(r(15, 15, 2, 2), Some(((0, 2), (0, 2))));
    assert_eq!(r(-10, -10, 12, 12), Some(((0, 1), (0, 1))));
    assert_eq!(r(60, 40, 500, i32::MAX), Some(((3, 4), (2, 3))));
    assert_eq!(r(64, 0, 5, 5), None);
    assert_eq!(r(0, 0, 0, 5), None);
}

#[test]
fn only_real_changes_count_and_skipped_frames_add_up() {
    let s = Screen::new(8, 240);
    let mut px = vec![200u8; W * H * 4];
    let mut e = Encoding::new();
    s.attach(1, settings(0, false));
    s.update(&shot(&px, W, H, &[]));
    let Work::Video { seq: 0, keyframe: true, .. } = s.next(&mut e) else { panic!() };
    // Two captures before the encoder looks again: both changes must survive, and nothing else.
    px[0] = 1;
    s.update(&shot(&px, W, H, &[]));
    px[(47 * W + 63) * 4] = 1;
    s.update(&shot(&px, W, H, &[Rect { x: 63, y: 47, w: 1, h: 1 }]));
    let Work::Video { seq: 1, keyframe: false, changed, stills, .. } = s.next(&mut e) else { panic!() };
    // So little goes as a still image, and the video leaves it alone.
    assert!(changed.is_empty() && !e.unchanged.contains(&0));
    let t = tiles::unpack_blocks(&stills, W as u32, H as u32).unwrap();
    assert_eq!(t.iter().map(|t| (t.x, t.y)).collect::<Vec<_>>(), [(0, 0), (48, 32)]);
}

#[test]
fn padding_bytes_are_not_changes() {
    let s = Screen::new(8, 60);
    let mut px = vec![9u8; W * H * 4];
    s.update(&shot(&px, W, H, &[]));
    s.lock().any_changed = false;
    px.iter_mut().skip(3).step_by(4).for_each(|a| *a = 77);
    s.update(&shot(&px, W, H, &[]));
    assert!(!s.lock().any_changed);
}

#[test]
fn partial_captures_land_in_the_right_rows() {
    let s = Screen::new(8, 60);
    s.update(&shot(&vec![0; W * H * 4], W, H, &[]));
    let part = vec![5u8; W * 10 * 4];
    let r = [Rect { x: 0, y: 20, w: W as i32, h: 10 }];
    s.update(&Captured { bgra: &part, stride: W * 4, width: W, height: H, first_row: 20, rects: &r, pts_us: 1 });
    let g = s.lock();
    let rows: Vec<usize> = (0..H).filter(|y| g.bgra[y * W * 4] == 5).collect();
    assert_eq!(rows, (20..30).collect::<Vec<_>>());
}

#[test]
fn resting_blocks_are_sent_exactly_once() {
    let s = Screen::new(8, 240);
    let px: Vec<u8> = (0..W * H * 4).map(|i| (i % 251) as u8).collect();
    let mut e = Encoding::new();
    s.attach(1, settings(0, true));
    let id = 1;
    s.update(&shot(&px, W, H, &[]));
    let start = Instant::now();
    assert!(matches!(s.next(&mut e), Work::Video { .. }));
    let Work::Exact { tiles, seq: 1, .. } = s.next(&mut e) else { panic!() };
    assert!(start.elapsed() >= REST - Duration::from_millis(5));
    assert_eq!(tiles.len(), 3); // one strip per block row
    assert_eq!(e.pixels, px);
    assert!(s.lock().blocks.iter().all(|b| b.exact));
    s.request_keyframe(id);
    assert!(matches!(s.next(&mut e), Work::Video { keyframe: true, .. }));
    assert!(s.lock().blocks.iter().all(|b| !b.exact));
}

#[test]
fn a_new_size_starts_over() {
    let s = Screen::new(8, 240);
    let mut e = Encoding::new();
    s.attach(1, settings(0, false));
    s.update(&shot(&vec![0; W * H * 4], W, H, &[]));
    s.next(&mut e);
    s.update(&shot(&vec![7; 33 * 35 * 4], 33, 35, &[]));
    assert!(matches!(s.next(&mut e), Work::Video { keyframe: true, .. }));
    assert_eq!((e.picture.width, e.picture.height, e.unchanged.len()), (32, 34, 6));
}

#[test]
fn a_full_pipe_waits_for_an_ack() {
    let s = Arc::new(Screen::new(2, 240));
    let mut px = vec![9u8; W * H * 4];
    s.attach(1, settings(0, false));
    let id = 1;
    let (tx, rx) = std::sync::mpsc::channel();
    let t = s.clone();
    std::thread::spawn(move || {
        let mut e = Encoding::new();
        while tx.send(seq_of(&t.next(&mut e))).is_ok() {}
    });
    let mut change = || {
        px[0] = px[0].wrapping_add(1);
        s.update(&shot(&px, W, H, &[]));
    };
    let soon = Duration::from_secs(2);
    change();
    assert_eq!(rx.recv_timeout(soon).unwrap(), 0);
    change();
    assert_eq!(rx.recv_timeout(soon).unwrap(), 1);
    change();
    assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    s.ack(id + 1, 0); // some other viewer
    s.ack(id, 7); // never sent
    assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    s.ack(id, 0);
    assert_eq!(rx.recv_timeout(soon).unwrap(), 2);
}

#[test]
fn frame_rate_follows_the_viewer() {
    let s = Arc::new(Screen::new(1000, 240));
    s.attach(1, settings(50, false));
    let id = 1;
    let t = s.clone();
    let count = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let c = count.clone();
    std::thread::spawn(move || {
        let mut e = Encoding::new();
        loop {
            t.next(&mut e);
            c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let mut px = vec![0u8; W * H * 4];
    let mut run = || {
        let (before, start) = (count.load(std::sync::atomic::Ordering::Relaxed), Instant::now());
        while start.elapsed() < Duration::from_secs(1) {
            px[0] = px[0].wrapping_add(1);
            s.update(&shot(&px, W, H, &[]));
            std::thread::sleep(Duration::from_millis(2));
        }
        count.load(std::sync::atomic::Ordering::Relaxed) - before
    };
    let slow = run();
    s.configure(id, settings(100, false));
    let fast = run();
    assert!((46..=56).contains(&slow), "{slow}");
    assert!((90..=110).contains(&fast), "{fast}");
}

#[test]
fn encodes_a_keyframe_then_a_small_update() {
    let (w, h) = (1920, 1080);
    let mut px: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 + i / 977) as u8).collect();
    let s = Screen::new(3, 240);
    let mut e = Encoding::new();
    let cfg = EncoderSettings { fps: 60, threads: 2, quality: 20.0, thorough: false };
    let mut x = Encoder::new(w, h, &cfg, Limit { kbps: 100_000, burst: 4.0 }).unwrap();
    s.attach(1, settings(0, false));
    s.update(&shot(&px, w, h, &[]));
    s.next(&mut e);
    let (key, is_key) = x.encode(&mut e.picture, &mut e.unchanged, true).unwrap();
    assert!(is_key && key.starts_with(&[0, 0, 0, 1]));
    px[(100 * w + 100) * 4] ^= 0xff;
    s.update(&shot(&px, w, h, &[Rect { x: 100, y: 100, w: 20, h: 20 }]));
    s.next(&mut e);
    let (delta, is_key) = x.encode(&mut e.picture, &mut e.unchanged, false).unwrap();
    assert!(!is_key && delta.len() * 10 < key.len(), "{} vs {}", delta.len(), key.len());
}

#[test]
fn colors_match_bt709() {
    let mut p = Picture::black(16, 16);
    for (bgr, want) in [([255, 255, 255], [235, 128, 128]), ([0, 0, 0], [16, 128, 128]), ([0, 0, 255], [63, 102, 240]), ([255, 0, 0], [32, 240, 118])] {
        p.convert(&[bgr[0], bgr[1], bgr[2], 255].repeat(256), &[true]);
        for (got, want) in p.first_pixel().iter().zip(want) {
            assert!(got.abs_diff(want) <= 1, "{bgr:?}: {got} vs {want}");
        }
    }
}

#[test]
fn a_screen_that_comes_back_counts_on() {
    let (s, px, mut e) = (Screen::new(8, 240), vec![200u8; W * H * 4], Encoding::new());
    s.update(&shot(&px, W, H, &[]));
    s.attach(1, settings(0, false));
    assert_eq!(seq_of(&s.next(&mut e)), 0);
    s.detach(1);
    s.attach(1, settings(0, false));
    let Work::Video { seq: 1, keyframe: true, .. } = s.next(&mut e) else { panic!() };
    // Someone else starts anew.
    s.detach(1);
    s.attach(2, settings(0, false));
    assert_eq!(seq_of(&s.next(&mut e)), 0);
}

#[test]
fn the_limit_changes_without_a_new_start() {
    let (w, h) = (640, 480);
    let cfg = EncoderSettings { fps: 60, threads: 2, quality: 20.0, thorough: false };
    let mut x = Encoder::new(w, h, &cfg, Limit { kbps: 200_000, burst: 4.0 }).unwrap();
    let mut p = Picture::black(w, h);
    let (mut noise, mut keys) = (1u32, 0);
    // Something that never compresses well.
    let mut second = |x: &mut Encoder| {
        let mut bytes = 0;
        for _ in 0..30 {
            let px: Vec<u8> = (0..w * h * 4).map(|_| { noise = noise.wrapping_mul(1664525).wrapping_add(1013904223); (noise >> 26) as u8 + 90 }).collect();
            p.convert(&px, &vec![true; w / 16 * h.div_ceil(16)]);
            let (data, key) = x.encode(&mut p, &mut vec![0; w * h / 256], false).unwrap();
            (bytes, keys) = (bytes + data.len(), keys + u32::from(key));
        }
        bytes
    };
    let much = second(&mut x);
    x.limit(Limit { kbps: 4000, burst: 1.0 }).unwrap();
    second(&mut x);
    let little = second(&mut x);
    x.limit(Limit { kbps: 200_000, burst: 4.0 }).unwrap();
    let again = second(&mut x);
    // 4 Mbit/s for half a second are 250 kB.
    assert!(little < 300_000 && little * 3 < much && again > much / 2, "{much} {little} {again}");
    assert_eq!(keys, 1);
}

#[test]
fn exact_pixels_that_are_too_much_come_later() {
    let (w, h) = (640, 64);
    let s = Screen::new(9, 1000);
    s.attach(1, settings(0, true));
    s.update(&shot(&vec![7; w * h * 4], w, h, &[]));
    let mut enc = Encoding::new();
    assert!(matches!(s.next(&mut enc), Work::Video { .. }));
    let mut seen = vec![0; w / BLOCK * (h / BLOCK)];
    let mut rounds = 0;
    while seen.contains(&0) {
        let Work::Exact { mut tiles, .. } = s.next(&mut enc) else { panic!("nothing moved") };
        assert!(tiles.iter().all(|t| t.w as usize <= STRIP * BLOCK));
        // Only the first one fits.
        let fit = that_fit(&tiles, 1000 * tiles.len(), 400);
        assert_eq!(fit, 1);
        let rest = tiles.split_off(fit);
        s.put_back(&mut enc, &tiles, &rest);
        for t in tiles {
            (0..t.w as usize / BLOCK).for_each(|x| seen[t.y as usize / BLOCK * (w / BLOCK) + t.x as usize / BLOCK + x] += 1);
        }
        s.ack(1, rounds + 1);
        rounds += 1;
    }
    assert!(seen.iter().all(|n| *n == 1), "{seen:?}");
}

#[test]
fn big_changes_hold_exact_pixels_back_and_small_ones_do_not() {
    let (w, h) = (320, 320);
    let s = Screen::new(1000, 1000);
    let mut e = Encoding::new();
    s.attach(1, settings(0, true));
    // How long after the last change the exact pixels come, when this many rows of blocks go on changing for a while.
    let mut wait = |rows: usize| {
        let mut px = vec![0u8; w * h * 4];
        let mut start = Instant::now();
        for i in 1..=8u8 {
            px[..rows * BLOCK * w * 4].fill(i * 9 + rows as u8);
            // From before the last change on, as a busy computer can sleep for much longer than it should.
            start = Instant::now();
            s.update(&shot(&px, w, h, &[]));
            assert!(matches!(s.next(&mut e), Work::Video { .. }));
            std::thread::sleep(Duration::from_millis(5));
        }
        while !matches!(s.next(&mut e), Work::Exact { .. }) {}
        let took = start.elapsed();
        while s.lock().blocks.iter().any(|b| !b.exact) {
            s.next(&mut e);
        }
        took
    };
    wait(20);
    let big = wait(20);
    assert!(big >= CALM, "{big:?}");
    // A busy computer can take longer at times. But if they were held back, it would be that long each time.
    let small: Vec<_> = (0..5).map(|_| wait(1)).collect();
    assert!(small.iter().any(|t| *t < CALM), "{small:?}");
}

#[test]
fn a_scrolled_page_is_moved_and_stays_exact() {
    let (w, h) = (640, 480);
    let page: Vec<u8> = (0..w * (h + 64)).flat_map(|i| [(i * i / 9 % 251) as u8, (i / 7 % 13) as u8, (i % 5) as u8, 0]).collect();
    let s = Screen::new(1000, 1000);
    let mut e = Encoding::new();
    s.attach(1, settings(0, true));
    s.update(&shot(&page[..w * h * 4], w, h, &[]));
    s.next(&mut e);
    while s.lock().blocks.iter().any(|b| !b.exact) {
        assert!(matches!(s.next(&mut e), Work::Exact { .. }));
    }
    s.update(&shot(&page[64 * w * 4..], w, h, &[]));
    let Work::Video { changed, stills, moves, keyframe: false, .. } = s.next(&mut e) else { panic!() };
    assert_eq!(moves, [Move { to: Tile { x: 0, y: 0, w: 640, h: 416 }, x: 0, y: 64 }]);
    // The new rows at the bottom come as a still image, and only they need exact pixels later.
    let new = tiles::unpack_blocks(&stills, w as u32, h as u32).unwrap();
    assert!(changed.is_empty() && new.iter().all(|t| t.y >= 416) && new.len() == 4);
    let settled = std::mem::take(&mut e.settled);
    s.lock().settle(&e, &settled);
    assert_eq!(s.lock().blocks.iter().filter(|b| !b.exact).count(), 4 * 40);
    let all = e.whole();
    assert!(tiles::unpack_blocks(&all, w as u32, h as u32).unwrap().len() == 30 && !e.unchanged.contains(&1));
}

#[test]
fn video_brings_outdated_neighbors_along() {
    // Ten rows of ten blocks.
    let (w, h) = (160, 160);
    let s = Screen::new(1000, 1000);
    let mut e = Encoding::new();
    s.attach(1, settings(0, false));
    let mut px = vec![10u8; w * h * 4];
    s.update(&shot(&px, w, h, &[]));
    s.next(&mut e);
    let fill = |px: &mut [u8], (x, y): (usize, usize), v: u8| (0..16).for_each(|r| px[((y * 16 + r) * w + x * 16) * 4..][..64].fill(v));
    // Two blocks come as a still image, which leaves the video behind.
    fill(&mut px, (3, 3), 200);
    fill(&mut px, (8, 8), 200);
    s.update(&shot(&px, w, h, &[]));
    assert!(matches!(s.next(&mut e), Work::Video { stills, .. } if !stills.is_empty()));
    assert!(!e.unchanged.contains(&0));
    // Then more changes at once than fit an image.
    (4..8).flat_map(|x| (0..10).map(move |y| (x, y))).filter(|b| *b != (7, 8)).for_each(|b| fill(&mut px, b, 90));
    s.update(&shot(&px, w, h, &[]));
    let Work::Video { changed, stills, .. } = s.next(&mut e) else { panic!() };
    assert!(stills.is_empty());
    let shown = tiles::unpack_blocks(&changed, w as u32, h as u32).unwrap().iter().map(|t| t.w * t.h / 256).sum::<u32>();
    // The viewer does not show the neighbors, as it has better ones.
    assert_eq!((shown, e.unchanged.iter().filter(|u| **u == 0).count()), (39, 41));
    assert!(e.unchanged[3 * 10 + 3] == 0 && e.unchanged[8 * 10 + 8] == 0 && !e.outdated.contains(&true));
}

#[test]
fn what_keeps_changing_goes_as_video() {
    let blocks = |n: usize| (0..1000).map(|i| i < n).collect::<Vec<_>>();
    let mut e = Encoding::new();
    let mut stills = |changed: &[bool], in_place, mode| e.suits_stills(changed, false, in_place, mode);
    assert!(stills(&blocks(100), true, Mode::Speed));
    assert!(!stills(&blocks(100), true, Mode::LowBandwidth));
    assert!(!stills(&blocks(500), true, Mode::Speed));
    // An animation is recognized after a few pictures, and forgotten after it ended.
    let steady = (0..10).map(|_| stills(&blocks(100), true, Mode::Speed)).collect::<Vec<_>>();
    assert!(steady[0] && !steady[9], "{steady:?}");
    // A dragged window is new every time.
    for _ in 0..30 {
        stills(&blocks(0), true, Mode::Speed);
    }
    assert!((0..20).all(|_| stills(&blocks(100), false, Mode::Speed)));
    for _ in 0..30 {
        stills(&blocks(0), true, Mode::Speed);
    }
    assert!(stills(&blocks(100), true, Mode::Speed));
    assert!(!e.suits_stills(&blocks(100), true, true, Mode::Speed));
    // On a slow network the smaller video is worth its time.
    e.room = 1000;
    assert!(!e.suits_stills(&blocks(100), false, true, Mode::Speed));
}

#[test]
fn text_becomes_exact_while_it_moves() {
    let (w, h) = (320, 240);
    let page: Vec<u8> = (0..w * (h + 2000)).flat_map(|i| [(i * i / 9 % 251) as u8, (i / 7 % 13) as u8, (i % 5) as u8, 0]).collect();
    let s = Arc::new(Screen::new(1000, 1000));
    s.attach(1, settings(0, true));
    let mut e = Encoding::new();
    s.update(&shot(&page[..w * h * 4], w, h, &[]));
    s.next(&mut e);
    // Scrolls without a break, but stays on the screen for longer than `PATIENCE`. There must be time left between two
    // pictures even without optimizations.
    let t = s.clone();
    let scroll = std::thread::spawn(move || {
        for i in 1..=50 {
            t.update(&shot(&page[i * 3 * w * 4..], w, h, &[]));
            std::thread::sleep(Duration::from_millis(40));
        }
    });
    let mut exact = 0;
    while !scroll.is_finished() {
        if let Work::Exact { tiles, .. } = s.next(&mut e) {
            exact += tiles.iter().map(|t| t.w * t.h).sum::<u32>();
        }
    }
    scroll.join().unwrap();
    assert!(exact > 320 * 240 / 4, "{exact}");
}

/// How long each step takes for a dragged window. Needs pictures: SLIP_BENCH is a folder with wall.bgra, 1920x1080, and
/// win.bgra, 988x634.
#[test]
#[ignore]
fn speed_of_a_dragged_window() {
    let (w, h, ww, wh) = (1920usize, 1080usize, 988usize, 634usize);
    let dir = std::path::PathBuf::from(std::env::var("SLIP_BENCH").unwrap());
    let (wall, win) = (std::fs::read(dir.join("wall.bgra")).unwrap(), std::fs::read(dir.join("win.bgra")).unwrap());
    let threads = std::env::var("THREADS").map_or(3, |t| t.parse().unwrap());
    let place = |i: usize| {
        let t = i as f32 / 60.0;
        ((460.0 + 440.0 * t.sin()) as usize, (220.0 + 200.0 * (t * 1.7).sin()) as usize)
    };
    let draw = |to: &mut [u8], i: usize| {
        to.copy_from_slice(&wall);
        let (x, y) = place(i);
        // A soft shadow, as most desktops draw it
        for (r, c) in (0..wh + 80).flat_map(|r| (0..ww + 80).map(move |c| (r, c))) {
            let (py, px) = (y + r, x + c);
            if (40..ww + 40).contains(&c) && (40..wh + 40).contains(&r) || py < 40 || px < 40 || py - 40 >= h || px - 40 >= w {
                continue;
            }
            let out = |v: usize, len: usize| 40usize.saturating_sub(v).max((v + 1).saturating_sub(len + 40));
            let far = (out(c, ww).pow(2) + out(r, wh).pow(2)) as f32;
            let keep = 1.0 - 0.4 * (1.0 - far.sqrt() / 40.0).max(0.0).powi(2);
            to[((py - 40) * w + px - 40) * 4..][..3].iter_mut().for_each(|v| *v = (f32::from(*v) * keep) as u8);
        }
        for r in 0..wh {
            to[((y + r) * w + x) * 4..][..ww * 4].copy_from_slice(&win[r * ww * 4..][..ww * 4]);
        }
    };
    let s = Screen::new(1000, 240);
    let mut e = Encoding::new();
    s.attach(1, settings(0, false));
    let mut x = Encoder::new(w, h, &EncoderSettings { fps: 240, threads, quality: 17.5, thorough: false }, Limit { kbps: 400_000, burst: 4.0 }).unwrap();
    let mut px = vec![0u8; w * h * 4];
    let mut t = [0f32; 4];
    let mut images = 0;
    let (mut bytes, mut moved, mut coded) = (0, 0, 0);
    let frames = 400;
    for i in 0..frames {
        draw(&mut px, i);
        let ((x0, y0), (x1, y1)) = (place(i.max(1) - 1), place(i));
        let r = |x: usize, y: usize| Rect { x: x as i32 - 40, y: y as i32 - 40, w: ww as i32 + 80, h: wh as i32 + 80 };
        let rects = if i == 0 { vec![] } else { vec![r(x0, y0), r(x1, y1)] };
        let a = Instant::now();
        s.update(&shot(&px, w, h, &rects));
        let b = Instant::now();
        s.lock().viewer.as_mut().unwrap().next_video = b;
        if !s.lock().any_changed {
            continue;
        }
        let Work::Video { keyframe, moves, stills, .. } = s.next(&mut e) else { panic!() };
        let c = Instant::now();
        let (mut data, _) = if keyframe || e.unchanged.contains(&0) { x.encode(&mut e.picture, &mut e.unchanged, keyframe).unwrap() } else { (vec![], false) };
        if !stills.is_empty() {
            data.extend(crate::still::Still::new(e.bgra(), (w, h), &stills).unwrap().encode(90).unwrap());
            images += 1;
        }
        let d = Instant::now();
        if i > 5 {
            for (t, v) in t.iter_mut().zip([b - a, e.prepared, d - c]) {
                *t += v.as_secs_f32() * 1e3;
            }
            bytes += data.len();
            moved += usize::from(!moves.is_empty());
            coded += e.unchanged.iter().filter(|u| **u == 0).count();
        }
    }
    let n = (frames - 6) as f32;
    println!("update {:.2} prepare {:.2} encode {:.2} ms | {:.1} kB, {:.0} blocks a frame, {moved} moved, {images} images", t[0] / n, t[1] / n, t[2] / n, bytes as f32 / n / 1e3, coded as f32 / n);
}

#[test]
fn an_old_picture_does_not_greet_the_next_viewer() {
    let s = Screen::new(8, 60);
    s.update(&shot(&vec![9; W * H * 4], W, H, &[]));
    s.forget();
    s.attach(1, settings(0, false));
    std::thread::scope(|scope| {
        let next = scope.spawn(|| {
            let mut e = Encoding::new();
            let w = s.next(&mut e);
            (seq_of(&w), e.bgra()[0])
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!next.is_finished());
        s.update(&shot(&vec![5; W * H * 4], W, H, &[]));
        assert_eq!(next.join().unwrap(), (0, 5));
    });
}
