//! Keeps GNOME from drawing everything twice while it shares its screen.
//!
//! For each picture that goes into plain memory, GNOME makes a new surface as large as the screen, draws the whole desktop
//! on it once more, reads that and throws it away. For graphics cards it copies the finished screen instead. That is all
//! that is needed here too: the host asks for a picture without the pointer, and GNOME then keeps it out of its own screen.

use crate::muffin::muffin;
use std::{cell::Cell, ffi::{c_int, c_void}, ptr::null_mut};

#[repr(C)]
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Rectangle {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

/// The start of a GList.
#[repr(C)]
struct List {
    data: *mut c_void,
    next: *mut List,
}

/// CLUTTER_PAINT_FLAG_NO_CURSORS and CLUTTER_PAINT_FLAG_CLEAR
const RECORDING: u32 = 1 | 4;

/// Since GNOME 50 a color space comes before the flags, and is left out for recordings. Older versions have the flags in
/// its place, and after them the pointer for errors.
fn recording(sixth: usize, seventh: usize) -> bool {
    sixth as u32 == RECORDING || (sixth == 0 && seventh as u32 == RECORDING)
}

/// # Safety
/// As in Clutter. The last argument does not exist in older versions, which then do not look at it either.
#[no_mangle]
pub unsafe extern "C" fn clutter_stage_paint_to_buffer(
    stage: *mut c_void, area: *const Rectangle, scale: f32, data: *mut u8, stride: c_int, format: c_int, sixth: usize, seventh: usize, eighth: usize,
) -> c_int {
    if recording(sixth, seventh) && !muffin() && !area.is_null() && copy(stage, *area, scale, data, stride, format) {
        return 1;
    }
    next!(c"clutter_stage_paint_to_buffer", fn(*mut c_void, *const Rectangle, f32, *mut u8, c_int, c_int, usize, usize, usize) -> c_int)(
        stage, area, scale, data, stride, format, sixth, seventh, eighth,
    )
}

/// Copies a finished screen, if there is one that covers exactly this area.
unsafe fn copy(stage: *mut c_void, area: Rectangle, scale: f32, data: *mut u8, stride: c_int, format: c_int) -> bool {
    let Some(screen) = finished(stage, area, scale) else { return false };
    let width = next!(c"cogl_framebuffer_get_width", fn(*mut c_void) -> c_int)(screen);
    let height = next!(c"cogl_framebuffer_get_height", fn(*mut c_void) -> c_int)(screen);
    let context = next!(c"cogl_framebuffer_get_context", fn(*mut c_void) -> *mut c_void)(screen);
    let bitmap = next!(c"cogl_bitmap_new_for_data", fn(*mut c_void, c_int, c_int, c_int, c_int, *mut u8) -> *mut c_void)(
        context, width, height, format, stride, data,
    );
    if bitmap.is_null() {
        return false;
    }
    let done = cogl_framebuffer_read_pixels_into_bitmap(screen, 0, 0, COLORS, bitmap) != 0;
    next!(c"g_object_unref", fn(*mut c_void))(bitmap);
    done
}

/// What a screen that covers exactly this area is drawn on.
unsafe fn finished(stage: *mut c_void, area: Rectangle, scale: f32) -> Option<*mut c_void> {
    let mut views = next!(c"clutter_stage_peek_stage_views", fn(*mut c_void) -> *mut List)(stage);
    while let Some(view) = views.as_ref() {
        views = view.next;
        let mut layout = Rectangle::default();
        next!(c"clutter_stage_view_get_layout", fn(*mut c_void, *mut Rectangle))(view.data, &mut layout);
        if layout != area || next!(c"clutter_stage_view_get_scale", fn(*mut c_void) -> f32)(view.data) != scale {
            continue;
        }
        let screen = next!(c"clutter_stage_view_get_framebuffer", fn(*mut c_void) -> *mut c_void)(view.data);
        if screen.is_null() {
            return None;
        }
        let width = next!(c"cogl_framebuffer_get_width", fn(*mut c_void) -> c_int)(screen);
        let height = next!(c"cogl_framebuffer_get_height", fn(*mut c_void) -> c_int)(screen);
        // A turned screen has them the other way round.
        let same = (width, height) == ((area.width as f32 * scale).round() as c_int, (area.height as f32 * scale).round() as c_int);
        return same.then_some(screen);
    }
    None
}

/// COGL_READ_PIXELS_COLOR_BUFFER
const COLORS: c_int = 1;

thread_local! {
    /// A surface that was left empty, and the screen that has what belongs on it.
    static LEFT_OUT: Cell<(*mut c_void, *mut c_void)> = const { Cell::new((null_mut(), null_mut())) };
}

/// Since 50.7, GNOME keeps the surface, and draws on it and reads it itself. Only for that it neither clears the surface
/// before nor gives a color space.
///
/// # Safety
/// As in Clutter. Before GNOME 50 the flags are where the color space is now, and are never 0 for recordings.
#[no_mangle]
pub unsafe extern "C" fn clutter_stage_paint_to_framebuffer(
    stage: *mut c_void, surface: *mut c_void, area: *const Rectangle, scale: f32, colors: usize, flags: usize,
) {
    LEFT_OUT.set((null_mut(), null_mut()));
    if to_be_read(colors, flags) && !muffin() && !area.is_null() {
        if let Some(screen) = finished(stage, *area, scale) {
            return LEFT_OUT.set((surface, screen));
        }
    }
    next!(c"clutter_stage_paint_to_framebuffer", fn(*mut c_void, *mut c_void, *const Rectangle, f32, usize, usize))(stage, surface, area, scale, colors, flags)
}

fn to_be_read(colors: usize, flags: usize) -> bool {
    // CLUTTER_PAINT_FLAG_NO_CURSORS alone
    colors == 0 && flags as u32 == 1
}

/// # Safety
/// As in Cogl.
#[no_mangle]
pub unsafe extern "C" fn cogl_framebuffer_read_pixels_into_bitmap(surface: *mut c_void, x: c_int, y: c_int, what: c_int, bitmap: *mut c_void) -> c_int {
    let (left_out, screen) = LEFT_OUT.replace((null_mut(), null_mut()));
    let from = if !surface.is_null() && surface == left_out { screen } else { surface };
    next!(c"cogl_framebuffer_read_pixels_into_bitmap", fn(*mut c_void, c_int, c_int, c_int, *mut c_void) -> c_int)(from, x, y, what, bitmap)
}

#[cfg(test)]
mod tests {
    use super::{recording, to_be_read};

    #[test]
    fn tells_versions_apart() {
        let error = 0x7ffd_1234_5678;
        assert!(recording(5, error));
        assert!(recording(0, 5));
        // With the pointer, with a color space of its own, and a screenshot.
        assert!(!recording(6, error) && !recording(0, 6));
        assert!(!recording(0x5555_0000_1230, 5));
        assert!(!recording(0, 0));
        // GNOME 50.7, with the pointer, a graphics card's surface, and an older version, whose sixth argument is anything.
        assert!(to_be_read(0, 1));
        assert!(!to_be_read(0, 2) && !to_be_read(0, 5) && !to_be_read(5, 1));
    }
}
