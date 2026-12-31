//! Any X11 desktop, such as XFCE and MATE: shared memory capture, XTest input, RandR sizes. Also Wayland desktops that
//! run as the only window of an X11 screen, such as COSMIC and Sway.

use super::{one_screen, Arrangement, Desktop, ScreenMode};
use crate::{
    codec::{CaptureSink, Captured, Rect},
    native::monotonic_us,
    Sink, Sinks,
};
use anyhow::{ensure, Context, Result};
use slip_proto::{ClientMsg, CursorImage, MouseButton};
use std::{
    collections::BTreeSet,
    os::fd::AsFd,
    sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedReceiver;
use x11rb::{
    connection::Connection,
    protocol::{
        damage::{ConnectionExt as _, ReportLevel},
        randr::{self, ConnectionExt as _},
        shm::ConnectionExt as _,
        xfixes::{ConnectionExt as _, CursorNotifyMask},
        xproto::{self, ConnectionExt as _, ImageFormat},
        xtest::ConnectionExt as _,
        Event,
    },
    rust_connection::RustConnection,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// On a virtual screen that takes any size.
    Own,
    /// The same, but the desktop is a Wayland one inside a window, which is kept as large as the screen.
    Nested,
    /// At the computer's real screen, which was there before.
    Borrowed,
}

pub fn open(kind: Kind) -> Result<Desktop> {
    if kind == Kind::Borrowed {
        return borrow();
    }
    let nested = kind == Kind::Nested;
    let (conn, screen) = x11rb::connect(None).context("cannot reach the X server")?;
    let root = &conn.setup().roots[screen];
    ensure!(root.root_depth == 24 || root.root_depth == 32, "the X screen needs 24-bit color");
    // The server starts at the largest size it can ever have. SLIP_SIZE says what to begin with.
    if let Some((w, h)) = std::env::var("SLIP_SIZE").ok().as_deref().and_then(|s| s.split_once('x')) {
        set_screens(&one_screen(w.parse()?, h.parse()?), 60)?;
    }
    let g = conn.get_geometry(root.root)?.reply()?;
    let fps = Arc::new(AtomicU32::new(60));
    let rate = fps.clone();
    let screens = one_screen(g.width.into(), g.height.into());
    let arranged = Arrangement::new(screens.clone());
    // Our own sessions have no monitor, whatever the computer has.
    let own = if nested || std::env::var_os("SLIP_DIR").is_some() || is_virtual_card() { vec![] } else { screens.clone() };
    let (for_capture, for_input) = (arranged.clone(), arranged.clone());
    // What the viewer asked for last, and how often it was put back since.
    let asked = Arc::new(Mutex::new((Vec::<ScreenMode>::new(), 60, 0)));
    let guarded = Arc::downgrade(&asked);
    std::thread::spawn(move || guard(&guarded, nested));
    let scale = Arc::new(Mutex::new(super::x11_scale::Scale::new(nested)));
    let kept = scale.clone();
    Ok(Desktop {
        name: if nested { "Wayland desktop in X11" } else { "X11" }.into(),
        screens,
        max_screens: if nested { 1 } else { slip_proto::MAX_SCREENS },
        capture: Box::new(move |sinks| capture(&sinks, &rate, &for_capture)),
        input: Box::new(move |rx| input(rx, &for_input)),
        clipboard: if nested { Box::new(|rx, changed| slip_clipboard::wayland::run(rx, changed, slip_clipboard::Look::always())) } else { Box::new(|rx, changed| slip_clipboard::x11::run(rx, changed, slip_clipboard::Look::always())) },
        own: Box::new(move || own.clone()),
        set_mode: Box::new(move |screens, r| {
            let hz = r.fps;
            fps.store(r.turns(), Relaxed);
            let mut asked = asked.lock().unwrap_or_else(|e| e.into_inner());
            *asked = (screens.to_vec(), hz, 0);
            arranged.set(set_screens(screens, hz)?);
            if nested {
                fill_screen()?;
            }
            // There is one scale for all screens, and the main one decides.
            if let Some(s) = screens.first() {
                scale.lock().unwrap_or_else(|e| e.into_inner()).set(s.scale);
            }
            Ok(())
        }),
        alone: false,
        keep: Box::new(PutBack(kept)),
    })
}

/// Undoes the scaling at the end, although other threads may still hold it then.
struct PutBack(Arc<Mutex<super::x11_scale::Scale>>);

impl Drop for PutBack {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).set(100);
    }
}

