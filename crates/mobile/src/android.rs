//! The native half of `io.github.andyjsmith.slipstream.Core`.
//!
//! A session is a number there: the address of an [`Arc`]ed one, which `stop` takes back.

use crate::{phase, screen, session::{News, Options, Session}, settings};
use jni::{
    objects::{GlobalRef, JByteArray, JClass, JObject, JObjectArray, JString, JValue},
    sys::{jboolean, jfloat, jint, jlong, jstring},
    JNIEnv, JavaVM,
};
use slip_client::{hosts::{self, Hosts}, link::Target};
use std::{ffi::c_void, ptr::NonNull, sync::{Arc, Mutex}};
use wgpu::rwh::{AndroidDisplayHandle, AndroidNdkWindowHandle};

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_fromSurface(env: *mut c_void, surface: *mut c_void) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
}
#[link(name = "log")]
extern "C" {
    fn __android_log_write(priority: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
}

struct Handle {
    session: Mutex<Option<Session>>,
    /// The window in use, which is counted.
    window: Mutex<Option<NonNull<c_void>>>,
}
// SAFETY: a native window may be used from every thread.
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}

fn string(env: &mut JNIEnv, s: &JString) -> String {
    if s.is_null() { String::new() } else { env.get_string(s).map(Into::into).unwrap_or_default() }
}

/// Runs `f` with the session, unless it is over.
fn with<T: Default>(handle: jlong, f: impl FnOnce(&Session) -> T) -> T {
    if handle == 0 {
        return T::default();
    }
    // SAFETY: the number came from `start`, and the app does not use it after `stop`.
    let h = unsafe { &*(handle as *const Handle) };
    h.session.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(f).unwrap_or_default()
}

fn tell(vm: &JavaVM, listener: &GlobalRef, n: &News) -> jni::errors::Result<()> {
    let mut env = vm.attach_current_thread_as_daemon()?;
    env.with_local_frame(8, |env| {
        let (text, detail) = (env.new_string(&n.text)?, env.new_string(&n.detail)?);
        let data = env.byte_array_from_slice(&n.data)?;
        let r = env.call_method(
            listener, "onNews", "(IZJLjava/lang/String;Ljava/lang/String;[B)V",
            &[JValue::Int(n.kind), JValue::Bool(n.flag.into()), JValue::Long(n.number), (&text).into(), (&detail).into(), (&data).into()],
        );
        if r.is_err() {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        r.map(drop)
    })
}

/// What is printed goes to the system's log.
fn log_output() {
    let mut ends = [0; 2];
    // SAFETY: plain system calls on descriptors made right here.
    let reader = unsafe {
        if libc::pipe(ends.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(ends[1], 1);
        libc::dup2(ends[1], 2);
        <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(ends[0])
    };
    let _ = std::thread::Builder::new().name("slip log".into()).spawn(move || {
        for line in std::io::BufRead::lines(std::io::BufReader::new(reader)).map_while(Result::ok) {
            if let Ok(text) = std::ffi::CString::new(line) {
                // SAFETY: two C strings. 4 is for information.
                unsafe { __android_log_write(4, c"slipstream".as_ptr(), text.as_ptr()) };
            }
        }
    });
}

/// Once, before anything else.
#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_init(mut env: JNIEnv, _: JClass, context: JObject, files: JString, cache: JString) {
    log_output();
    let (files, cache) = (string(&mut env, &files), string(&mut env, &cache));
    std::env::set_var("XDG_CONFIG_HOME", files);
    std::env::set_var("XDG_CACHE_HOME", &cache);
    std::env::set_var("TMPDIR", cache);
    // Sound looks for these.
    if let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(context)) {
        // SAFETY: both stay for as long as the program runs.
        unsafe { ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast()) };
        std::mem::forget(context);
    }
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_start(
    mut env: JNIEnv, _: JClass, listener: JObject, address: JString, user: JString, password: JString, width: jint, height: jint, scale: jint,
    density: jfloat, touchpad: jboolean, clipboard: jboolean, fps: jint, quality: jint, mbps: jint, mode: jint, sound: jboolean, fit: jint,
) -> jlong {
    let target = Target { address: string(&mut env, &address), user: string(&mut env, &user), password: string(&mut env, &password), remember: true, ..Default::default() };
    let made = || -> anyhow::Result<Session> {
        let (vm, listener) = (env.get_java_vm()?, env.new_global_ref(listener)?);
        let emit = Arc::new(move |n: News| {
            if let Err(e) = tell(&vm, &listener, &n) {
                eprintln!("the app did not take the news: {e}");
            }
        });
        let options = Options {
            target, settings: settings(fps, quality, mbps, mode, sound != 0, fit), screen: screen(width, height, scale), clipboard: clipboard != 0,
            touchpad: touchpad != 0, density,
        };
        Session::start(options, emit)
    };
    match made() {
        Ok(s) => Box::into_raw(Box::new(Handle { session: Mutex::new(Some(s)), window: Mutex::default() })) as jlong,
        Err(e) => {
            eprintln!("cannot start: {e:#}");
            0
        }
    }
}

