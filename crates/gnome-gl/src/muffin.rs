//! Keeps Cinnamon from drawing what nobody can see.
//!
//! Its window manager, Muffin, works out from top to bottom which parts are hidden by opaque windows, and leaves them out.
//! A graphics card hardly notices where that goes wrong, but a processor does, since each layer is as large as the screen:
//!
//! - The wallpaper and the desktop are a group of their own inside the group of all windows. When that inner group is drawn
//!   it works everything out again for itself alone, and knows nothing of the windows above it. Where there is no area to
//!   redraw a group leaves out this step, and what the outer group found stays as it was. So the inner one is told that.
//! - The wallpaper has a function for leaving out what is hidden, but nothing calls it. Here it is cut to what the outer
//!   group left over. There are also two of them, one on top of the other, for changing from one to the next.
//! - The opaque parts of windows are blended with what is below all the same.

use std::{
    cell::Cell,
    ffi::{c_char, c_int, c_void, CStr},
    ptr::null_mut,
};

macro_rules! next {
    ($name:literal, fn($($arg:ty),*) $(-> $ret:ty)?) => {{
        static NEXT: std::sync::atomic::AtomicPtr<std::ffi::c_void> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
        let mut p = NEXT.load(std::sync::atomic::Ordering::Relaxed);
        if p.is_null() {
            p = libc::dlsym(libc::RTLD_NEXT, $name.as_ptr());
            // Whoever calls the one here has loaded the one it stands for.
            assert!(!p.is_null(), "no {:?}", $name);
            NEXT.store(p, std::sync::atomic::Ordering::Relaxed);
        }
        // SAFETY: the function of this name has this form.
        std::mem::transmute::<*mut std::ffi::c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p)
    }};
}

type Actor = *mut c_void;
type Region = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct Rectangle {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

#[derive(Clone, Copy)]
struct Now {
    /// The group of windows that was just asked about its stage. It asks this right before it asks for the area to redraw.
    asked: Actor,
    /// The wallpaper that was just asked how opaque it is to be drawn. It asks this right before it draws.
    drawn: Actor,
    /// The outer group is about to copy the area to redraw.
    starts: bool,
    /// That copy, from which it then takes away what is hidden.
    working: Region,
    /// What was left of it: the visible part of the wallpaper.
    left: Region,
}

thread_local! {
    static NOW: Cell<Now> = const { Cell::new(Now { asked: null_mut(), drawn: null_mut(), starts: false, working: null_mut(), left: null_mut() }) };
}

fn now<R>(f: impl FnOnce(&mut Now) -> R) -> Option<R> {
    NOW.try_with(|n| {
        let mut v = n.get();
        let r = f(&mut v);
        n.set(v);
        r
    })
    .ok()
}

/// GNOME has functions of the same names, but none of these troubles.
pub(crate) fn muffin() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: only looks for a name.
    *KNOWN.get_or_init(|| unsafe { !libc::dlsym(libc::RTLD_DEFAULT, c"meta_get_x11_background_actor_for_display".as_ptr()).is_null() })
}

/// # Safety
/// As in Clutter: `actor` is one of its actors.
#[no_mangle]
pub unsafe extern "C" fn clutter_actor_get_stage(actor: Actor) -> Actor {
    // Only what is of interest is remembered, and only until the next question: the actor may be gone later.
    let group = muffin() && is(actor, c"MetaWindowGroup");
    now(|n| n.asked = if group { actor } else { null_mut() });
    next!(c"clutter_actor_get_stage", fn(Actor) -> Actor)(actor)
}

/// # Safety
/// As in Clutter: `context` is the one of the drawing under way.
#[no_mangle]
pub unsafe extern "C" fn clutter_paint_context_get_redraw_clip(context: *mut c_void) -> Region {
    let clip = next!(c"clutter_paint_context_get_redraw_clip", fn(*mut c_void) -> Region)(context);
    let asked = now(|n| std::mem::replace(&mut n.asked, null_mut())).unwrap_or(null_mut());
    if asked.is_null() {
        return clip;
    }
    let copy = is_copy(asked);
    if !copy && is(parent(asked), c"MetaWindowGroup") {
        return null_mut();
    }
    let old = now(|n| {
        n.starts = !copy && !clip.is_null();
        n.working = null_mut();
        std::mem::replace(&mut n.left, null_mut())
    });
    if let Some(old) = old.filter(|o| !o.is_null()) {
        cairo_region_destroy(old);
    }
    clip
}

/// # Safety
/// As in cairo: `region` is one of its regions.
#[no_mangle]
pub unsafe extern "C" fn cairo_region_copy(region: Region) -> Region {
    let copy = next!(c"cairo_region_copy", fn(Region) -> Region)(region);
    now(|n| {
        if std::mem::take(&mut n.starts) {
            n.working = copy;
        }
    });
    copy
}

/// # Safety
/// As in cairo: `region` is one of its regions, or null.
#[no_mangle]
pub unsafe extern "C" fn cairo_region_destroy(region: Region) {
    let done = now(|n| !region.is_null() && n.working == region && { n.working = null_mut(); true });
    if done == Some(true) {
        // Instead of being thrown away it is kept until the next time.
        now(|n| n.left = region);
        return;
    }
    next!(c"cairo_region_destroy", fn(Region))(region)
}

/// # Safety
/// As in Clutter: `actor` is one of its actors.
#[no_mangle]
pub unsafe extern "C" fn clutter_actor_get_paint_opacity(actor: Actor) -> u8 {
    let wallpaper = muffin() && wallpaper(actor);
    now(|n| n.drawn = if wallpaper { actor } else { null_mut() });
    opacity(actor)
}