/// The desktop on the real screen, whole. The screen stays black meanwhile and takes only the sizes it has by itself.
fn borrow() -> Result<Desktop> {
    let (conn, screen) = x11rb::connect(None).context("cannot reach the X server")?;
    let root = &conn.setup().roots[screen];
    ensure!(root.root_depth == 24 || root.root_depth == 32, "the X screen needs 24-bit color");
    let g = conn.get_geometry(root.root)?.reply()?;
    if !set_light(false)? || is_virtual_card() {
        eprintln!("the computer's screen cannot be turned black, so the desktop can be seen there");
    }
    let screens = one_screen(g.width.into(), g.height.into());
    let own = if is_virtual_card() { vec![] } else { screens.clone() };
    let (fps, arranged) = (Arc::new(AtomicU32::new(60)), Arrangement::new(screens.clone()));
    let (rate, for_capture, for_input) = (fps.clone(), arranged.clone(), arranged.clone());
    let real = Real { before: only_output()? };
    let on = Arc::new(());
    let still = Arc::downgrade(&on);
    // Programs that make the evening's colors warmer would make it visible again.
    std::thread::spawn(move || {
        while still.upgrade().is_some() {
            std::thread::sleep(Duration::from_secs(1));
            if still.upgrade().is_some() {
                let _ = set_light(false);
            }
        }
    });
    Ok(Desktop {
        name: "X11".into(),
        screens,
        max_screens: 1,
        capture: Box::new(move |sinks| capture(&sinks, &rate, &for_capture)),
        input: Box::new(move |rx| input(rx, &for_input)),
        clipboard: Box::new(|rx, changed| slip_clipboard::x11::run(rx, changed, slip_clipboard::Look::always())),
        own: Box::new(move || own.clone()),
        set_mode: Box::new(move |want, r| {
            fps.store(r.turns(), Relaxed);
            if let Some(m) = want.first() {
                arranged.set(one_of_its_sizes(m)?);
            }
            Ok(())
        }),
        alone: false,
        keep: Box::new((on, real)),
    })
}

/// Whether the graphics card is a virtual machine's. Those take color tables and do nothing with them.
pub fn is_virtual_card() -> bool {
    let cards = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
    let drivers = cards.filter_map(|c| std::fs::read_link(c.path().join("device/driver")).ok());
    let names = drivers.filter_map(|d| Some(d.file_name()?.to_string_lossy().into_owned()));
    names.into_iter().any(|n| ["virtio", "bochs", "qxl", "vmwgfx", "vboxvideo", "simple", "cirrus", "hyperv"].iter().any(|v| n.starts_with(v)))
}

/// The real screen as it was. Dropping this brings it back.
struct Real {
    before: Option<Output>,
}

impl Drop for Real {
    fn drop(&mut self) {
        let back = || -> Result<()> {
            if let (Some(b), Some(now)) = (&self.before, only_output()?) {
                if now.mode != b.mode {
                    use_mode(b, b.mode, b.size)?;
                }
            }
            show_screen()
        };
        if let Err(e) = back() {
            eprintln!("the screen is not as it was: {e:#}");
        }
    }
}

/// Whether a program keeps the keyboard to itself, as screen locks do. False on Wayland, where the desktop says it better.
pub fn seems_locked() -> bool {
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t != "x11") {
        return false;
    }
    let taken = || -> Result<bool> {
        let (conn, screen) = x11rb::connect(None)?;
        let (root, mode) = (conn.setup().roots[screen].root, xproto::GrabMode::ASYNC);
        let got = conn.grab_keyboard(false, root, x11rb::CURRENT_TIME, mode, mode)?.reply()?.status;
        // Closing the connection lets go of it again.
        Ok(got == xproto::GrabStatus::ALREADY_GRABBED)
    };
    taken().unwrap_or(false)
}