/// Blocks for a moment. The number means nothing after this.
#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_stop(_: JNIEnv, _: JClass, handle: jlong) {
    if handle == 0 {
        return;
    }
    // SAFETY: made by `start`, and the app calls this once.
    let h = unsafe { Box::from_raw(handle as *mut Handle) };
    let Handle { session, window } = *h;
    if let Some(s) = session.into_inner().unwrap_or_else(|e| e.into_inner()) {
        s.close();
    }
    if let Some(w) = window.into_inner().unwrap_or_else(|e| e.into_inner()) {
        // SAFETY: nobody draws there any longer.
        unsafe { ANativeWindow_release(w.as_ptr()) };
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_surface(env: JNIEnv, _: JClass, handle: jlong, surface: JObject, width: jint, height: jint) {
    if handle == 0 {
        return;
    }
    // SAFETY: the number came from `start`.
    let h = unsafe { &*(handle as *const Handle) };
    // SAFETY: a surface that Java holds during this call. The result is counted until it is released.
    let new = if surface.is_null() { None } else { NonNull::new(unsafe { ANativeWindow_fromSurface(env.get_raw().cast(), surface.as_raw().cast()) }) };
    let target = new.map(|w| wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(AndroidDisplayHandle::new().into()), raw_window_handle: AndroidNdkWindowHandle::new(w).into(),
    });
    let size = (width.max(1) as u32, height.max(1) as u32);
    // SAFETY: the old window is released only after this.
    with(handle, |s| unsafe { s.set_window(target, size) });
    let old = std::mem::replace(&mut *h.window.lock().unwrap_or_else(|e| e.into_inner()), new);
    if let Some(w) = old {
        // SAFETY: replaced above.
        unsafe { ANativeWindow_release(w.as_ptr()) };
    }
}

/// Simple calls: name, arguments, and what to do.
macro_rules! calls {
    ($($name:ident($env:ident, $s:ident $(, $arg:ident: $kind:ty)*) $body:block)*) => {$(
        #[no_mangle]
        #[allow(unused_mut, unused_variables)]
        pub extern "system" fn $name(mut $env: JNIEnv, _: JClass, handle: jlong $(, $arg: $kind)*) {
            with(handle, |$s| $body);
        }
    )*};
}

