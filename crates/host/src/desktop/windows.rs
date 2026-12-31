//! The Windows desktop as it is on the main screen: Desktop Duplication for the picture, SendInput for input.

use super::{
    touch_windows,
    cursor_shape::{to_bgra, Kind}, one_screen, virtual_display::{self, Layout, Scales}, Arrangement, Desktop, ScreenMode,
};
use crate::{
    codec::{CaptureSink, Captured, Rect},
    native::{counter_us, monotonic_us, speakers},
    LocalMonitors, Sink, Sinks,
};
use anyhow::{ensure, Context, Result};
use slip_proto::{keys, ClientMsg, CursorImage, MouseButton};
use std::{
    collections::BTreeSet,
    sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::{
    core::{Interface, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{GENERIC_ALL, HMODULE, RECT},
        Graphics::{Direct3D::D3D_DRIVER_TYPE_UNKNOWN, Direct3D11::*, Dxgi::{Common::*, *}, Gdi::*},
        System::{Power::*, RemoteDesktop::*, Shutdown::LockWorkStation, StationsAndDesktops::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

/// Windows refuses to go from here to a lower rate. For fewer frames than that, only capture slows down.
const LEAST_HZ: u32 = 60;

pub fn open(local: LocalMonitors, local_sound: bool) -> Result<Desktop> {
    let ours = virtual_display::installed();
    let mut scales = Scales::default();
    let monitors = Arc::new(Mutex::new(Monitors::new(if ours { local } else { LocalMonitors::Off }, local_sound)?));
    let owner = monitors.clone();
    let keep = Box::new(Restore(monitors.clone()));
    let resting = lock(&monitors).resting;
    if ours && !resting {
        // Tried again as soon as a viewer says which size it wants.
        if let Err(e) = virtual_display::set(&one_screen(1920, 1080), LEAST_HZ, &mut scales) {
            eprintln!("cannot use the virtual display: {e:#}");
        }
    }
    let screens = if resting { one_screen(1920, 1080).to_vec() } else { outputs()? };
    let arranged = Arrangement::new(if resting { vec![] } else { screens.clone() });
    let (for_capture, for_input) = (arranged.clone(), arranged.clone());
    let fps = Arc::new(AtomicU32::new(60));
    let rate = fps.clone();
    Ok(Desktop {
        alone: false,
        name: "Windows".into(),
        max_screens: if ours { virtual_display::MAX_SCREENS } else { screens.len().min(slip_proto::MAX_SCREENS) },
        screens: screens[..1].to_vec(),
        capture: Box::new(move |sinks| capture_all(&sinks, &rate, &for_capture)),
        clipboard: Box::new(crate::clipboard_windows::share),
        input: Box::new(move |rx| input(rx, &for_input)),
        own: Box::new(move || lock(&owner).own()),
        set_mode: Box::new(move |want, r| {
            if want.is_empty() {
                return lock(&monitors).rest(|| arranged.set(vec![]));
            }
            fps.store(r.fps, Relaxed);
            let hz = r.fps.max(LEAST_HZ);
            lock(&monitors).leave()?;
            // Windows starts its driver again if that failed, which takes a few seconds.
            let start = Instant::now();
            while ours && !virtual_display::installed() && start.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(100));
            }
            if virtual_display::installed() {
                virtual_display::set(want, hz, &mut scales)?;
            } else if let [one] = want {
                if ours {
                    eprintln!("the virtual display is gone, so the computer's own monitor is shared");
                }
                closest_mode(*one, hz)?;
            }
            arranged.set(outputs()?.into_iter().take(want.len()).collect());
            Ok(())
        }),
        keep,
    })
}

/// Every screen in use.
fn all_outputs() -> Result<Vec<(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)>> {
    let mut all = vec![];
    // SAFETY: plain COM calls; a fresh factory sees screens that appeared since.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for a in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            for o in (0..).map_while(|i| a.EnumOutputs(i).ok()) {
                let d = o.GetDesc()?;
                // The same screen can show up under a second adapter that draws for it.
                let known = |x: &(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)| x.2.DeviceName == d.DeviceName;
                if d.AttachedToDesktop.as_bool() && !all.iter().any(known) {
                    all.push((a.clone(), o.cast()?, d));
                }
            }
        }
    }
    let at = |d: &DXGI_OUTPUT_DESC| (d.DesktopCoordinates.left, d.DesktopCoordinates.top);
    // The main screen is always at 0, 0. The others follow by name, which keeps virtual ones in order.
    all.sort_by_key(|(.., d)| (at(d) != (0, 0), d.DeviceName));
    ensure!(!all.is_empty(), "no screen found: run this in a logged-in session, not as a service");
    Ok(all)
}

