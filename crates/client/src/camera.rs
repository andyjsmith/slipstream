//! Sends the pictures of this computer's camera to the host, while a program there films with it. Cameras that make JPEG
//! files themselves have theirs passed on as they are.

use anyhow::{ensure, Context, Result};
use slip_net::quinn::Connection;
use slip_proto::{CameraMode, Opening, MAX_CAMERA_PICTURE};
use std::{
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;

#[cfg_attr(target_os = "linux", path = "camera_linux.rs")]
#[cfg_attr(windows, path = "camera_windows.rs")]
#[cfg_attr(not(any(windows, target_os = "linux")), path = "camera_none.rs")]
mod system;

/// Whether this program can use cameras on this system.
pub const POSSIBLE: bool = cfg!(any(windows, target_os = "linux"));
/// Stands for whichever camera comes first.
pub const ANY: &str = "any";

/// What a camera makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum Kind {
    Jpeg,
    /// Brightness for every pixel, then pairs of colors for each two by two.
    Nv12,
    /// Two pixels in four bytes: brightness, blue, brightness, and red.
    Yuyv,
}

/// One of the ways in which a camera can film.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Native {
    mode: CameraMode,
    kind: Kind,
}

/// The names of all cameras.
pub fn list() -> Vec<String> {
    let mut all = system::list();
    let mut seen = std::collections::HashSet::new();
    all.retain(|n| seen.insert(n.clone()));
    all
}

/// The camera to use, with the ways it can film. The usual one comes first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    name: String,
    natives: Vec<Native>,
}

impl Camera {
    pub fn find(name: &str) -> Result<Self> {
        let name = if name == ANY { list().into_iter().next().context("there is none")? } else { name.to_string() };
        let natives = useful(system::look(&name)?);
        ensure!(!natives.is_empty(), "it films in no way that can be passed on");
        Ok(Self { name, natives })
    }

    pub fn modes(&self) -> Vec<CameraMode> {
        self.natives.iter().map(|n| n.mode).collect()
    }
}

/// Sizes that programs know, each in the best way that the camera has for it.
fn useful(all: Vec<Native>) -> Vec<Native> {
    let good = |n: &&Native| {
        let m = n.mode;
        // Turning pictures into JPEG files takes time.
        m.is_sane() && (5..=30).contains(&m.fps) && m.width % 2 == 0 && m.height % 2 == 0 && (n.kind == Kind::Jpeg || m.width * m.height <= 1280 * 720)
    };
    let best = |w, h| all.iter().filter(good).filter(|n| (n.mode.width, n.mode.height) == (w, h)).max_by_key(|n| (n.mode.fps, n.kind == Kind::Jpeg)).copied();
    let usual = [(1280, 720), (1920, 1080), (960, 540), (640, 480), (640, 360), (320, 240)];
    let found: Vec<_> = usual.into_iter().filter_map(|(w, h)| best(w, h)).collect();
    if !found.is_empty() {
        return found;
    }
    // A strange camera: its largest size.
    let largest = all.iter().filter(good).max_by_key(|n| n.mode.width * n.mode.height);
    largest.and_then(|n| best(n.mode.width, n.mode.height)).into_iter().collect()
}

/// Films until dropped, or until `allowed` no longer has this camera.
pub struct Filmer(Arc<AtomicBool>);