/// # Safety
/// As in Cogl.
#[no_mangle]
pub unsafe extern "C" fn cogl_framebuffer_draw_textured_rectangle(
    framebuffer: *mut c_void, pipeline: *mut c_void, x1: f32, y1: f32, x2: f32, y2: f32, s1: f32, t1: f32, s2: f32, t2: f32,
) {
    let draw = next!(c"cogl_framebuffer_draw_textured_rectangle", fn(*mut c_void, *mut c_void, f32, f32, f32, f32, f32, f32, f32, f32));
    let (actor, left) = now(|n| (std::mem::replace(&mut n.drawn, null_mut()), n.left)).unwrap_or((null_mut(), null_mut()));
    if actor.is_null() {
        return draw(framebuffer, pipeline, x1, y1, x2, y2, s1, t1, s2, t2);
    }
    let above = next!(c"clutter_actor_get_next_sibling", fn(Actor) -> Actor)(actor);
    let visible = next!(c"clutter_actor_is_visible", fn(Actor) -> c_int);
    if !above.is_null() && is(above, c"MetaX11Background") && visible(above) != 0 && opacity(above) == 255 {
        return;
    }
    if left.is_null() || x2 <= x1 || y2 <= y1 {
        return draw(framebuffer, pipeline, x1, y1, x2, y2, s1, t1, s2, t2);
    }
    for i in 0..next!(c"cairo_region_num_rectangles", fn(Region) -> c_int)(left) {
        let mut r = Rectangle::default();
        next!(c"cairo_region_get_rectangle", fn(Region, c_int, *mut Rectangle))(left, i, &mut r);
        let whole = [x1, y1, x2, y2, s1, t1, s2, t2];
        if let Some([x1, y1, x2, y2, s1, t1, s2, t2]) = part(whole, [r.x, r.y, r.x + r.width, r.y + r.height].map(|v| v as f32)) {
            draw(framebuffer, pipeline, x1, y1, x2, y2, s1, t1, s2, t2);
        }
    }
}

/// The part of a picture inside an area: where it goes and where it comes from.
fn part([x1, y1, x2, y2, s1, t1, s2, t2]: [f32; 8], [left, top, right, bottom]: [f32; 4]) -> Option<[f32; 8]> {
    let (a, b) = (x1.max(left), x2.min(right));
    let (c, d) = (y1.max(top), y2.min(bottom));
    let s = |x: f32| s1 + (x - x1) / (x2 - x1) * (s2 - s1);
    let t = |y: f32| t1 + (y - y1) / (y2 - y1) * (t2 - t1);
    (a < b && c < d).then(|| [a, c, b, d, s(a), t(c), s(b), t(d)])
}

/// Muffin has one place that replaces the colour by the picture's own: where it draws the opaque parts of windows.
///
/// # Safety
/// As in Cogl.
#[no_mangle]
pub unsafe extern "C" fn cogl_pipeline_set_layer_combine(pipeline: *mut c_void, layer: c_int, how: *const c_char, error: *mut c_void) -> c_int {
    let done = next!(c"cogl_pipeline_set_layer_combine", fn(*mut c_void, c_int, *const c_char, *mut c_void) -> c_int)(pipeline, layer, how, error);
    if done != 0 && layer == 0 && !how.is_null() && CStr::from_ptr(how) == c"RGBA = REPLACE (TEXTURE)" && muffin() {
        let blend = next!(c"cogl_pipeline_set_blend", fn(*mut c_void, *const c_char, *mut c_void) -> c_int);
        blend(pipeline, c"RGBA = ADD (SRC_COLOR, 0)".as_ptr(), null_mut());
        // The mask, which opaque parts do not have.
        next!(c"cogl_pipeline_remove_layer", fn(*mut c_void, c_int))(pipeline, 1);
    }
    done
}

/// The real wallpaper behind the windows, not a small one in an overview.
unsafe fn wallpaper(actor: Actor) -> bool {
    is(actor, c"MetaX11Background") && is(parent(actor), c"MetaX11BackgroundActor") && is(parent(parent(actor)), c"MetaWindowGroup") && !is_copy(actor)
}

unsafe fn opacity(actor: Actor) -> u8 {
    next!(c"clutter_actor_get_paint_opacity", fn(Actor) -> u8)(actor)
}

unsafe fn parent(actor: Actor) -> Actor {
    next!(c"clutter_actor_get_parent", fn(Actor) -> Actor)(actor)
}

unsafe fn is_copy(actor: Actor) -> bool {
    next!(c"clutter_actor_is_in_clone_paint", fn(Actor) -> c_int)(actor) != 0
}

unsafe fn is(actor: Actor, class: &CStr) -> bool {
    if actor.is_null() {
        return false;
    }
    let name = next!(c"g_type_name_from_instance", fn(Actor) -> *const c_char)(actor);
    !name.is_null() && CStr::from_ptr(name) == class
}

#[cfg(test)]
mod tests {
    #[test]
    fn part_of_a_wallpaper() {
        let whole = [0.0, 0.0, 200.0, 100.0, 0.0, 0.0, 1.0, 0.5];
        assert_eq!(super::part(whole, [50.0, 20.0, 100.0, 500.0]), Some([50.0, 20.0, 100.0, 100.0, 0.25, 0.1, 0.5, 0.5]));
        assert_eq!(super::part(whole, [200.0, 0.0, 300.0, 100.0]), None);
    }
}