fn outputs() -> Result<Vec<ScreenMode>> {
    Ok(all_outputs()?.iter().map(|(.., d)| {
        let r = d.DesktopCoordinates;
        ScreenMode { x: r.left, y: r.top, width: (r.right - r.left) as u32, height: (r.bottom - r.top) as u32, scale: 0 }
    }).collect())
}

fn output_at(s: ScreenMode) -> Result<(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)> {
    let here = |d: &DXGI_OUTPUT_DESC| (d.DesktopCoordinates.left, d.DesktopCoordinates.top) == (s.x, s.y);
    all_outputs()?.into_iter().find(|(.., d)| here(d)).context("the screen is gone")
}

/// Lets the current thread reach the desktop now shown, which differs for logins and admin prompts.
/// Windows grants that only to the system account; otherwise nothing changes.
pub(super) fn follow_desktop() {
    thread_local!(static HELD: std::cell::Cell<Option<HDESK>> = const { std::cell::Cell::new(None) });
    // SAFETY: the handle stays open while the thread uses it, and the one it replaces is closed after.
    unsafe {
        if let Ok(now) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0)) {
            let done = if SetThreadDesktop(now).is_ok() { HELD.replace(Some(now)) } else { Some(now) };
            if let Some(d) = done {
                let _ = CloseDesktop(d);
            }
        }
    }
}

struct Duplication {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    size: (usize, usize),
    /// The picture is in ordinary memory already, as with graphics cards without 3D.
    in_memory: bool,
    staging: Option<ID3D11Texture2D>,
}

