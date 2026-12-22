//! Keeps GNOME from drawing everything twice while it shares its screen.
//!
//! For each picture that goes into plain memory, GNOME makes a new surface as large as the screen, draws the whole desktop
//! on it once more, reads that and throws it away. For graphics cards it copies the finished screen instead. That is all
//! that is needed here too: the host asks for a picture without the pointer, and GNOME then keeps it out of its own screen.

use crate::muffin::muffin;
use std::ffi::{c_int, c_void};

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

/// Since GNOME 50 a colour space comes before the flags, and is left out for recordings. Older versions have the flags in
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
            return false;
        }
        let width = next!(c"cogl_framebuffer_get_width", fn(*mut c_void) -> c_int)(screen);
        let height = next!(c"cogl_framebuffer_get_height", fn(*mut c_void) -> c_int)(screen);
        // A turned screen has them the other way round.
        if (width, height) != ((area.width as f32 * scale).round() as c_int, (area.height as f32 * scale).round() as c_int) {
            return false;
        }
        let context = next!(c"cogl_framebuffer_get_context", fn(*mut c_void) -> *mut c_void)(screen);
        let bitmap = next!(c"cogl_bitmap_new_for_data", fn(*mut c_void, c_int, c_int, c_int, c_int, *mut u8) -> *mut c_void)(
            context, width, height, format, stride, data,
        );
        if bitmap.is_null() {
            return false;
        }
        // COGL_READ_PIXELS_COLOR_BUFFER
        let read = next!(c"cogl_framebuffer_read_pixels_into_bitmap", fn(*mut c_void, c_int, c_int, c_int, *mut c_void) -> c_int);
        let done = read(screen, 0, 0, 1, bitmap) != 0;
        next!(c"g_object_unref", fn(*mut c_void))(bitmap);
        return done;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::recording;

    #[test]
    fn tells_versions_apart() {
        let error = 0x7ffd_1234_5678;
        assert!(recording(5, error));
        assert!(recording(0, 5));
        // With the pointer, with a colour space of its own, and a screenshot.
        assert!(!recording(6, error) && !recording(0, 6));
        assert!(!recording(0x5555_0000_1230, 5));
        assert!(!recording(0, 0));
    }
}
