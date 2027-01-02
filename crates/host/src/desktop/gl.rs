//! Pictures that QEMU draws with OpenGL, for machines with a VirGL graphics card. QEMU shares them as memory of the real
//! card, and they are copied from there.

use super::qemu::{Canvas, Picture};
use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_char, c_int, CStr, CString},
    os::fd::{AsRawFd, OwnedFd},
    ptr::NonNull,
    sync::{mpsc, Arc},
    time::Duration,
};

#[repr(C)]
struct RawGl {
    _private: [u8; 0],
}

extern "C" {
    fn slip_gl_new(path: *const c_char, why: *mut c_char) -> *mut RawGl;
    #[allow(clippy::too_many_arguments)]
    fn slip_gl_import(
        g: *mut RawGl, width: c_int, height: c_int, fourcc: u32, modifier: u64, planes: c_int, fds: *const c_int, offsets: *const u32,
        strides: *const u32, why: *mut c_char,
    ) -> c_int;
    fn slip_gl_read(g: *mut RawGl, x: c_int, y: c_int, w: c_int, h: c_int, bgra: *mut u8, stride: c_int) -> c_int;
    fn slip_gl_free(g: *mut RawGl);
}

type Why = [c_char; 200];

fn text(why: &Why) -> String {
    // SAFETY: the callee ends its text, and without one, this is empty.
    unsafe { CStr::from_ptr(why.as_ptr()) }.to_string_lossy().into_owned()
}

/// A picture on the graphics card.
pub struct Scanout {
    pub planes: Vec<(OwnedFd, u32, u32)>,
    pub fourcc: u32,
    pub modifier: u64,
    /// Of the whole memory, of which the screen shows a part.
    pub backing: (u32, u32),
    pub at: (u32, u32),
    pub size: (u32, u32),
    /// Despite its name in QEMU, this says that the lowest row comes first.
    pub y0_top: bool,
}

/// OpenGL on one graphics card. It belongs to the thread that made it.
struct Card(NonNull<RawGl>);

impl Card {
    fn open(path: &str) -> Result<Self> {
        let (path, mut why) = (CString::new(path)?, [0; 200]);
        // SAFETY: a valid name, and room for the reason.
        let raw = unsafe { slip_gl_new(path.as_ptr(), why.as_mut_ptr()) };
        Ok(Self(NonNull::new(raw).with_context(|| text(&why))?))
    }

    fn import(&mut self, s: &Scanout) -> Result<()> {
        let fds: Vec<_> = s.planes.iter().map(|p| p.0.as_raw_fd()).collect();
        let (offsets, strides): (Vec<_>, Vec<_>) = s.planes.iter().map(|p| (p.1, p.2)).unzip();
        let (w, h, mut why) = (s.backing.0 as c_int, s.backing.1 as c_int, [0; 200]);
        // SAFETY: each list has as many entries as there are planes.
        let r = unsafe {
            slip_gl_import(
                self.0.as_ptr(), w, h, s.fourcc, s.modifier, fds.len() as c_int, fds.as_ptr(), offsets.as_ptr(), strides.as_ptr(),
                why.as_mut_ptr(),
            )
        };
        ensure!(r == 0, "{}", text(&why));
        Ok(())
    }

    /// Copies an area of the screen. `to` begins at its first pixel.
    fn read(&mut self, s: &Scanout, (x, y, w, h): (usize, usize, usize, usize), to: &mut [u8], stride: usize) -> Result<()> {
        ensure!(w > 0 && h > 0 && to.len() >= stride * (h - 1) + w * 4, "bad size");
        let (x, top) = (s.at.0 as usize + x, s.at.1 as usize + y);
        let (bw, bh) = (s.backing.0 as usize, s.backing.1 as usize);
        ensure!(x + w <= bw && top + h <= bh, "outside the picture");
        let row = if s.y0_top { bh - top - h } else { top };
        // SAFETY: `to` has room for that many rows, as checked above.
        let r = unsafe { slip_gl_read(self.0.as_ptr(), x as c_int, row as c_int, w as c_int, h as c_int, to.as_mut_ptr(), stride as c_int) };
        ensure!(r == 0, "the graphics card did not copy its picture");
        if s.y0_top {
            let (mut first, mut last) = (0, h - 1);
            while first < last {
                let (a, b) = to.split_at_mut(last * stride);
                a[first * stride..][..w * 4].swap_with_slice(&mut b[..w * 4]);
                (first, last) = (first + 1, last - 1);
            }
        }
        Ok(())
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: made by the matching function and freed once, on the same thread.
        unsafe { slip_gl_free(self.0.as_ptr()) }
    }
}