impl Duplication {
    fn new(screen: ScreenMode) -> Result<Self> {
        let (adapter, output, _) = output_at(screen)?;
        // SAFETY: COM calls with valid arguments and result pointers.
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                &adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None,
                D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context),
            )?;
            let (device, context) = (device.context("no graphics device")?, context.context("no graphics device")?);
            let dup = output.DuplicateOutput(&device)?;
            let d = dup.GetDesc();
            ensure!(
                matches!(d.Rotation, DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED),
                "rotated screens are not supported yet"
            );
            let size = (d.ModeDesc.Width as usize, d.ModeDesc.Height as usize);
            Ok(Self { device, context, dup, size, in_memory: d.DesktopImageInSystemMemory.as_bool(), staging: None })
        }
    }

    /// The changed areas of the frame being held.
    fn changes(&self, bytes: u32) -> Result<Vec<Rect>> {
        let rect = |r: &RECT| Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top };
        let mut out = vec![];
        // SAFETY: both buffers are as large as stated, and only what was filled in is read.
        unsafe {
            let mut used = 0;
            let mut moved = vec![DXGI_OUTDUPL_MOVE_RECT::default(); bytes as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>() + 1];
            self.dup.GetFrameMoveRects((moved.len() * size_of::<DXGI_OUTDUPL_MOVE_RECT>()) as u32, moved.as_mut_ptr(), &mut used)?;
            out.extend(moved.iter().take(used as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()).map(|m| rect(&m.DestinationRect)));
            let mut dirty = vec![RECT::default(); bytes as usize / size_of::<RECT>() + 1];
            self.dup.GetFrameDirtyRects((dirty.len() * size_of::<RECT>()) as u32, dirty.as_mut_ptr(), &mut used)?;
            out.extend(dirty.iter().take(used as usize / size_of::<RECT>()).map(rect));
        }
        Ok(out)
    }

    /// Hands picture rows `top..bottom` of the held frame to `f`, with the distance between rows in bytes.
    fn read(&mut self, frame: &IDXGIResource, (top, bottom): (usize, usize), f: impl FnOnce(&[u8], usize)) -> Result<()> {
        let (w, h) = self.size;
        // The last row may lack its padding.
        let len = |pitch: usize| (bottom - top - 1) * pitch + w * 4;
        // SAFETY: the mapped picture covers all rows of the screen and stays mapped while `f` runs.
        unsafe {
            if self.in_memory {
                let m = self.dup.MapDesktopSurface()?;
                let pitch = m.Pitch as usize;
                f(std::slice::from_raw_parts(m.pBits.add(top * pitch), len(pitch)), pitch);
                return Ok(self.dup.UnMapDesktopSurface()?);
            }
            if self.staging.is_none() {
                let d = D3D11_TEXTURE2D_DESC {
                    Width: w as u32,
                    Height: h as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..Default::default()
                };
                self.device.CreateTexture2D(&d, None, Some(&mut self.staging))?;
            }
            let staging = self.staging.as_ref().context("no staging texture")?;
            let area = D3D11_BOX { left: 0, top: top as u32, front: 0, right: w as u32, bottom: bottom as u32, back: 1 };
            let screen: ID3D11Texture2D = frame.cast()?;
            self.context.CopySubresourceRegion(staging, 0, 0, top as u32, 0, &screen, 0, Some(&area));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let pitch = m.RowPitch as usize;
            f(std::slice::from_raw_parts(m.pData.cast::<u8>().add(top * pitch), len(pitch)), pitch);
            self.context.Unmap(staging, 0);
        }
        Ok(())
    }

    fn cursor(&self, bytes: u32) -> Result<Option<CursorImage>> {
        let mut data = vec![0u8; bytes as usize];
        let (mut used, mut i) = (0, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
        // SAFETY: the buffer is as large as stated.
        unsafe { self.dup.GetFramePointerShape(bytes, data.as_mut_ptr().cast(), &mut used, &mut i)? };
        let kind = match DXGI_OUTDUPL_POINTER_SHAPE_TYPE(i.Type as i32) {
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME => Kind::Mono,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR => Kind::Masked,
            _ => Kind::Color,
        };
        Ok(to_bgra(kind, i.Width as usize, i.Height as usize, i.Pitch as usize, &data).map(|(w, h, bgra)| CursorImage {
            width: w as u32,
            height: h as u32,
            hot_x: i.HotSpot.x.clamp(0, w as i32 - 1) as u32,
            hot_y: i.HotSpot.y.clamp(0, h as i32 - 1) as u32,
            bgra,
        }))
    }
}

fn capture_all(sinks: &Sinks, fps: &AtomicU32, arranged: &Arrangement) -> Result<()> {
    // SAFETY: no preconditions. Nobody can connect to a sleeping computer.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    std::thread::scope(|s| {
        for i in 0..slip_proto::MAX_SCREENS {
            s.spawn(move || capture(sinks.on(i), fps, arranged, i));
        }
    });
    Ok(())
}

