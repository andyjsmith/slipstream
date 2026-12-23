//! Pure helpers: fitting the remote picture into the window.

use slip_proto::{scaled_places, ScreenMode};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Largest centered area with the picture's shape. A picture that nearly fills the window is shown
/// pixel for pixel instead, because stretching it by a few pixels would only blur it.
pub fn fit(window: (i32, i32), picture: (i32, i32)) -> Area {
    let ((ww, wh), (pw, ph)) = (window, picture);
    if (0..16).contains(&(ww - pw)) && (0..16).contains(&(wh - ph)) {
        return Area { x: (ww - pw) / 2, y: (wh - ph) / 2, w: pw, h: ph };
    }
    let (w, h) = if i64::from(ww) * i64::from(ph) > i64::from(wh) * i64::from(pw) {
        ((i64::from(wh) * i64::from(pw) / i64::from(ph)) as i32, wh)
    } else {
        (ww, (i64::from(ww) * i64::from(ph) / i64::from(pw)) as i32)
    };
    Area { x: (ww - w) / 2, y: (wh - h) / 2, w: w.max(1), h: h.max(1) }
}

/// The same with some rows at the top of the window kept free.
pub fn fit_below(top: i32, window: (i32, i32), picture: (i32, i32)) -> Area {
    let a = fit((window.0, (window.1 - top).max(1)), picture);
    Area { y: a.y + top, ..a }
}

/// The desktop size to ask for so that it fills this window. Some screens only take widths in steps of 8.
pub fn desktop_size((w, h): (u32, u32)) -> (u32, u32) {
    ((w & !7).max(320), (h & !1).max(200))
}

/// Window position to protocol position, held at the edges.
pub fn to_remote(a: Area, x: i32, y: i32) -> (u16, u16) {
    let c = |v: i32, len: i32| (i64::from(v.clamp(0, len - 1)) * 65535 / i64::from((len - 1).max(1))) as u16;
    (c(x - a.x, a.w), c(y - a.y, a.h))
}

/// What a display is called in the settings. It is the same one as long as its place and size are.
pub fn name(d: &Area) -> String {
    format!("{},{},{}x{}", d.x, d.y, d.w, d.h)
}

/// Which displays full screen covers, at most this many. The first is for the main window, which stays `here` if it may.
pub fn chosen(displays: &[Area], skip: &[String], here: usize, most: usize) -> Vec<usize> {
    let mut all: Vec<usize> = (0..displays.len()).filter(|i| !skip.contains(&name(&displays[*i]))).collect();
    if let Some(i) = all.iter().position(|i| *i == here) {
        all[..=i].rotate_right(1);
    }
    all.truncate(most.max(1));
    if all.is_empty() && here < displays.len() { vec![here] } else { all }
}

/// Wayland tells a display's scale as a whole number, rounded up: 2 may be 1.5. If another display begins where this one
/// would end at a scale in between, that is the real one.
pub fn nearer_step(displays: &[Area], i: usize, step: f64) -> f64 {
    let d = &displays[i];
    let ends = displays.iter().flat_map(|o| [(o.x - d.x, d.w), (o.y - d.y, d.h)]);
    ends.filter(|(there, _)| *there > 0).map(|(there, size)| f64::from(size) / f64::from(there)).find(|s| *s > step - 1.0 && *s >= 1.0 && *s < step).unwrap_or(step)
}

/// Turns places that are counted in steps of several pixels into pixels, as the sizes are. Screens that touch still do.
pub fn to_pixels(screens: &mut [ScreenMode], steps: &[f64]) {
    let small = |n: u32, step: f64| (f64::from(n) / step).round().max(1.0) as u32;
    let there: Vec<_> = screens.iter().zip(steps).map(|(s, k)| ScreenMode { width: small(s.width, *k), height: small(s.height, *k), ..*s }).collect();
    let scales: Vec<_> = screens.iter().zip(&there).map(|(s, t)| f64::from(t.width) / f64::from(s.width)).collect();
    for (s, (x, y)) in screens.iter_mut().zip(scaled_places(&there, &scales)) {
        (s.x, s.y) = (x, y);
    }
}

