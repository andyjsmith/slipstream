//! Stands between KWin and OpenGL. KWin's helper, libepoxy, asks for each function by name.

use super::Pictures;
use std::{
    cell::RefCell,
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    sync::atomic::{AtomicPtr, Ordering::Relaxed},
};

type Find = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type Look = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;

thread_local!(static PICTURES: RefCell<Pictures> = RefCell::default());

fn pictures<T>(f: impl FnOnce(&mut Pictures) -> T) -> T {
    PICTURES.with(|p| f(&mut p.borrow_mut()))
}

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

static FIND: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

unsafe extern "C" fn find(name: *const c_char) -> *mut c_void {
    instead(name, std::mem::transmute::<*mut c_void, Find>(FIND.load(Relaxed))(name))
}

/// Functions of ours that look at the call first, and pass it on unless that says to leave it out.
macro_rules! between {
    ($($name:literal $keep:ident $ours:ident($($arg:ident: $kind:ty),*) $(-> $result:ty)?, $look:expr;)*) => {
        $(static $keep: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        #[allow(clippy::unused_unit)]
        unsafe extern "C" fn $ours($($arg: $kind),*) $(-> $result)? {
            let look: fn(&mut Pictures, $($kind),*) -> bool = $look;
            if pictures(|p| look(p, $($arg),*)) {
                return Default::default();
            }
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($kind),*) $(-> $result)?>($keep.load(Relaxed))($($arg),*)
        })*

        unsafe fn instead(name: *const c_char, theirs: *mut c_void) -> *mut c_void {
            if theirs.is_null() || name.is_null() {
                return theirs;
            }
            let (keep, ours) = match CStr::from_ptr(name).to_bytes() {
                b"eglGetProcAddress" => (&FIND, find as *mut c_void),
                $($name => (&$keep, $ours as *mut c_void),)*
                _ => return theirs,
            };
            keep.store(theirs, Relaxed);
            ours
        }
    };
}

const READ_FRAMEBUFFER: c_uint = 0x8CA8;

between! {
    b"eglMakeCurrent" CURRENT current(display: *mut c_void, draw: *mut c_void, read: *mut c_void, context: *mut c_void) -> c_uint,
        |p, _, _, _, context| { p.use_context(context as usize); false };
    b"glBindTexture" TEXTURE texture(target: c_uint, texture: c_uint), |p, _, t| { p.bind(t); false };
    b"glEGLImageTargetTexture2DOES" IMAGE image(target: c_uint, image: *mut c_void), |p, _, _| { p.passable(); false };
    b"glFramebufferTexture2D" ATTACH attach(target: c_uint, place: c_uint, kind: c_uint, texture: c_uint, level: c_int),
        |p, _, _, _, t, _| { p.attach(t); false };
    b"glBindFramebuffer" INTO into(target: c_uint, picture: c_uint), |p, target, picture| {
        // Reading only
        if target == READ_FRAMEBUFFER {
            p.check(|s, k, _| *k == (s.context, picture));
        } else {
            p.draw_into(picture);
        }
        false
    };
    b"glDeleteTextures" DELETE delete(n: c_int, textures: *const c_uint), |p, n, textures| {
        for i in 0..n.max(0) as usize {
            // SAFETY: KWin says how many there are.
            p.passable.remove(unsafe { &*textures.add(i) });
        }
        false
    };
    b"glDeleteFramebuffers" DROP remove(n: c_int, all: *const c_uint), |p, n, all| {
        for i in 0..n.max(0) as usize {
            // SAFETY: as above.
            p.known.remove(&(p.context, unsafe { *all.add(i) }));
        }
        false
    };
    b"glFinish" FINISH finish(), |p| { p.finish(); false };
    b"glReadPixels" READ read(x: c_int, y: c_int, w: c_int, h: c_int, format: c_uint, kind: c_uint, to: *mut c_void),
        |p, _, _, _, _, _, _, _| { p.read(); false };
    b"glReadnPixels" READ_N read_n(x: c_int, y: c_int, w: c_int, h: c_int, format: c_uint, kind: c_uint, size: c_int, to: *mut c_void),
        |p, _, _, _, _, _, _, _, _| { p.read(); false };
    b"glGetTexImage" GET get(target: c_uint, level: c_int, format: c_uint, kind: c_uint, to: *mut c_void),
        |p, _, _, _, _, _| { p.shared = true; false };
    b"glDrawArrays" ARRAYS arrays(mode: c_uint, first: c_int, count: c_int), |p, _, _, _| p.skip();
    b"glDrawElements" ELEMENTS elements(mode: c_uint, count: c_int, kind: c_uint, from: *const c_void), |p, _, _, _, _| p.skip();
    b"glClear" CLEAR clear(mask: c_uint), |p, _| p.skip();
}

/// The programs KWin starts are not to load this too.
extern "C" fn forget() {
    // SAFETY: runs before the program itself, so nothing else reads the environment.
    unsafe { libc::unsetenv(c"LD_PRELOAD".as_ptr()) };
}

#[used]
#[link_section = ".init_array"]
static FORGET: extern "C" fn() = forget;