/// Turns the computer's screen black.
pub fn hide_screen() -> Result<()> {
    set_light(false).map(drop)
}

/// Undoes [`set_light`], also after a host that could not do it itself.
pub fn show_screen() -> Result<()> {
    set_light(true).map(drop)
}

/// Makes the real screen show everything as black, or as it is. What programs draw stays the same. Returns whether
/// all screens can do it.
fn set_light(on: bool) -> Result<bool> {
    let (conn, screen) = x11rb::connect(None)?;
    let all = conn.randr_get_screen_resources_current(conn.setup().roots[screen].root)?.reply()?.crtcs;
    let mut able = true;
    for crtc in all {
        if conn.randr_get_crtc_info(crtc, 0)?.reply()?.mode == x11rb::NONE {
            continue;
        }
        let now = conn.randr_get_crtc_gamma(crtc)?.reply()?;
        let size = now.red.len();
        let ramp: Vec<u16> = (0..size).map(|i| if on { (i * 65535 / (size - 1).max(1)) as u16 } else { 0 }).collect();
        // Someone's own colors are left alone when there is nothing to undo.
        let dark = [&now.red, &now.green, &now.blue].iter().all(|c| c.iter().all(|v| *v == 0));
        if size > 0 && dark == on {
            conn.randr_set_crtc_gamma(crtc, &ramp, &ramp, &ramp)?.check()?;
        }
        able &= size > 0;
    }
    Ok(able)
}

/// The output of a computer with a single screen.
struct Output {
    crtc: u32,
    id: u32,
    mode: u32,
    size: (u16, u16),
    rotation: randr::Rotation,
}

fn only_output() -> Result<Option<Output>> {
    let (conn, screen) = x11rb::connect(None)?;
    let res = conn.randr_get_screen_resources_current(conn.setup().roots[screen].root)?.reply()?;
    let mut found = vec![];
    for crtc in res.crtcs {
        let c = conn.randr_get_crtc_info(crtc, 0)?.reply()?;
        found.extend(c.outputs.iter().map(|id| Output { crtc, id: *id, mode: c.mode, size: (c.width, c.height), rotation: c.rotation }));
    }
    Ok(if found.len() == 1 { found.pop() } else { None })
}

/// The best of these sizes for a viewer: its own, or else the largest that fits into it.
fn best_size(have: &[(u16, u16)], want: (u32, u32)) -> Option<(u16, u16)> {
    let fits = have.iter().filter(|s| u32::from(s.0) <= want.0 && u32::from(s.1) <= want.1);
    fits.max_by_key(|s| u32::from(s.0) * u32::from(s.1)).copied()
}

fn one_of_its_sizes(want: &ScreenMode) -> Result<Vec<ScreenMode>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    if let Some(o) = only_output()?.filter(|o| o.rotation == randr::Rotation::ROTATE0) {
        let mine = conn.randr_get_output_info(o.id, 0)?.reply()?.modes;
        let all = conn.randr_get_screen_resources_current(root)?.reply()?.modes;
        let mut modes: Vec<_> = all.iter().filter(|m| mine.contains(&m.id)).collect();
        // Fastest first.
        modes.sort_by_key(|m| std::cmp::Reverse(u64::from(m.dot_clock) * 1000 / (u64::from(m.htotal) * u64::from(m.vtotal)).max(1)));
        let sizes: Vec<_> = modes.iter().map(|m| (m.width, m.height)).collect();
        if let Some(size) = best_size(&sizes, (want.width, want.height)).filter(|s| *s != o.size) {
            let mode = modes.iter().find(|m| (m.width, m.height) == size).context("no such mode")?;
            use_mode(&o, mode.id, size)?;
            set_light(false)?;
        }
    }
    let g = conn.get_geometry(root)?.reply()?;
    Ok(one_screen(g.width.into(), g.height.into()))
}

