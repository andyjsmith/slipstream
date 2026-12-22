//! Stands between Smithay and OpenGL. Smithay opens the library itself and asks for each function by name.

use std::{
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    sync::{
        atomic::{AtomicBool, AtomicPtr, Ordering::Relaxed},
        Mutex,
    },
    thread::sleep,
    time::{Duration, Instant},
};

type Find = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type Look = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type Choose = unsafe extern "C" fn(*mut c_void, *const c_int, *mut *mut c_void, c_int, *mut c_int) -> c_uint;
type Source = unsafe extern "C" fn(c_uint, c_int, *const *const c_char, *const c_int);

static FIND: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static CHOOSE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SOURCE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// # Safety
/// As in the system's library.
#[no_mangle]
pub unsafe extern "C" fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void {
    static LOOK: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let mut look = LOOK.load(Relaxed);
    if look.is_null() {
        // This one cannot be found by means of itself. It has had the same version since each kind of processor came along.
        let since = if cfg!(target_arch = "x86_64") { c"GLIBC_2.2.5" } else { c"GLIBC_2.17" };
        look = libc::dlvsym(libc::RTLD_NEXT, c"dlsym".as_ptr(), since.as_ptr());
        if look.is_null() {
            return look;
        }
        LOOK.store(look, Relaxed);
    }
    let theirs = std::mem::transmute::<*mut c_void, Look>(look)(library, name);
    if library == libc::RTLD_NEXT || library == libc::RTLD_DEFAULT { theirs } else { instead(name, theirs) }
}

unsafe fn instead(name: *const c_char, theirs: *mut c_void) -> *mut c_void {
    if theirs.is_null() || name.is_null() {
        return theirs;
    }
    let (keep, ours) = match CStr::from_ptr(name).to_bytes() {
        b"eglGetProcAddress" => (&FIND, find as *mut c_void),
        b"eglChooseConfig" => (&CHOOSE, choose as *mut c_void),
        b"glShaderSource" => (&SOURCE, source as *mut c_void),
        b"eglSwapBuffers" => (&SHOW, show as *mut c_void),
        b"eglSwapBuffersWithDamageEXT" | b"eglSwapBuffersWithDamageKHR" => (&SHOW_PARTS, show_parts as *mut c_void),
        b"glDrawArrays" => (&ARRAYS, arrays as *mut c_void),
        b"glDrawArraysInstanced" | b"glDrawArraysInstancedEXT" => (&INSTANCED, instanced as *mut c_void),
        b"glDrawElements" => (&ELEMENTS, elements as *mut c_void),
        b"glClear" => (&CLEAR, clear as *mut c_void),
        b"glBlitFramebuffer" => (&BLIT, blit as *mut c_void),
        _ => return theirs,
    };
    keep.store(theirs, Relaxed);
    ours
}

unsafe extern "C" fn find(name: *const c_char) -> *mut c_void {
    instead(name, std::mem::transmute::<*mut c_void, Find>(FIND.load(Relaxed))(name))
}

unsafe extern "C" fn choose(display: *mut c_void, wanted: *const c_int, configs: *mut *mut c_void, size: c_int, n: *mut c_int) -> c_uint {
    const NONE: c_int = 0x3038;
    const DEPTH_SIZE: c_int = 0x3025;
    const STENCIL_SIZE: c_int = 0x3026;
    let next = std::mem::transmute::<*mut c_void, Choose>(CHOOSE.load(Relaxed));
    let (mut list, mut at) = (vec![], wanted);
    while !at.is_null() && *at != NONE {
        // With 0 those without the buffer come first.
        list.extend([*at, if [DEPTH_SIZE, STENCIL_SIZE].contains(&*at) { 0 } else { *at.add(1) }]);
        at = at.add(2);
    }
    list.push(NONE);
    let done = next(display, list.as_ptr(), configs, size, n);
    if done != 0 && !n.is_null() && *n > 0 { done } else { next(display, wanted, configs, size, n) }
}

unsafe extern "C" fn source(shader: c_uint, n: c_int, parts: *const *const c_char, lengths: *const c_int) {
    let next = std::mem::transmute::<*mut c_void, Source>(SOURCE.load(Relaxed));
    let mut text = vec![];
    for i in 0..usize::try_from(n).unwrap_or(0) {
        let part = *parts.add(i);
        let length = if lengths.is_null() { -1 } else { *lengths.add(i) };
        match usize::try_from(length) {
            Ok(l) => text.extend_from_slice(std::slice::from_raw_parts(part.cast::<u8>(), l)),
            Err(_) => text.extend_from_slice(CStr::from_ptr(part).to_bytes()),
        }
    }
    match std::str::from_utf8(&text).ok().and_then(super::rewrite) {
        Some(new) => next(shader, 1, &new.as_ptr().cast(), &(new.len() as c_int)),
        None => next(shader, n, parts, lengths),
    }
}

/// Whether anything was drawn since the window was last brought up to date.
static DRAWN: AtomicBool = AtomicBool::new(true);

macro_rules! drawing {
    ($($keep:ident $ours:ident($($arg:ident: $kind:ty),*);)*) => {
        $(static $keep: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        unsafe extern "C" fn $ours($($arg: $kind),*) {
            DRAWN.store(true, Relaxed);
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($kind),*)>($keep.load(Relaxed))($($arg),*)
        })*
    };
}

drawing! {
    ARRAYS arrays(mode: c_uint, first: c_int, count: c_int);
    INSTANCED instanced(mode: c_uint, first: c_int, count: c_int, times: c_int);
    ELEMENTS elements(mode: c_uint, count: c_int, kind: c_uint, from: *const c_void);
    CLEAR clear(mask: c_uint);
    BLIT blit(a: c_int, b: c_int, c: c_int, d: c_int, e: c_int, f: c_int, g: c_int, h: c_int, mask: c_uint, filter: c_uint);
}

static SHOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SHOW_PARTS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// When something changed last, and when the last round ended.
static LAST: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);

unsafe extern "C" fn show_parts(display: *mut c_void, surface: *mut c_void, parts: *const c_int, n: c_int) -> c_uint {
    type Show = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_int, c_int) -> c_uint;
    DRAWN.store(false, Relaxed);
    let now = Instant::now();
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, now));
    std::mem::transmute::<*mut c_void, Show>(SHOW_PARTS.load(Relaxed))(display, surface, parts, n)
}

/// COSMIC draws into a window in an endless loop, and shows the whole of it every time, even when nothing in it changed.
/// That is 180 copies of the screen in a second, and what did change has to wait for them. Here it waits a moment instead.
unsafe extern "C" fn show(display: *mut c_void, surface: *mut c_void) -> c_uint {
    let now = Instant::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (changed, called) = last.unwrap_or((now, now));
    if DRAWN.swap(false, Relaxed) {
        *last = Some((now, now));
        return std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint>(SHOW.load(Relaxed))(display, surface);
    }
    let pause = Duration::from_millis(if now - changed < Duration::from_millis(250) { 2 } else { 8 });
    sleep(pause.saturating_sub(now - called));
    *last = Some((changed, Instant::now()));
    1
}

/// The programs the compositor starts are not to load this too.
extern "C" fn forget() {
    // SAFETY: runs before the program itself, so nothing else reads the environment.
    unsafe { libc::unsetenv(c"LD_PRELOAD".as_ptr()) };
}

#[used]
#[link_section = ".init_array"]
static FORGET: extern "C" fn() = forget;
