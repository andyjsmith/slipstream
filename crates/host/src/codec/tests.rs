use super::*;
use std::{io::Write, path::PathBuf, time::Instant};

/// Compares an encoder with x264. Needs a graphics card, and pictures: SLIP_BENCH is a file with BGRA pictures one after
/// another, SLIP_SIZE is their size, such as 1920x1080. Writes the videos next to it.
#[test]
#[ignore]
fn compare_with_x264() {
    let file = PathBuf::from(std::env::var("SLIP_BENCH").unwrap());
    let size = std::env::var("SLIP_SIZE").unwrap_or("1920x1080".into());
    let (w, h) = size.split_once('x').map(|(w, h)| (w.parse().unwrap(), h.parse().unwrap())).unwrap();
    let kbps = std::env::var("KBPS").map_or(400_000, |k| k.parse().unwrap());
    let quality = std::env::var("QUALITY").map_or(17.5, |q| q.parse().unwrap());
    let all = std::fs::read(&file).unwrap();
    let s = EncoderSettings { fps: 60, threads: 4, quality, thorough: std::env::var("THOROUGH").is_ok() };
    let limit = Limit { kbps, burst: 4.0 };
    type Encode = Box<dyn FnMut(&mut Picture, &mut [u8]) -> Result<(Vec<u8>, bool)>>;
    let on_gpu = |gpu| -> Result<(String, Encode)> {
        let (e, mut n) = (GpuEncoder::new(gpu, w, h, &s, limit)?, 0);
        Ok((e.name(), Box::new(move |p, unchanged| {
            n += 1;
            e.upload(n % 2, p, unchanged)?;
            e.encode(n % 2, false, limit)
        })))
    };
    let mut x = Encoder::new(w, h, &s, limit).unwrap();
    let on_processor: Result<(String, Encode)> = Ok(("on the processor".into(), Box::new(move |p, unchanged| x.encode(p, unchanged, false))));
    for (name, e) in [("x264", on_processor), ("nvenc", on_gpu(Gpu::Nvenc)), ("vaapi", on_gpu(Gpu::VaApi))] {
        let (what, mut encode) = match e {
            Ok(e) => e,
            Err(e) => {
                println!("{name}: {e:#}");
                continue;
            }
        };
        let mut p = Picture::black(w, h);
        let (bw, bh) = p.blocks();
        let mut out = std::fs::File::create(file.with_extension(format!("{name}.h264"))).unwrap();
        let (mut ms, mut sizes) = (vec![], vec![]);
        for bgra in all.chunks_exact(w * h * 4) {
            p.convert(bgra, &vec![true; bw * bh]);
            let t = Instant::now();
            let (data, key) = encode(&mut p, &mut vec![0; bw * bh]).unwrap();
            ms.push(t.elapsed().as_secs_f32() * 1e3);
            assert_eq!(key, sizes.is_empty());
            sizes.push(data.len());
            out.write_all(&data).unwrap();
        }
        let first = ms.remove(0);
        ms.sort_by(f32::total_cmp);
        let mean = ms.iter().sum::<f32>() / ms.len() as f32;
        println!(
            "{name} ({}): first {first:.1} ms, then {mean:.2}, p95 {:.2} ms | {:.1} Mbps, largest {} kB, first {} kB",
            what, ms[ms.len() * 95 / 100], sizes[1..].iter().sum::<usize>() as f32 * 8.0 * 60.0 / (sizes.len() - 1) as f32 / 1e6,
            sizes[1..].iter().max().unwrap() / 1000, sizes[0] / 1000
        );
    }
}

#[test]
fn many_blocks_are_converted_like_few() {
    // Enough for several cores, with a size that is not a multiple of a block.
    let (w, h) = (3838, 2150);
    let bgra: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 + i / 977) as u8).collect();
    let (mut whole, mut parts) = (Picture::black(w, h), Picture::black(w, h));
    let (bw, bh) = whole.blocks();
    whole.convert(&bgra, &vec![true; bw * bh]);
    for some in 0..20 {
        parts.convert(&bgra, &(0..bw * bh).map(|i| i % 20 == some).collect::<Vec<_>>());
    }
    assert!(whole.y == parts.y && whole.uv == parts.uv);
}