calls! {
    Java_io_github_andyjsmith_slipstream_Core_resize(env, s, w: jint, h: jint) { s.resize((w.max(1) as u32, h.max(1) as u32)) }
    Java_io_github_andyjsmith_slipstream_Core_covered(env, s, pixels: jfloat) { s.set_covered(pixels) }
    Java_io_github_andyjsmith_slipstream_Core_trust(env, s) { s.trust() }
    Java_io_github_andyjsmith_slipstream_Core_again(env, s) { s.again() }
    Java_io_github_andyjsmith_slipstream_Core_login(env, s, user: JString, password: JString) {
        let (u, p) = (string(&mut env, &user), string(&mut env, &password));
        s.login(u, p)
    }
    Java_io_github_andyjsmith_slipstream_Core_touchpad(env, s, on: jboolean) { s.set_touchpad(on != 0) }
    Java_io_github_andyjsmith_slipstream_Core_zoom(env, s) { s.toggle_zoom() }
    Java_io_github_andyjsmith_slipstream_Core_touch(env, s, p: jint, id: jint, x: jfloat, y: jfloat) { s.touch(phase(p), id.into(), x, y) }
    Java_io_github_andyjsmith_slipstream_Core_mouse(env, s, x: jfloat, y: jfloat) { s.mouse(x, y) }
    Java_io_github_andyjsmith_slipstream_Core_button(env, s, button: jint, pressed: jboolean) { s.button(button, pressed != 0) }
    Java_io_github_andyjsmith_slipstream_Core_wheel(env, s, dx: jint, dy: jint) { s.wheel(dx, dy) }
    Java_io_github_andyjsmith_slipstream_Core_key(env, s, code: jint, pressed: jboolean) { s.key(code as u16, pressed != 0) }
    Java_io_github_andyjsmith_slipstream_Core_tap(env, s, code: jint) { s.tap(code as u16) }
    Java_io_github_andyjsmith_slipstream_Core_releaseAll(env, s) { s.release_all() }
    Java_io_github_andyjsmith_slipstream_Core_copyText(env, s, text: JString) { s.copy_text(string(&mut env, &text)) }
    Java_io_github_andyjsmith_slipstream_Core_copyImage(env, s, png: JByteArray) { s.copy_image(env.convert_byte_array(&png).unwrap_or_default()) }
    Java_io_github_andyjsmith_slipstream_Core_sendFiles(env, s, files: JObjectArray) {
        let n = env.get_array_length(&files).unwrap_or(0);
        let mut all = vec![];
        for i in 0..n {
            if let Ok(f) = env.get_object_array_element(&files, i) {
                all.push(string(&mut env, &f.into()).into());
            }
        }
        s.send_files(all)
    }
    Java_io_github_andyjsmith_slipstream_Core_cancel(env, s, id: jlong) { s.cancel(id) }
    Java_io_github_andyjsmith_slipstream_Core_microphone(env, s, on: jboolean) { s.set_microphone(on != 0) }
    Java_io_github_andyjsmith_slipstream_Core_settings(env, s, fps: jint, quality: jint, mbps: jint, mode: jint, sound: jboolean, fit: jint) {
        s.set_settings(settings(fps, quality, mbps, mode, sound != 0, fit))
    }
    Java_io_github_andyjsmith_slipstream_Core_screen(env, s, w: jint, h: jint, scale: jint) {
        if let Some(m) = screen(w, h, scale) {
            s.set_screen(m);
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_modifier(_: JNIEnv, _: JClass, handle: jlong, which: jint) -> jint {
    with(handle, |s| s.modifier(which as u32)) as jint
}

#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_text(mut env: JNIEnv, _: JClass, handle: jlong, text: JString) -> jstring {
    let t = string(&mut env, &text);
    let left = with(handle, |s| s.text(&t));
    env.new_string(left).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_stats(env: JNIEnv, _: JClass, handle: jlong) -> jstring {
    env.new_string(with(handle, Session::stats)).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Forgets how to recognize a host.
#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_forget(mut env: JNIEnv, _: JClass, address: JString) {
    let a = string(&mut env, &address);
    Hosts::load().forget(&hosts::plain(&a));
}

/// The part of an address that shares one identity and one list of accounts.
#[no_mangle]
pub extern "system" fn Java_io_github_andyjsmith_slipstream_Core_hostOf(mut env: JNIEnv, _: JClass, address: JString) -> jstring {
    let a = string(&mut env, &address);
    env.new_string(hosts::host_of(&a)).map_or(std::ptr::null_mut(), |s| s.into_raw())
}
