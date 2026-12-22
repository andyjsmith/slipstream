//! Pure helpers: fitting the remote picture into the window.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Largest centred area with the picture's shape. A picture that nearly fills the window is shown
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
    fn picture_is_fitted_and_centred() {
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