/// Which of these windows a spot is over, and where in it. While a button is down, all of the mouse's
/// movement is told to the window it was pressed in, even over another one.
pub fn window_under(windows: &[Area], told: usize, (x, y): (f64, f64)) -> (usize, (f64, f64)) {
    let inside = |a: &Area, x: f64, y: f64| x >= 0.0 && y >= 0.0 && x < f64::from(a.w) && y < f64::from(a.h);
    let Some(from) = windows.get(told).filter(|a| !inside(a, x, y)) else { return (told, (x, y)) };
    let there = |a: &Area| (x + f64::from(from.x) - f64::from(a.x), y + f64::from(from.y) - f64::from(a.y));
    windows.iter().map(there).enumerate().find(|(i, (x, y))| inside(&windows[*i], *x, *y)).unwrap_or((told, (x, y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_is_fitted_and_centered() {
        assert_eq!(fit((1920, 1080), (1920, 1080)), Area { x: 0, y: 0, w: 1920, h: 1080 });
        assert_eq!(fit((2560, 1600), (1920, 1080)), Area { x: 0, y: 80, w: 2560, h: 1440 });
        assert_eq!(fit((3440, 1440), (1920, 1080)), Area { x: 440, y: 0, w: 2560, h: 1440 });
    }

    #[test]
    fn small_differences_are_not_stretched() {
        assert_eq!(fit((1367, 768), (1360, 768)), Area { x: 3, y: 0, w: 1360, h: 768 });
        assert_eq!(fit((1920, 1040), (1920, 1080)).h, 1040);
    }

    #[test]
    fn mouse_reaches_every_edge() {
        let a = fit((2560, 1600), (1920, 1080));
        assert_eq!(to_remote(a, 0, 80), (0, 0));
        assert_eq!(to_remote(a, 2559, 1519), (65535, 65535));
        assert_eq!(to_remote(a, -50, 9000), (0, 65535));
    }
    #[test]
    fn displays_can_be_left_out() {
        let d = [0, 1, 2, 3, 4].map(|i| Area { x: i * 1920, y: 0, w: 1920, h: 1080 });
        let skip = |l: &[usize]| l.iter().map(|i| name(&d[*i])).collect::<Vec<_>>();
        assert_eq!(chosen(&d, &[], 2, 4), [2, 0, 1, 3]);
        assert_eq!(chosen(&d, &skip(&[1, 4]), 2, 4), [2, 0, 3]);
        // The main window moves if its own display is left out.
        assert_eq!(chosen(&d, &skip(&[0, 1, 2]), 0, 4), [3, 4]);
        assert_eq!(chosen(&d, &skip(&[0, 1, 2, 3, 4]), 1, 4), [1]);
        assert_eq!(chosen(&d, &["9,9,1x1".into()], 0, 1), [0]);
        assert_eq!(chosen(&[], &[], 0, 4), []);
    }

    #[test]
    fn scaled_displays_still_touch_in_pixels() {
        let s = |x, width, height| ScreenMode { x, y: 0, width, height, scale: 0 };
        let mut v = [s(0, 1600, 900), s(1067, 1280, 1024), s(2347, 1600, 900)];
        to_pixels(&mut v, &[1.5, 1.0, 1.0]);
        assert_eq!(v, [s(0, 1600, 900), s(1600, 1280, 1024), s(2880, 1600, 900)]);
        let d = [(0, 1600), (1067, 1280), (2347, 1600)].map(|(x, w)| Area { x, y: 0, w, h: 900 });
        assert!((nearer_step(&d, 0, 2.0) - 1.5).abs() < 0.01);
        assert_eq!((nearer_step(&d, 1, 1.0), nearer_step(&d, 2, 2.0)), (1.0, 2.0));
    }

    #[test]
    fn drags_go_on_over_other_windows() {
        let at = |x, y, w, h| Area { x, y, w, h };
        let w = [at(0, 0, 1920, 1080), at(1920, 0, 2560, 1440), at(-1280, 200, 1280, 1024)];
        assert_eq!(window_under(&w, 0, (1919.0, 5.0)), (0, (1919.0, 5.0)));
        assert_eq!(window_under(&w, 0, (1920.0, 5.0)), (1, (0.0, 5.0)));
        assert_eq!(window_under(&w, 0, (-1.0, 300.0)), (2, (1279.0, 100.0)));
        assert_eq!(window_under(&w, 1, (-1.0, 5.0)), (0, (1919.0, 5.0)));
        // Beside all of them it stays, to be held at the edge.
        assert_eq!(window_under(&w, 0, (-1.0, 5.0)), (0, (-1.0, 5.0)));
        assert_eq!(window_under(&w[..1], 0, (3000.0, 5.0)), (0, (3000.0, 5.0)));
    }
}