impl Drop for Filmer {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// Pictures on the way at any time. More would only arrive late.
const MOST: usize = 4;

pub fn start(conn: Connection, camera: Camera, mode: CameraMode, allowed: Arc<Mutex<Option<Camera>>>, failed: impl Fn(String) + Send + 'static) -> Filmer {
    let over = Arc::new(AtomicBool::new(false));
    let (stop, closed) = (over.clone(), conn.clone());
    let native = camera.natives.iter().find(|n| n.mode == mode).copied();
    let done = {
        let camera = camera.clone();
        move || stop.load(Relaxed) || closed.close_reason().is_some() || allowed.lock().unwrap_or_else(|e| e.into_inner()).as_ref() != Some(&camera)
    };
    let (pictures, newest) = watch::channel(None::<Arc<Vec<u8>>>);
    tokio::spawn(async move { drop(send(conn, mode, newest).await) });
    let run = move || {
        let Some(native) = native else { return };
        let mut failures = 0;
        let mut jpeg = Jpeg::default();
        while !done() {
            let mut send = |raw: &[u8]| {
                let picture = match native.kind {
                    Kind::Jpeg => raw.to_vec(),
                    kind => jpeg.encode(raw, kind, mode).unwrap_or_default(),
                };
                if picture.starts_with(&[0xff, 0xd8]) && picture.len() <= MAX_CAMERA_PICTURE {
                    pictures.send_replace(Some(Arc::new(picture)));
                }
            };
            if let Err(e) = system::film(&camera.name, &native, &mut send, &|| done() || pictures.is_closed()) {
                failures += 1;
                // It may just be closing, when a program stopped and started again.
                if failures == 3 {
                    failed(format!("Cannot use the camera {}: {e:#}", camera.name));
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            if pictures.is_closed() {
                // The host wants no more of these.
                return;
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("camera".into()).spawn(run) {
        eprintln!("no camera: {e}");
    }
    Filmer(over)
}

/// Sends the newest picture whenever the network has room for one.
async fn send(conn: Connection, mode: CameraMode, mut newest: watch::Receiver<Option<Arc<Vec<u8>>>>) -> Result<()> {
    let (mut tx, mut rx) = conn.open_bi().await?;
    tx.set_priority(-1)?;
    slip_net::write_msg(&mut tx, &Opening::Camera(mode)).await?;
    let mut on_the_way = 0;
    let mut arrived = [0u8; MOST];
    loop {
        tokio::select! {
            n = rx.read(&mut arrived) => on_the_way -= n?.context("the host wants no more")?.min(on_the_way),
            r = newest.changed(), if on_the_way < MOST => {
                r?;
                let Some(p) = newest.borrow_and_update().clone() else { continue };
                tx.write_all(&(p.len() as u32).to_le_bytes()).await?;
                tx.write_all(&p).await?;
                on_the_way += 1;
            }
        }
    }
}

/// Makes JPEG files of raw pictures.
#[derive(Default)]
struct Jpeg {
    pixels: Vec<u8>,
}

impl Jpeg {
    fn encode(&mut self, raw: &[u8], kind: Kind, m: CameraMode) -> Result<Vec<u8>> {
        let (w, h) = (m.width as usize, m.height as usize);
        ensure!(raw.len() >= w * h * if kind == Kind::Nv12 { 3 } else { 4 } / 2, "the picture is cut short");
        // Cameras use a smaller range of values than JPEG files.
        let bright = |v: u8| ((i32::from(v) - 16) * 298 / 256).clamp(0, 255) as u8;
        let color = |v: u8| ((i32::from(v) - 128) * 291 / 256 + 128).clamp(0, 255) as u8;
        self.pixels.clear();
        self.pixels.reserve(w * h * 3);
        for y in 0..h {
            match kind {
                Kind::Nv12 => {
                    let (row, colors) = (&raw[y * w..][..w], &raw[(h + y / 2) * w..][..w]);
                    for (l, c) in row.chunks_exact(2).zip(colors.chunks_exact(2)) {
                        let (cb, cr) = (color(c[0]), color(c[1]));
                        self.pixels.extend([bright(l[0]), cb, cr, bright(l[1]), cb, cr]);
                    }
                }
                _ => {
                    for p in raw[y * w * 2..][..w * 2].chunks_exact(4) {
                        let (cb, cr) = (color(p[1]), color(p[3]));
                        self.pixels.extend([bright(p[0]), cb, cr, bright(p[2]), cb, cr]);
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(w * h / 4);
        let mut e = jpeg_encoder::Encoder::new(&mut out, 80);
        e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
        e.encode(&self.pixels, w as u16, h as u16, jpeg_encoder::ColorType::Ycbcr)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(width: u32, height: u32, fps: u32, kind: Kind) -> Native {
        Native { mode: CameraMode { width, height, fps }, kind }
    }

    #[test]
    fn picks_useful_sizes() {
        let all = vec![
            native(640, 480, 30, Kind::Yuyv), native(640, 480, 30, Kind::Jpeg), native(1920, 1080, 5, Kind::Yuyv), native(1920, 1080, 30, Kind::Jpeg),
            native(1280, 720, 10, Kind::Yuyv), native(1280, 720, 30, Kind::Jpeg), native(1280, 720, 60, Kind::Jpeg), native(4096, 2160, 30, Kind::Jpeg),
        ];
        assert_eq!(useful(all), [native(1280, 720, 30, Kind::Jpeg), native(1920, 1080, 30, Kind::Jpeg), native(640, 480, 30, Kind::Jpeg)]);
        assert_eq!(useful(vec![native(400, 300, 15, Kind::Nv12), native(800, 600, 15, Kind::Nv12)]), [native(800, 600, 15, Kind::Nv12)]);
        assert_eq!(useful(vec![native(1920, 1080, 30, Kind::Nv12)]), []);
    }

    #[test]
    fn raw_pictures_keep_their_colors() {
        let m = CameraMode { width: 32, height: 16, fps: 30 };
        // A strong red, in both ways that cameras have for it
        let nv12 = [vec![81; 32 * 16], [90, 240].repeat(16 * 8)].concat();
        let yuyv = [81, 90, 81, 240].repeat(16 * 16);
        for (raw, kind) in [(nv12, Kind::Nv12), (yuyv, Kind::Yuyv)] {
            let file = Jpeg::default().encode(&raw, kind, m).unwrap();
            let rgb = zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(&file)).decode().unwrap();
            assert_eq!(rgb.len(), 32 * 16 * 3);
            assert!(rgb.chunks(3).all(|p| p[0] > 240 && p[1] < 14 && p[2] < 14), "{:?}", &rgb[..3]);
            assert!(Jpeg::default().encode(&raw[..100], kind, m).is_err());
        }
    }
}