pub enum Job {
    Show(Scanout),
    /// An area was drawn anew.
    Update(i32, i32, i32, i32),
    /// The screen is off, or shows pictures from ordinary memory.
    Forget,
}

/// The thread that has the graphics card.
pub struct Reader(mpsc::Sender<(Job, mpsc::SyncSender<()>)>);

/// How long a picture may stay as it is before it is copied once more as a whole.
const QUIET: Duration = Duration::from_millis(50);

impl Reader {
    pub fn start(canvas: Arc<Canvas>) -> Result<Self> {
        let (jobs, todo) = mpsc::channel::<(Job, mpsc::SyncSender<()>)>();
        std::thread::Builder::new().name("gl".into()).spawn(move || {
            let mut r = Reading { canvas, card: None, shown: None, whole: false, told: false };
            loop {
                let next = if r.whole { todo.recv_timeout(QUIET) } else { todo.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected) };
                let (job, done) = match next {
                    Ok((job, done)) => (Some(job), Some(done)),
                    Err(mpsc::RecvTimeoutError::Timeout) => (None, None),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                };
                if let Err(e) = r.work(job) {
                    if !std::mem::replace(&mut r.told, true) {
                        eprintln!("no pictures from the virtual machine's VirGL graphics card: {e:#}");
                    }
                }
                if let Some(d) = done {
                    let _ = d.send(());
                }
            }
        })?;
        Ok(Self(jobs))
    }

    /// Returns once that is done. QEMU lets the machine draw on as soon as it has the answer.
    pub fn run(&self, job: Job) {
        let (done, wait) = mpsc::sync_channel(1);
        if self.0.send((job, done)).is_ok() {
            let _ = wait.recv();
        }
    }
}

struct Reading {
    canvas: Arc<Canvas>,
    card: Option<Card>,
    shown: Option<Scanout>,
    /// The picture is another one since it was last copied as a whole. What is drawn meanwhile says which parts of it differ,
    /// but nobody says so if it is all that comes.
    whole: bool,
    told: bool,
}

impl Reading {
    fn work(&mut self, job: Option<Job>) -> Result<()> {
        match job {
            Some(Job::Show(s)) => {
                (self.shown, self.whole) = (None, false);
                self.import(&s)?;
                (self.shown, self.whole) = (Some(s), true);
            }
            Some(Job::Forget) => (self.shown, self.whole) = (None, false),
            Some(Job::Update(x, y, w, h)) => self.copy(Some((x, y, w, h)))?,
            None => {
                self.whole = false;
                self.copy(None)?;
            }
        }
        Ok(())
    }

    /// QEMU does not say which graphics card it uses, but others do not take its pictures.
    fn import(&mut self, s: &Scanout) -> Result<()> {
        ensure!((1..=4).contains(&s.planes.len()), "bad number of planes");
        ensure!([s.backing.0, s.backing.1, s.size.0, s.size.1].iter().all(|n| (1..=16384).contains(n)), "bad size");
        let mut r = self.card.as_mut().map(|c| c.import(s));
        if !matches!(r, Some(Ok(()))) {
            self.card = None;
            for path in (128..136).map(|n| format!("/dev/dri/renderD{n}")).filter(|p| std::path::Path::new(p).exists()) {
                match Card::open(&path).and_then(|mut c| c.import(s).map(|()| c)) {
                    Ok(c) => {
                        self.card = Some(c);
                        return Ok(());
                    }
                    Err(e) => r = Some(Err(e)),
                }
            }
        }
        r.context("there is no graphics card")?
    }

    fn copy(&mut self, area: Option<(i32, i32, i32, i32)>) -> Result<()> {
        let (Some(s), Some(card)) = (&self.shown, &mut self.card) else { return Ok(()) };
        let mut guard = self.canvas.lock();
        let p: &mut Picture = &mut guard;
        let (width, height) = s.size;
        let new = (p.width, p.height) != (width as usize, height as usize);
        if new {
            p.resize(width, height)?;
        }
        let all = (0, 0, width as i32, height as i32);
        let (x, y, w, h) = area.filter(|_| !new).unwrap_or(all);
        if let Some(r) = p.clip(x, y, w, h) {
            let stride = p.width * 4;
            let to = &mut p.bgra[r.y as usize * stride + r.x as usize * 4..];
            card.read(s, (r.x as usize, r.y as usize, r.w as usize, r.h as usize), to, stride)?;
            p.changed(r);
            if (x, y, w, h) == all {
                self.whole = false;
            }
        }
        drop(guard);
        self.canvas.wake.notify_all();
        Ok(())
    }
}
