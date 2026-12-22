//! The Windows desktop as it is on the main screen: Desktop Duplication for the picture, SendInput for input.

use super::{cursor_shape::{to_bgra, Kind}, virtual_display::{self, dev_mode, Layout}, Desktop, Mode};
use crate::{
    codec::{CaptureSink, Captured, Rect},
    native::{counter_us, monotonic_us},
    Sink,
};
use anyhow::{bail, ensure, Context, Result};
use slip_proto::{keys, ClientMsg, CursorImage, MouseButton};
use std::{
    collections::BTreeSet,
    sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::{
    core::{Interface, HSTRING, PCWSTR},
    Win32::{
        Foundation::{GENERIC_ALL, HMODULE, RECT},
        Graphics::{Direct3D::D3D_DRIVER_TYPE_UNKNOWN, Direct3D11::*, Dxgi::{Common::*, *}, Gdi::*},
        System::{Power::*, StationsAndDesktops::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

pub fn open(fps: u32) -> Result<Desktop> {
    let before = Layout::current()?;
    let keep = Box::new(Restore(before));
    if virtual_display::find().is_some() {
        // Tried again as soon as a viewer says which size it wants.
        if let Err(e) = virtual_display::set_mode(Mode { width: 1920, height: 1080, fps: fps.min(60) }) {
            eprintln!("cannot use the virtual display: {e:#}");
        }
    }
    let (_, _, d) = main_output()?;
    let r = d.DesktopCoordinates;
    let fps = Arc::new(AtomicU32::new(60));
    let rate = fps.clone();
    Ok(Desktop {
        name: "Windows",
        size: ((r.right - r.left) as u32, (r.bottom - r.top) as u32),
        capture: Box::new(move |sink| capture(sink, &rate)),
        clipboard: Box::new(slip_clipboard::windows::run),
        input: Box::new(input),
        set_mode: Box::new(move |m| {
            fps.store(m.fps, Relaxed);
            set_mode(m)
        }),
        keep,
    })
}

/// The screen at the origin, which is always the main one, and the graphics card it belongs to.
fn main_output() -> Result<(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)> {
    // SAFETY: COM calls without special requirements.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for a in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            for o in (0..).map_while(|i| a.EnumOutputs(i).ok()) {
                let d = o.GetDesc()?;
                if d.AttachedToDesktop.as_bool() && (d.DesktopCoordinates.left, d.DesktopCoordinates.top) == (0, 0) {
                    return Ok((a, o.cast()?, d));
                }
            }
        }
    }
    bail!("no screen found: run this in a logged-in session, not as a service")
}

/// Lets the current thread reach the desktop now shown, which differs for logins and admin prompts.
/// Windows grants that only to the system account; otherwise nothing changes.
fn follow_desktop() {
    // SAFETY: the handle stays open while the thread uses it, and the one it replaces is closed after.
    unsafe {
        if let Ok(now) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0)) {
            if SetThreadDesktop(now).is_err() {
                let _ = CloseDesktop(now);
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
    fn new() -> Result<Self> {
        let (adapter, output, _) = main_output()?;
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
            _ => Kind::Colour,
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

fn capture(mut sink: Sink, fps: &AtomicU32) -> Result<()> {
    // SAFETY: no preconditions. A sleeping screen has no picture to share.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
    let mut complained = false;
    let mut shape = None;
    loop {
        // Mode changes, the lock screen and admin prompts all end a duplication. It can start again once they are over.
        follow_desktop();
        let lost = match Duplication::new() {
            Ok(mut d) => {
                if std::mem::take(&mut complained) {
                    eprintln!("the screen is available again");
                }
                duplicate(&mut d, &mut sink, fps, &mut shape)
            }
            Err(e) => {
                if !std::mem::replace(&mut complained, true) {
                    eprintln!("the screen is not available now: {e:#}");
                }
                std::thread::sleep(Duration::from_millis(250));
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
fn duplicate(d: &mut Duplication, sink: &mut Sink, fps: &AtomicU32, shape: &mut Option<CursorImage>) -> Result<()> {
    let (w, h) = d.size;
    let full = Rect { x: 0, y: 0, w: w as i32, h: h as i32 };
    let (mut whole, mut next) = (true, Instant::now());
    loop {
        let (mut info, mut frame) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        // SAFETY: valid result pointers. Every acquired frame is released below or by dropping `d`.
        match unsafe { d.dup.AcquireNextFrame(500, &mut info, &mut frame) } {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
            r => r?,
        }
        if info.PointerShapeBufferSize > 0 {
            *shape = d.cursor(info.PointerShapeBufferSize)?;
        }
        if info.LastMouseUpdateTime != 0 {
            sink.cursor(shape.clone().filter(|_| info.PointerPosition.Visible.as_bool()));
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
        // SAFETY: the frame acquired above.
        unsafe { d.dup.ReleaseFrame()? };
        if drew {
            // Changes made during the wait add up in the next frame.
            let (now, interval) = (Instant::now(), Duration::from_secs(1).mul_f32(0.93) / fps.load(Relaxed).max(1));
            next = if next + interval < now { now } else { next + interval };
            std::thread::sleep(next.saturating_duration_since(now));
        }
    }
}

fn input(mut rx: UnboundedReceiver<ClientMsg>) -> Result<()> {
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
    let screen = || unsafe { (GetSystemMetrics(SM_CXSCREEN).max(1), GetSystemMetrics(SM_CYSCREEN).max(1)) };
    let mut held = BTreeSet::new();
    while let Some(msg) = rx.blocking_recv() {
        let mut set = |h: Held, down: bool| {
            // Windows expects a key that is held to repeat, a button not.
            let new = if down { held.insert(h) } else { held.remove(&h) };
            if new || (down && matches!(h, Held::Key(_))) {
                event(h, down).into_iter().for_each(send);
            }
        };
        match msg {
            ClientMsg::MouseMove { x, y } => {
                let (w, h) = screen();
                // Windows rounds down when it turns these units into pixels, so aim at the pixel's middle.
                let at = |v: u16, len: i32| {
                    let (len, px) = (i64::from(len), i64::from(v) * (i64::from(len) - 1) / 65535);
                    ((px * 2 + 1) * 32768 / len) as i32
                };
                send(mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, at(x, w), at(y, h), 0));
            }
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
            ClientMsg::ReleaseAll => {
                for h in std::mem::take(&mut held) {
                    event(h, false).into_iter().for_each(send);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Uses the virtual display if it is installed. Otherwise switches to the closest size the screen offers.
fn set_mode(want: Mode) -> Result<()> {
    if virtual_display::find().is_some() {
        return virtual_display::set_mode(want);
    }
    let (.., d) = main_output()?;
    let name = HSTRING::from_wide(&d.DeviceName[..d.DeviceName.iter().position(|c| *c == 0).unwrap_or(d.DeviceName.len())]);
    // How much of the two sizes overlap, from 0 to 1.
    let fit = |m: &DEVMODEW| {
        let area = |w: u32, h: u32| f64::from(w) * f64::from(h);
        let both = area(m.dmPelsWidth.min(want.width), m.dmPelsHeight.min(want.height));
        both / (area(m.dmPelsWidth, m.dmPelsHeight) + area(want.width, want.height) - both)
    };
    let rate = |m: &DEVMODEW| m.dmDisplayFrequency.min(want.fps);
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

fn current_mode(name: &HSTRING) -> Result<DEVMODEW> {
    let mut m = dev_mode();
    // SAFETY: a valid name, and the structure states its size.
    ensure!(unsafe { EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut m) }.as_bool(), "cannot read the screen's size");
    Ok(m)
}

/// Changes a screen's mode without saving it.
pub fn apply_mode(name: &HSTRING, mut m: DEVMODEW) -> Result<()> {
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

/// Puts the screens back as they were when dropped.
struct Restore(Layout);
impl Drop for Restore {
    fn drop(&mut self) {
        // SAFETY: no arguments means the saved settings.
        unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
        if let Err(e) = self.0.apply() {
            eprintln!("could not bring the screens back: {e:#}");
        }
    }
}