fn capture(mut sink: Sink, fps: &AtomicU32, arranged: &Arrangement, index: usize) {
    let (mut complained, mut failed) = (false, 0);
    let mut shape = None;
    loop {
        // Mode changes, the lock screen and admin prompts all end a duplication. It can start again once they are over.
        let Some(screen) = arranged.get(index) else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        follow_desktop();
        let lost = match Duplication::new(screen) {
            Ok(mut d) => {
                failed = 0;
                if std::mem::take(&mut complained) {
                    eprintln!("the screen is available again");
                }
                duplicate(&mut d, &mut sink, fps, &mut shape, &|| arranged.get(index) == Some(screen))
            }
            Err(e) => {
                // It is normal for a moment while sizes change.
                failed += 1;
                if failed == 20 && !std::mem::replace(&mut complained, true) {
                    eprintln!("the screen is not available now: {e:#}");
                }
                std::thread::sleep(Duration::from_millis(if failed < 20 { 15 } else { 250 }));
                continue;
            }
        };
        let expected = lost.as_ref().err().and_then(|e| e.downcast_ref::<windows::core::Error>()).map(|e| e.code());
        if let (Err(e), false) = (lost, expected == Some(DXGI_ERROR_ACCESS_LOST)) {
            eprintln!("screen capture starts over: {e:#}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Passes on changes until Windows takes the duplication away, which is reported as an error.
fn duplicate(d: &mut Duplication, sink: &mut Sink, fps: &AtomicU32, shape: &mut Option<CursorImage>, current: &dyn Fn() -> bool) -> Result<()> {
    let (w, h) = d.size;
    let full = Rect { x: 0, y: 0, w: w as i32, h: h as i32 };
    let started = Instant::now();
    let (mut whole, mut next) = (true, started);
    loop {
        let (mut info, mut frame) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        if !current() {
            return Err(windows::core::Error::from(DXGI_ERROR_ACCESS_LOST).into());
        }
        // SAFETY: valid result pointers. Every acquired frame is released below or by dropping `d`.
        match unsafe { d.dup.AcquireNextFrame(100, &mut info, &mut frame) } {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
            r => r?,
        }
        if info.PointerShapeBufferSize > 0 {
            *shape = d.cursor(info.PointerShapeBufferSize)?;
        }
        if info.LastMouseUpdateTime != 0 {
            sink.cursor(shape.clone().filter(|_| info.PointerPosition.Visible.as_bool()));
        }
        // The first picture is often black, with the real one right behind it.
        if whole && info.LastPresentTime == 0 && started.elapsed() < Duration::from_millis(150) {
            drop(frame);
            // SAFETY: the frame acquired above.
            unsafe { d.dup.ReleaseFrame()? };
            continue;
        }
        let drew = whole || info.LastPresentTime != 0;
        if drew {
            let rects = if whole { vec![full] } else { d.changes(info.TotalMetadataBufferSize)? };
            let top = rects.iter().map(|r| r.y.clamp(0, full.h)).min().unwrap_or(0) as usize;
            let bottom = rects.iter().map(|r| (r.y + r.h).clamp(0, full.h)).max().unwrap_or(0) as usize;
            if let (true, Some(frame)) = (top < bottom, &frame) {
                let now = monotonic_us();
                let pts_us = if info.LastPresentTime == 0 { now } else { counter_us(info.LastPresentTime).min(now) };
                d.read(frame, (top, bottom), |bgra, stride| {
                    sink.frame(Captured { bgra, stride, width: w, height: h, first_row: top, rects: &rects, pts_us });
                })?;
                whole = false;
            }
        }
        drop(frame);
        let fps = fps.load(Relaxed).max(1);
        // Windows copies every new frame once the last one is released. With a limit below the screen's rate, most of these
        // would be for nothing, and old by the time they are fetched. At the full rate, releasing late misses some instead.
        let hold = drew && fps < LEAST_HZ;
        if !hold {
            // SAFETY: the frame acquired above.
            unsafe { d.dup.ReleaseFrame()? };
        }
        if drew {
            // Changes made during the wait add up in the next frame.
            let (now, interval) = (Instant::now(), Duration::from_secs(1).mul_f32(0.93) / fps);
            next = if next + interval < now { now } else { next + interval };
            std::thread::sleep(next.saturating_duration_since(now));
            sink.until_taken();
        }
        if hold {
            // SAFETY: as above.
            unsafe { d.dup.ReleaseFrame()? };
        }
    }
}

fn input(mut rx: UnboundedReceiver<ClientMsg>, arranged: &Arrangement) -> Result<()> {
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Held {
        Key(u16),
        Button(u8),
    }
    fn event(h: Held, down: bool) -> Option<INPUT> {
        Some(match h {
            Held::Key(code) => {
                let up = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
                // The scan codes of these two depend on the state of other keys.
                let vk = match code {
                    69 => VK_NUMLOCK,
                    99 => VK_SNAPSHOT,
                    119 => VK_PAUSE,
                    _ => VIRTUAL_KEY(0),
                };
                let ki = if vk.0 != 0 {
                    let ext = if vk == VK_PAUSE { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_EXTENDEDKEY };
                    KEYBDINPUT { wVk: vk, dwFlags: up | ext, ..Default::default() }
                } else {
                    let (scan, ext) = keys::scan_code(code)?;
                    let ext = if ext { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
                    KEYBDINPUT { wScan: scan.into(), dwFlags: KEYEVENTF_SCANCODE | up | ext, ..Default::default() }
                };
                INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
            }
            Held::Button(n) => {
                let (press, release, data) = match n {
                    0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                    1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                    2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                    n => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, u32::from(n) - 2),
                };
                mouse(if down { press } else { release }, 0, 0, data)
            }
        })
    }
    fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> INPUT {
        INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data, dwFlags: flags, ..Default::default() } } }
    }
    fn send(i: INPUT) {
        // SAFETY: one valid event of the stated size.
        let go = || unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
        if go() == 0 {
            follow_desktop();
            go();
        }
    }
    // SAFETY: no preconditions.
    let metric = |i| unsafe { GetSystemMetrics(i) };
    let mut held = BTreeSet::new();
    let mut touch = None;
    while let Some(msg) = rx.blocking_recv() {
        let holds = |keys: [u16; 2]| keys.iter().any(|c| held.contains(&Held::Key(*c)));
        if matches!(msg, ClientMsg::Key { code: 111, pressed: true }) && holds([29, 97]) && holds([56, 100]) {
            // Windows takes this combination only from a keyboard, or from its own account in a special way.
            if let Err(e) = crate::service::ask_for_attention() {
                eprintln!("Ctrl+Alt+Del works only with the service: {e}");
            }
            continue;
        }
        let mut set = |h: Held, down: bool| {
            // Windows expects a key that is held to repeat, a button not.
            let new = if down { held.insert(h) } else { held.remove(&h) };
            if new || (down && matches!(h, Held::Key(_))) {
                event(h, down).into_iter().for_each(send);
            }
        };
        match msg {
            ClientMsg::MouseMove { screen, x, y } => {
                let Some((x, y)) = arranged.pixel(screen, x, y) else { continue };
                // Windows rounds down when it turns these units into pixels, so aim at the pixel's middle.
                let at = |px: i32, start, len| {
                    let (px, len) = (i64::from(px - metric(start)), i64::from(metric(len).max(1)));
                    ((px * 2 + 1) * 32768 / len) as i32
                };
                let (dx, dy) = (at(x, SM_XVIRTUALSCREEN, SM_CXVIRTUALSCREEN), at(y, SM_YVIRTUALSCREEN, SM_CYVIRTUALSCREEN));
                send(mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, dx, dy, 0));
            }
            ClientMsg::MouseMotion { dx, dy } => send(mouse(MOUSEEVENTF_MOVE, dx, dy, 0)),
            ClientMsg::MouseButton { button, pressed } => {
                let n = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 3,
                    MouseButton::Forward => 4,
                };
                set(Held::Button(n), pressed);
            }
            ClientMsg::Wheel { dx, dy } => {
                // Windows counts up as positive.
                for (flag, amount) in [(MOUSEEVENTF_WHEEL, dy.saturating_neg()), (MOUSEEVENTF_HWHEEL, dx)] {
                    if amount != 0 {
                        send(mouse(flag, 0, 0, amount as u32));
                    }
                }
            }
            ClientMsg::Key { code, pressed } => set(Held::Key(code), pressed),
            ClientMsg::Touch { screen, finger, phase, x, y } => {
                let Some(at) = arranged.pixel(screen, x, y) else { continue };
                let _ = touch.get_or_insert_with(touch_windows::start).send(touch_windows::Event::Finger(finger, phase, at));
            }
            ClientMsg::ReleaseAll => {
                touch.iter().for_each(|t| drop(t.send(touch_windows::Event::Release)));
                for h in std::mem::take(&mut held) {
                    event(h, false).into_iter().for_each(send);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Switches the main screen to the closest size it offers.
fn closest_mode(want: ScreenMode, fps: u32) -> Result<()> {
    let (.., d) = output_at(ScreenMode::default())?;
    let name = HSTRING::from_wide(&d.DeviceName[..d.DeviceName.iter().position(|c| *c == 0).unwrap_or(d.DeviceName.len())]);
    // How much of the two sizes overlap, from 0 to 1.
    let fit = |m: &DEVMODEW| {
        let area = |w: u32, h: u32| f64::from(w) * f64::from(h);
        let both = area(m.dmPelsWidth.min(want.width), m.dmPelsHeight.min(want.height));
        both / (area(m.dmPelsWidth, m.dmPelsHeight) + area(want.width, want.height) - both)
    };
    let rate = |m: &DEVMODEW| m.dmDisplayFrequency.min(fps);
    let mut best = current_mode(&name)?;
    for i in 0.. {
        let mut m = dev_mode();
        // SAFETY: a valid name, and the structure states its size.
        if !unsafe { EnumDisplaySettingsW(&name, ENUM_DISPLAY_SETTINGS_MODE(i), &mut m) }.as_bool() {
            break;
        }
        if m.dmBitsPerPel == 32 && (fit(&m), rate(&m)) > (fit(&best), rate(&best)) {
            best = m;
        }
    }
    apply_mode(&name, best)
}

fn dev_mode() -> DEVMODEW {
    DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() }
}

fn current_mode(name: &HSTRING) -> Result<DEVMODEW> {
    let mut m = dev_mode();
    // SAFETY: a valid name, and the structure states its size.
    ensure!(unsafe { EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut m) }.as_bool(), "cannot read the screen's size");
    Ok(m)
}

/// Changes a screen's mode without saving it.
fn apply_mode(name: &HSTRING, mut m: DEVMODEW) -> Result<()> {
    let key = |m: &DEVMODEW| (m.dmPelsWidth, m.dmPelsHeight, m.dmDisplayFrequency);
    if key(&current_mode(name)?) == key(&m) {
        return Ok(());
    }
    m.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
    // SAFETY: a valid name, and a mode the system offered for it.
    let r = unsafe { ChangeDisplaySettingsExW(name, Some(&m), None, CDS_FULLSCREEN, None) };
    ensure!(r == DISP_CHANGE_SUCCESSFUL, "Windows refused {}x{} (code {})", m.dmPelsWidth, m.dmPelsHeight, r.0);
    Ok(())
}

/// Who has the desktop: the computer's own monitors, or our virtual screens.
struct Monitors {
    /// When to give the desktop back to them.
    local: LocalMonitors,
    /// They have it.
    resting: bool,
    /// There were real ones. Some disappear while they are not used.
    real: bool,
    /// How they were arranged.
    before: Option<Layout>,
    /// The speakers may play on while the monitors are off.
    sound: bool,
}

impl Monitors {
    fn new(local: LocalMonitors, sound: bool) -> Result<Self> {
        let now = Layout::current()?;
        // Our screens are still there if the previous host crashed, and the desktop may be unlocked.
        let left_over = now.has_ours();
        let real = virtual_display::real_monitors();
        // Until the first viewer comes, a virtual machine's console keeps the desktop too: somebody may be installing us there.
        let resting = !left_over && local != LocalMonitors::Off && !now.is_empty();
        stay_awake(!resting);
        let m = Self { local, resting, real, before: (!left_over).then_some(now), sound };
        // A host that crashed, or was replaced by an update, left the speakers silent.
        if resting || !m.hidden() || sound {
            speakers::restore();
        } else {
            speakers::silence();
        }
        Ok(m)
    }

    /// Whether the computer's own monitors are off and it is locked afterwards, rather than showing what the viewer does.
    fn hidden(&self) -> bool {
        self.local == LocalMonitors::On || self.local == LocalMonitors::Auto && self.real
    }

    /// The real monitors as they are without a viewer.
    fn own(&self) -> Vec<ScreenMode> {
        let now = if self.resting { Layout::current().ok() } else { None };
        let real = if self.resting { virtual_display::real_monitors() } else { self.real };
        now.as_ref().or(self.before.as_ref()).filter(|_| real).map(Layout::screens).unwrap_or_default()
    }

    /// A viewer needs the desktop.
    fn leave(&mut self) -> Result<()> {
        if self.resting {
            (self.before, self.real) = (Some(Layout::current()?), virtual_display::real_monitors());
            self.resting = false;
        }
        // They play again if the desktop could not be given back after the last viewer.
        if self.hidden() && !self.sound {
            speakers::silence();
        }
        stay_awake(true);
        Ok(())
    }

    /// Nobody needs it anymore. Whoever sits at the computer must not find it open.
    fn rest(&mut self, stop_capture: impl FnOnce()) -> Result<()> {
        self.real |= virtual_display::real_monitors();
        // Without our screens, the viewer saw the computer's own monitor, which got another size for that.
        let shared = !virtual_display::installed();
        if self.resting || !shared && !self.hidden() {
            return Ok(());
        }
        if !shared && !lock_computer() {
            // The monitors have to wait, but not the sound.
            speakers::restore();
            anyhow::bail!("Windows did not lock the computer");
        }
        stop_capture();
        self.give_back();
        if !shared && self.local != LocalMonitors::Off && user_locked() {
            // The picture of the lock screen can stay without its text when the monitors change, and then takes no keys
            // or clicks. This goes on to the login, which works.
            if let Err(e) = crate::service::ask_for_attention() {
                eprintln!("the login was not opened: {e}");
            }
        }
        stay_awake(false);
        Ok(())
    }

    fn give_back(&mut self) {
        // First, because the service waits only a few seconds for a host that it stops.
        speakers::restore();
        follow_desktop();
        let before = self.before.take();
        if !before.as_ref().is_some_and(Layout::is_shown) {
            // SAFETY: no arguments means the saved settings.
            unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
            if let Some(Err(e)) = before.as_ref().map(|l| l.apply(false)) {
                eprintln!("could not bring the screens back: {e:#}");
            }
        }
        virtual_display::off();
        if let Some(l) = before {
            bring_back(&l);
        }
        self.resting = true;
    }
}

/// Monitors take a moment to wake up. Until then, Windows arranges what it has by its own ideas, often at 60 Hz.
fn bring_back(before: &Layout) {
    let (start, mut good) = (Instant::now(), 0);
    while good < 5 {
        if before.is_shown() {
            good += 1;
        } else if start.elapsed() > Duration::from_secs(6) {
            // Perhaps somebody switched one off or unplugged it.
            return eprintln!("the monitors are not as they were before");
        } else {
            good = 0;
            follow_desktop();
            let _ = before.apply(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Puts everything back as it was when the host ends.
struct Restore(Arc<Mutex<Monitors>>);
impl Drop for Restore {
    fn drop(&mut self) {
        let mut m = lock(&self.0);
        if !m.resting {
            if m.hidden() && !lock_computer() {
                eprintln!("Windows did not lock the computer");
            }
            m.give_back();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keeps the screens on, or lets them sleep. It counts for the calling thread, until that asks again.
fn stay_awake(screens: bool) {
    let more = if screens { ES_DISPLAY_REQUIRED } else { EXECUTION_STATE(0) };
    // SAFETY: no preconditions.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | more) };
    if screens {
        // Screens that sleep already need somebody to move the mouse.
        follow_desktop();
        let mi = MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() };
        // SAFETY: one valid event of the stated size.
        unsafe { SendInput(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }], size_of::<INPUT>() as i32) };
    }
}

/// Locks the computer and waits until it is. True as well if nobody is logged in.
fn lock_computer() -> bool {
    let (start, mut ours) = (Instant::now(), false);
    loop {
        match locked() {
            Some(true) => {
                if ours {
                    // The lock screen is still being drawn, and may stay unfinished if the monitors change meanwhile.
                    std::thread::sleep(Duration::from_millis(1500));
                }
                return true;
            }
            Some(false) => {
                ours = true;
                // SAFETY: no preconditions.
                drop(unsafe { LockWorkStation() });
            }
            None => {}
        }
        if start.elapsed() > Duration::from_secs(3) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn locked() -> Option<bool> {
    session().map(|(user, locked)| !user || locked)
}

/// Somebody is logged in, and it is locked.
fn user_locked() -> bool {
    session() == Some((true, true))
}

/// Whether somebody is logged in here, and whether it is locked.
fn session() -> Option<(bool, bool)> {
    let (mut p, mut n) = (PWSTR::null(), 0);
    // SAFETY: Windows returns this structure for this question, and it is freed after its last use.
    unsafe {
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut p, &mut n).ok()?;
        let i = *p.0.cast::<WTSINFOEXW>();
        WTSFreeMemory(p.0.cast());
        let i = (i.Level == 1).then_some(i.Data.WTSInfoExLevel1)?;
        Some((i.UserName[0] != 0, i.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK))
    }
}