fn use_mode(o: &Output, mode: u32, size: (u16, u16)) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    change_crtc(&conn, conn.setup().roots[screen].root, o.crtc, o.id, mode, size, false)
}

/// Puts the size back when the desktop changes it. Some do so as they start, to the largest there is.
fn guard(asked: &Weak<Mutex<(Vec<ScreenMode>, u32, u32)>>, nested: bool) {
    let size = || -> Result<(i32, i32)> {
        let (conn, screen) = x11rb::connect(None)?;
        let g = conn.get_geometry(conn.setup().roots[screen].root)?.reply()?;
        Ok((g.width.into(), g.height.into()))
    };
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let Some(asked) = asked.upgrade() else { return };
        if nested {
            // The window may be gone again, or not there yet.
            let _ = fill_screen();
        }
        let mut a = asked.lock().unwrap_or_else(|e| e.into_inner());
        let far = |f: fn(&ScreenMode) -> i32, g: fn(&ScreenMode) -> i32| {
            a.0.iter().map(g).max().unwrap_or(0) - a.0.iter().map(f).min().unwrap_or(0)
        };
        let want = (far(|s| s.x, |s| s.x + s.width as i32), far(|s| s.y, |s| s.y + s.height as i32));
        // A user who really wants another size gets it in the end.
        if a.0.is_empty() || a.2 >= 5 || size().ok().is_none_or(|is| is == want) {
            continue;
        }
        a.2 += 1;
        if let Err(e) = set_screens(&a.0, a.1) {
            eprintln!("could not put the size back: {e:#}");
        }
    }
}

/// Makes the window of a nested desktop as large as the screen, and gives it the keyboard.
fn fill_screen() -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let full = conn.get_geometry(root)?.reply()?;
    for w in conn.query_tree(root)?.reply()?.children {
        let (a, g) = (conn.get_window_attributes(w)?.reply()?, conn.get_geometry(w)?.reply()?);
        if a.map_state != xproto::MapState::VIEWABLE || a.class != xproto::WindowClass::INPUT_OUTPUT || g.width < 100 {
            continue;
        }
        if (g.x, g.y, g.width, g.height) != (0, 0, full.width, full.height) {
            let size = xproto::ConfigureWindowAux::new().x(0).y(0).width(u32::from(full.width)).height(u32::from(full.height));
            conn.configure_window(w, &size)?.check()?;
        }
        if conn.get_input_focus()?.reply()?.focus != w {
            conn.set_input_focus(xproto::InputFocus::PARENT, w, x11rb::CURRENT_TIME)?.check()?;
        }
    }
    Ok(())
}

/// Shared memory the X server draws screenshots into.
struct Shared {
    seg: u32,
    map: *mut u8,
    len: usize,
}

