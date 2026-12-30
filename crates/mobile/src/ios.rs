//! What `include/slip_mobile.h` says.

use crate::{keys, phase, screen, session::{News, Options, Session}, settings};
use slip_client::{hosts::{self, Hosts}, link::Target};
use std::{ffi::{c_char, c_void, CStr, CString}, sync::Arc};

type Tell = extern "C" fn(*mut c_void, i32, bool, i64, *const c_char, *const c_char, *const u8, usize);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AppSettings {
    fps: i32,
    quality: i32,
    mbps: i32,
    mode: i32,
    sound: bool,
    fit: i32,
}

impl From<AppSettings> for slip_proto::Settings {
    fn from(s: AppSettings) -> Self {
        settings(s.fps, s.quality, s.mbps, s.mode, s.sound, s.fit)
    }
}

struct Listener(*mut c_void, Tell);
// SAFETY: the header says that news comes on other threads.
unsafe impl Send for Listener {}
// SAFETY: as above.
unsafe impl Sync for Listener {}

impl Listener {
    fn tell(&self, n: &News) {
        let text = |s: &str| CString::new(s.replace('\0', "")).unwrap_or_default();
        let (t, d) = (text(&n.text), text(&n.detail));
        (self.1)(self.0, n.kind, n.flag, n.number, t.as_ptr(), d.as_ptr(), n.data.as_ptr(), n.data.len());
    }
}

/// # Safety
/// `p` is NULL or a C string.
unsafe fn string(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

/// # Safety
/// As in the header.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn slip_app_start(
    user: *mut c_void, news: Tell, address: *const c_char, name: *const c_char, password: *const c_char, width: i32, height: i32, scale: i32,
    density: f32, touchpad: bool, clipboard: bool, s: AppSettings,
) -> *mut Session {
    let listener = Listener(user, news);
    let options = Options {
        target: Target { address: string(address), user: string(name), password: string(password), remember: true, ..Default::default() },
        settings: s.into(), screen: screen(width, height, scale), clipboard, touchpad, density,
    };
    match Session::start(options, Arc::new(move |n| listener.tell(&n))) {
        Ok(s) => Box::into_raw(Box::new(s)),
        Err(e) => {
            eprintln!("cannot start: {e:#}");
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `app` came from `slip_app_start` and is not used again.
#[no_mangle]
pub unsafe extern "C" fn slip_app_stop(app: *mut Session) {
    if !app.is_null() {
        Box::from_raw(app).close();
    }
}

/// # Safety
/// The layer stays until it is replaced here, or the session stops.
#[no_mangle]
pub unsafe extern "C" fn slip_app_layer(app: *mut Session, layer: *mut c_void, width: u32, height: u32) {
    if let Some(s) = app.as_ref() {
        s.set_window((!layer.is_null()).then_some(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer)), (width.max(1), height.max(1)));
    }
}

/// Simple calls: name, arguments, and what to do.
macro_rules! calls {
    ($($name:ident($s:ident $(, $arg:ident: $kind:ty)*) $(-> $out:ty)? $body:block)*) => {$(
        /// # Safety
        /// `app` is open or NULL, and pointers are as the header asks for.
        #[no_mangle]
        pub unsafe extern "C" fn $name(app: *mut Session $(, $arg: $kind)*) $(-> $out)? {
            match app.as_ref() {
                Some($s) => $body,
                None => Default::default(),
            }
        }
    )*};
}

calls! {
    slip_app_trust(s) { s.trust() }
    slip_app_login(s, name: *const c_char, password: *const c_char) { s.login(string(name), string(password)) }
    slip_app_again(s) { s.again() }
    slip_app_resize(s, width: u32, height: u32) { s.resize((width.max(1), height.max(1))) }
    slip_app_covered(s, pixels: f32) { s.set_covered(pixels) }
    slip_app_settings_change(s, to: AppSettings) { s.set_settings(to.into()) }
    slip_app_touchpad(s, on: bool) { s.set_touchpad(on) }
    slip_app_zoom(s) { s.toggle_zoom() }
    slip_app_touch(s, p: i32, id: i64, x: f32, y: f32) { s.touch(phase(p), id, x, y) }
    slip_app_mouse(s, x: f32, y: f32) { s.mouse(x, y) }
    slip_app_button(s, button: i32, pressed: bool) { s.button(button, pressed) }
    slip_app_wheel(s, dx: i32, dy: i32) { s.wheel(dx, dy) }
    slip_app_key(s, usage: u32, pressed: bool) {
        if let Some(code) = keys::from_usb(usage) {
            s.key(code, pressed);
        }
    }
    slip_app_tap(s, code: u16) { s.tap(code) }
    slip_app_modifier(s, which: u32) -> u32 { s.modifier(which) }
    slip_app_text(s, text: *const c_char) -> u32 { s.text(&string(text)).chars().count() as u32 }
    slip_app_release_all(s) { s.release_all() }
    slip_app_copy_text(s, text: *const c_char) { s.copy_text(string(text)) }
    slip_app_copy_image(s, png: *const u8, size: usize) {
        if !png.is_null() && size > 0 {
            s.copy_image(std::slice::from_raw_parts(png, size).to_vec());
        }
    }
    slip_app_send_files(s, files: *const c_char) { s.send_files(string(files).lines().map(Into::into).collect()) }
    slip_app_cancel(s, id: i64) { s.cancel(id) }
    slip_app_microphone(s, on: bool) { s.set_microphone(on) }
    slip_app_stats(s, out: *mut c_char, size: usize) {
        let text = CString::new(s.stats()).unwrap_or_default();
        let bytes = text.as_bytes_with_nul();
        if !out.is_null() && bytes.len() <= size {
            std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len());
        }
    }
}

/// # Safety
/// `address` is a C string.
#[no_mangle]
pub unsafe extern "C" fn slip_app_forget(address: *const c_char) {
    Hosts::load().forget(&hosts::plain(&string(address)));
}

/// # Safety
/// Both are C strings.
#[no_mangle]
pub unsafe extern "C" fn slip_app_same_host(a: *const c_char, b: *const c_char) -> bool {
    hosts::host_of(&string(a)) == hosts::host_of(&string(b))
}