impl Shared {
    fn new(conn: &RustConnection, len: usize) -> Result<Self> {
        // SAFETY: an anonymous file of `len` bytes is created, checked and mapped; Drop unmaps it.
        unsafe {
            use std::os::fd::FromRawFd;
            let fd = libc::memfd_create(c"slip-x11".as_ptr(), libc::MFD_CLOEXEC);
            ensure!(fd >= 0, "cannot create shared memory");
            let file = std::fs::File::from_raw_fd(fd);
            file.set_len(len as u64)?;
            let map = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0);
            ensure!(map != libc::MAP_FAILED, "cannot map shared memory");
            let shared = Self { seg: conn.generate_id()?, map: map.cast(), len };
            conn.shm_attach_fd(shared.seg, file.as_fd().try_clone_to_owned()?, false)?.check()?;
            Ok(shared)
        }
    }
    fn bytes(&self, len: usize) -> &[u8] {
        // SAFETY: inside the mapping. The server writes only while a request is pending, and every
        // request is waited for before this is called.
        unsafe { std::slice::from_raw_parts(self.map, len.min(self.len)) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly what new() mapped.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

fn capture(sinks: &Sinks, fps: &AtomicU32, arranged: &Arrangement) -> Result<()> {
    let mut sink = sinks.on(0);
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    ensure!(conn.shm_query_version()?.reply()?.minor_version >= 2, "the X server cannot share memory");
    conn.xfixes_query_version(5, 0)?.reply()?;
    conn.damage_query_version(1, 1)?.reply()?;
    conn.xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?;
    let damage = conn.generate_id()?;
    conn.damage_create(damage, root, ReportLevel::NON_EMPTY)?;
    let region = conn.generate_id()?;
    conn.xfixes_create_region(region, &[])?;
    conn.xproto_select_root(root)?;
    cursor(&conn, &mut sink)?;

    let g = conn.get_geometry(root)?.reply()?;
    let mut size = (g.width as usize, g.height as usize);
    let mut shm = Shared::new(&conn, size.0 * size.1 * 4)?;
    let (mut dirty, mut whole, mut next) = (true, true, Instant::now());
    let mut shown: Vec<ScreenMode> = vec![];
    let mut odd: Option<Instant> = None;
    loop {
        // Wait for a change, then only as long as the frame rate asks for.
        let mut event = if dirty { conn.poll_for_event()? } else { Some(conn.wait_for_event()?) };
        while let Some(e) = event {
            match e {
                Event::DamageNotify(_) => dirty = true,
                Event::XfixesCursorNotify(_) => cursor(&conn, &mut sink)?,
                Event::ConfigureNotify(c) if c.window == root && (c.width as usize, c.height as usize) != size => {
                    size = (c.width as usize, c.height as usize);
                    conn.shm_detach(shm.seg)?;
                    shm = Shared::new(&conn, size.0 * size.1 * 4)?;
                    (dirty, whole) = (true, true);
                }
                _ => {}
            }
            event = conn.poll_for_event()?;
        }
        if !dirty {
            continue;
        }
        let now = Instant::now();
        if now < next {
            // Short naps keep cursor changes prompt without a second thread.
            std::thread::sleep((next - now).min(Duration::from_millis(4)));
            continue;
        }
        let interval = Duration::from_secs(1) / fps.load(Relaxed).max(1);
        next = if next + interval < now { now } else { next } + interval;

        // Taking the list of changes first means anything drawn during the copy is reported again.
        conn.damage_subtract(damage, x11rb::NONE, region)?;
        let changed = conn.xfixes_fetch_region(region)?.reply()?;
        dirty = false;
        let full = Rect { x: 0, y: 0, w: size.0 as i32, h: size.1 as i32 };
        let rects: Vec<Rect> = if std::mem::take(&mut whole) {
            vec![full]
        } else {
            let r = |r: &xproto::Rectangle| Rect { x: r.x.into(), y: r.y.into(), w: r.width.into(), h: r.height.into() };
            changed.rectangles.iter().map(r).collect()
        };
        let top = rects.iter().map(|r| r.y.clamp(0, full.h)).min().unwrap_or(0);
        let bottom = rects.iter().map(|r| (r.y + r.h).clamp(0, full.h)).max().unwrap_or(0);
        if top >= bottom {
            continue;
        }
        let (rows, stride) = ((bottom - top) as usize, size.0 * 4);
        let pts_us = monotonic_us();
        let got = conn.shm_get_image(
            root, 0, top as i16, size.0 as u16, rows as u16, !0, ImageFormat::Z_PIXMAP.into(), shm.seg, 0,
        )?;
        if got.reply().is_err() {
            // The screen shrank in between; the resize event is on its way.
            (dirty, whole) = (true, true);
            continue;
        }
        let bytes = shm.bytes(stride * rows);
        let now = (0..slip_proto::MAX_SCREENS).map_while(|i| arranged.get(i));
        let fits = |s: &ScreenMode| s.x >= 0 && s.y >= 0 && s.x + s.width as i32 <= full.w && s.y + s.height as i32 <= full.h;
        let screens: Vec<ScreenMode> = now.collect();
        let as_arranged = match &screens[..] {
            [one] => (one.width as i32, one.height as i32) == (full.w, full.h),
            all => all.iter().all(fits),
        };
        // Size and arrangement change one after the other. Only a desktop that changed its size by itself stays like this.
        if as_arranged {
            odd = None;
        } else if odd.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(1) {
            (dirty, whole) = (true, true);
            continue;
        }
        if screens.len() < 2 || !as_arranged {
            whole |= screens.len() > 1;
            sink.frame(Captured { bgra: bytes, stride, width: size.0, height: size.1, first_row: top as usize, rects: &rects, pts_us });
            shown.clear();
            sink.until_taken();
            continue;
        }
        if shown != screens {
            // Each screen needs its whole picture once.
            shown = screens;
            (dirty, whole) = (true, true);
            if (top, bottom) != (0, full.h) {
                continue;
            }
            (dirty, whole) = (false, false);
        }
        for (i, s) in shown.iter().enumerate() {
            let (w, h) = (s.width as i32, s.height as i32);
            let mine: Vec<Rect> = rects.iter().filter_map(|r| {
                let (x0, y0) = ((r.x - s.x).max(0), (r.y - s.y).max(0));
                let (x1, y1) = ((r.x + r.w - s.x).min(w), (r.y + r.h - s.y).min(h));
                (x0 < x1 && y0 < y1).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
            }).collect();
            if mine.is_empty() {
                continue;
            }
            // Rows of this screen that were copied.
            let (first, last) = ((top - s.y).max(0), (bottom - s.y).min(h));
            let at = (s.y + first - top) as usize * stride + s.x as usize * 4;
            let end = at + (last - first - 1) as usize * stride + w as usize * 4;
            sinks.on(i).frame(Captured {
                bgra: &bytes[at..end],
                stride,
                width: w as usize,
                height: h as usize,
                first_row: first as usize,
                rects: &mine,
                pts_us,
            });
        }
    }
}

trait SelectRoot {
    fn xproto_select_root(&self, root: u32) -> Result<()>;
}
impl SelectRoot for RustConnection {
    /// Asks to be told when the screen changes size.
    fn xproto_select_root(&self, root: u32) -> Result<()> {
        let aux = xproto::ChangeWindowAttributesAux::new().event_mask(xproto::EventMask::STRUCTURE_NOTIFY);
        self.change_window_attributes(root, &aux)?.check()?;
        Ok(())
    }
}

fn cursor(conn: &RustConnection, sink: &mut Sink) -> Result<()> {
    let c = conn.xfixes_get_cursor_image()?.reply()?;
    let visible = c.width > 0 && c.height > 0 && c.cursor_image.iter().any(|p| p >> 24 != 0);
    sink.cursor(visible.then(|| CursorImage {
        width: c.width.into(),
        height: c.height.into(),
        hot_x: c.xhot.into(),
        hot_y: c.yhot.into(),
        bgra: c.cursor_image.iter().flat_map(|p| p.to_le_bytes()).collect(),
    }));
    Ok(())
}

fn input(rx: UnboundedReceiver<ClientMsg>, arranged: &Arrangement) -> Result<()> {
    // Programs cannot put fingers on an X server.
    let mut rx = super::touch::AsMouse::new(rx);
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let mut held = BTreeSet::<(u8, u8)>::new();
    let mut wheel = (0, 0);
    while let Some(msg) = rx.blocking_recv() {
        let fake = |kind: u8, detail: u8, x: i16, y: i16| conn.xtest_fake_input(kind, detail, 0, root, x, y, 0);
        // Press and release event numbers for keys and buttons.
        const KEY: (u8, u8) = (xproto::KEY_PRESS_EVENT, xproto::KEY_RELEASE_EVENT);
        const BUTTON: (u8, u8) = (xproto::BUTTON_PRESS_EVENT, xproto::BUTTON_RELEASE_EVENT);
        let mut set = |(press, release): (u8, u8), detail: u8, down: bool| -> Result<()> {
            if if down { held.insert((release, detail)) } else { held.remove(&(release, detail)) } {
                fake(if down { press } else { release }, detail, 0, 0)?;
            }
            Ok(())
        };
        match msg {
            ClientMsg::MouseMove { screen, x, y } => {
                if let Some((x, y)) = arranged.pixel(screen, x, y) {
                    fake(xproto::MOTION_NOTIFY_EVENT, 0, x as i16, y as i16)?;
                }
            }
            ClientMsg::MouseMotion { dx, dy } => {
                let part = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
                // The 1 stands for "by this much".
                conn.xtest_fake_input(xproto::MOTION_NOTIFY_EVENT, 1, 0, x11rb::NONE, part(dx), part(dy), 0)?;
            }
            ClientMsg::MouseButton { button, pressed } => {
                let n = match button {
                    MouseButton::Left => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Right => 3,
                    MouseButton::Back => 8,
                    MouseButton::Forward => 9,
                };
                set(BUTTON, n, pressed)?;
            }
            ClientMsg::Wheel { dx, dy } => {
                wheel = (wheel.0 + dx, wheel.1 + dy);
                for (sum, back, forward) in [(&mut wheel.1, 4, 5), (&mut wheel.0, 6, 7)] {
                    while sum.abs() >= 120 {
                        let n = if *sum < 0 { back } else { forward };
                        *sum -= sum.signum() * 120;
                        fake(BUTTON.0, n, 0, 0)?;
                        fake(BUTTON.1, n, 0, 0)?;
                    }
                }
            }
            // X key codes are Linux key codes plus 8.
            ClientMsg::Key { code, pressed } => {
                if let Ok(code) = u8::try_from(code + 8) {
                    set(KEY, code, pressed)?;
                }
            }
            ClientMsg::ReleaseAll => {
                for (release, detail) in std::mem::take(&mut held) {
                    fake(release, detail, 0, 0)?;
                }
            }
            _ => {}
        }
        conn.flush()?;
    }
    Ok(())
}

/// Makes the X screen large enough for all wanted screens and tells programs where each of them is. Returns their
/// places, which start at 0, 0.
fn set_screens(want: &[ScreenMode], fps: u32) -> Result<Vec<ScreenMode>> {
    let (left, top) = (want.iter().map(|s| s.x).min().unwrap_or(0), want.iter().map(|s| s.y).min().unwrap_or(0));
    let mut screens: Vec<_> = want.iter().map(|s| ScreenMode { x: s.x - left, y: s.y - top, ..*s }).collect();
    let far = |f: fn(&ScreenMode) -> i32| screens.iter().map(f).max().unwrap_or(0);
    let (w, h) = set_size(far(|s| s.x + s.width as i32), far(|s| s.y + s.height as i32), fps)?;
    if let [one] = &mut screens[..] {
        (one.width, one.height) = (w.into(), h.into());
    }
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let ours = |i: usize| -> Result<u32> { Ok(conn.intern_atom(false, format!("slip-{i}").as_bytes())?.reply()?.atom) };
    let output = *conn.randr_get_screen_resources_current(root)?.reply()?.outputs.first().context("no X output")?;
    let old: Vec<u32> = conn.randr_get_monitors(root, true)?.reply()?.monitors.iter().map(|m| m.name).collect();
    // Programs should see only the finished arrangement. An existing one is not replaced reliably, so they all go first.
    conn.grab_server()?;
    let change = || -> Result<()> {
        for i in 0..slip_proto::MAX_SCREENS {
            let name = ours(i)?;
            if old.contains(&name) {
                conn.randr_delete_monitor(root, name)?.check()?;
            }
        }
        for (i, s) in screens.iter().enumerate().filter(|_| screens.len() > 1) {
            let monitor = randr::MonitorInfo {
                name: ours(i)?,
                primary: i == 0,
                automatic: false,
                x: s.x as i16,
                y: s.y as i16,
                width: s.width as u16,
                height: s.height as u16,
                width_in_millimeters: s.width * 254 / 960,
                height_in_millimeters: s.height * 254 / 960,
                // The first one takes the place of the real output.
                outputs: if i == 0 { vec![output] } else { vec![] },
            };
            conn.randr_set_monitor(root, monitor)?.check().context("X refused more screens")?;
        }
        Ok(())
    };
    let r = change();
    conn.ungrab_server()?.check()?;
    r?;
    Ok(screens)
}

/// Changes the size of the whole X screen and returns what it became.
fn set_size(w: i32, h: i32, fps: u32) -> Result<(u16, u16)> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let (w, h) = (u16::try_from(w)?, u16::try_from(h)?);
    let range = conn.randr_get_screen_size_range(root)?.reply()?;
    let (w, h) = (w.clamp(range.min_width, range.max_width), h.clamp(range.min_height, range.max_height));
    let res = conn.randr_get_screen_resources_current(root)?.reply()?;
    let (output, crtc) = (*res.outputs.first().context("no X output")?, *res.crtcs.first().context("no X screen")?);
    // Programs such as Firefox draw at the rate the mode states.
    let fps = fps.clamp(1, 600);
    let clock = (u64::from(w) * u64::from(h) * u64::from(fps)).min(u32::MAX.into()) as u32;
    let fits = |i: &&randr::ModeInfo| (i.width, i.height, i.dot_clock) == (w, h, clock) && (i.htotal, i.vtotal) == (w, h);
    let now = conn.randr_get_crtc_info(crtc, 0)?.reply()?;
    let g = conn.get_geometry(root)?.reply()?;
    let same_size = (g.width, g.height) == (w, h);
    let mode = match res.modes.iter().find(fits) {
        Some(i) if i.id == now.mode && same_size => return Ok((w, h)),
        Some(i) => i.id,
        None => {
            let name = format!("slip-{w}x{h}-{fps}");
            let info = randr::ModeInfo {
                width: w,
                height: h,
                // There is no real display behind it, so no need for blanking.
                dot_clock: clock,
                htotal: w,
                vtotal: h,
                name_len: name.len() as u16,
                ..Default::default()
            };
            conn.randr_create_mode(root, info, name.as_bytes())?.reply().context("X refused the size")?.mode
        }
    };
    // Harmless if the output has the mode already.
    let _ = conn.randr_add_output_mode(output, mode)?.check();
    change_crtc(&conn, root, crtc, output, mode, (w, h), same_size).map(|()| (w, h))
}

fn change_crtc(conn: &RustConnection, root: u32, crtc: u32, output: u32, mode: u32, (w, h): (u16, u16), same_size: bool) -> Result<()> {
    let (mm_w, mm_h) = (u32::from(w) * 254 / 960, u32::from(h) * 254 / 960);
    conn.grab_server()?;
    let change = || -> Result<()> {
        if !same_size {
            let off = conn.randr_set_crtc_config(crtc, 0, 0, 0, 0, x11rb::NONE, randr::Rotation::ROTATE0, &[])?;
            off.reply()?;
            conn.randr_set_screen_size(root, w, h, mm_w, mm_h)?.check()?;
        }
        let on = conn.randr_set_crtc_config(crtc, 0, 0, 0, 0, mode, randr::Rotation::ROTATE0, &[output])?;
        ensure!(on.reply()?.status == randr::SetConfig::SUCCESS, "X refused the size");
        Ok(())
    };
    let r = change();
    conn.ungrab_server()?.check()?;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_largest_size_that_fits() {
        let have = [(1280, 800), (1920, 1080), (2560, 1440), (1024, 768)];
        assert_eq!(best_size(&have, (1920, 1080)), Some((1920, 1080)));
        assert_eq!(best_size(&have, (1900, 1000)), Some((1280, 800)));
        assert_eq!(best_size(&have, (800, 600)), None);
    }
}
