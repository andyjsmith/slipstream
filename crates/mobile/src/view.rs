//! What fingers do: where the desktop is on the display, and which mouse the host sees.
//!
//! There are two ways. As a touchpad, the display moves a pointer that is somewhere else, which is exact enough for small
//! buttons. Directly, the pointer is where the finger is.

use slip_proto::MouseButton::{self, Left, Middle, Right};

/// What came of a touch. Places are in pixels of the desktop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Move(f32, f32),
    Button(MouseButton, bool),
    /// 120 units for each notch, down and to the right.
    Wheel(i32, i32),
    /// Something begins that people should feel.
    Buzz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    /// The system took the finger away, for a gesture of its own.
    Cancel,
}

type Point = (f32, f32);

struct Finger {
    id: i64,
    first: Point,
    now: Point,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Doing {
    Nothing,
    /// Fingers are down, and could still become anything.
    Waiting,
    Pointing,
    /// With the left button held.
    Dragging,
    Scrolling,
    /// Moves and resizes the picture.
    Zooming,
    /// Long enough in one place for the right button.
    Held,
    /// Whatever else happens until all fingers are up means nothing.
    Over,
}

/// Milliseconds.
const HOLD: u64 = 450;
const TAP: u64 = 250;
const SECOND_TAP: u64 = 200;
/// Points, which are as large on every display.
const SLOP: f32 = 9.0;
const PINCH: f32 = 18.0;
/// Units of the wheel for each point that two fingers move.
const WHEEL: f32 = 2.5;
const MOST_ZOOM: f32 = 8.0;

pub struct View {
    /// Pixels of the display in one point.
    density: f32,
    window: Point,
    /// How much of the window's height something else covers from below, such as the keyboard.
    covered: f32,
    desktop: Point,
    /// 1 fits the desktop into the window.
    zoom: f32,
    /// The place of the desktop's corner in the window.
    corner: Point,
    pub touchpad: bool,
    /// Where the pointer is on the desktop.
    pointer: Point,
    /// A finger on the desktop hides the pointer; it would be under it anyway.
    pub pointer_shown: bool,
    fingers: Vec<Finger>,
    most_fingers: usize,
    doing: Doing,
    since: u64,
    last: u64,
    /// The left button is held from a tap on until then, in case a drag follows.
    release_at: Option<u64>,
    /// The last tap on the desktop itself, for the second one to hit the same place.
    tapped: Option<(u64, Point)>,
    wheel: Point,
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl View {
    pub fn new(density: f32, touchpad: bool) -> Self {
        Self {
            density: if density.is_finite() { density.clamp(0.5, 8.0) } else { 1.0 }, window: (1.0, 1.0), covered: 0.0, desktop: (0.0, 0.0), zoom: 1.0, corner: (0.0, 0.0), touchpad,
            pointer: (0.0, 0.0), pointer_shown: touchpad, fingers: vec![], most_fingers: 0, doing: Doing::Nothing, since: 0, last: 0,
            release_at: None, tapped: None, wheel: (0.0, 0.0),
        }
    }

    pub fn set_window(&mut self, w: f32, h: f32) {
        self.window = (w.max(1.0), h.max(1.0));
        self.settle();
        self.follow();
    }

    pub fn set_covered(&mut self, pixels: f32) {
        self.covered = pixels.clamp(0.0, self.window.1 * 0.9);
        self.settle();
        self.follow();
    }

    pub fn set_desktop(&mut self, w: f32, h: f32) {
        if self.desktop != (w, h) {
            // The pointer starts in the middle, and stays about where it was after that.
            let old = std::mem::replace(&mut self.desktop, (w, h));
            let part = |p: f32, old: f32| if old > 0.0 { p / old } else { 0.5 };
            self.pointer = (part(self.pointer.0, old.0) * w, part(self.pointer.1, old.1) * h);
            self.settle();
            self.follow();
        }
    }

    /// Pixels of the display for each one of the desktop.
    pub fn scale(&self) -> f32 {
        if self.desktop.0 < 1.0 || self.desktop.1 < 1.0 {
            return 1.0;
        }
        (self.window.0 / self.desktop.0).min(self.window.1 / self.desktop.1) * self.zoom
    }

    /// Where the desktop is in the window: x, y, width, height.
    pub fn place(&self) -> [f32; 4] {
        let s = self.scale();
        [self.corner.0.round(), self.corner.1.round(), self.desktop.0 * s, self.desktop.1 * s]
    }

    /// Where the pointer is in the window.
    pub fn pointer_place(&self) -> Point {
        let s = self.scale();
        (self.corner.0 + self.pointer.0 * s, self.corner.1 + self.pointer.1 * s)
    }

    pub fn density(&self) -> f32 {
        self.density
    }

    /// Leaves no gap where the desktop could be, and centers it where it is smaller than the window.
    fn settle(&mut self) {
        let s = self.scale();
        let fit = |corner: f32, len: f32, room: f32| if len <= room { (room - len) / 2.0 } else { corner.clamp(room - len, 0.0) };
        self.corner = (fit(self.corner.0, self.desktop.0 * s, self.window.0), fit(self.corner.1, self.desktop.1 * s, self.window.1 - self.covered));
    }

    /// Moves the picture until the pointer is seen, with some space around it.
    fn follow(&mut self) {
        if !self.pointer_shown && self.covered == 0.0 {
            return;
        }
        let p = self.pointer_place();
        let shift = |at: f32, room: f32| {
            let edge = (room * 0.15).min(60.0 * self.density);
            if at < edge { edge - at } else if at > room - edge { room - edge - at } else { 0.0 }
        };
        self.corner.0 += shift(p.0, self.window.0);
        self.corner.1 += shift(p.1, self.window.1 - self.covered);
        self.settle();
    }

    fn on_desktop(&self, p: Point) -> Point {
        let s = self.scale();
        self.inside(((p.0 - self.corner.0) / s, (p.1 - self.corner.1) / s))
    }

    fn inside(&self, p: Point) -> Point {
        (p.0.clamp(0.0, (self.desktop.0 - 1.0).max(0.0)), p.1.clamp(0.0, (self.desktop.1 - 1.0).max(0.0)))
    }

    fn point_at(&mut self, place: Point, out: &mut Vec<Act>) {
        self.pointer = self.on_desktop(place);
        out.push(Act::Move(self.pointer.0, self.pointer.1));
    }

    fn zoom_to(&mut self, zoom: f32, around: Point) {
        let s = self.scale();
        let there = ((around.0 - self.corner.0) / s, (around.1 - self.corner.1) / s);
        self.zoom = zoom.clamp(1.0, MOST_ZOOM);
        let s = self.scale();
        self.corner = (around.0 - there.0 * s, around.1 - there.1 * s);
    }

    /// The middle of all fingers, and how far the first two are apart.
    fn middle(&self, of: fn(&Finger) -> Point) -> (Point, f32) {
        let n = self.fingers.len().max(1) as f32;
        let sum = self.fingers.iter().map(of).fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let apart = if let [a, b, ..] = &self.fingers[..] { distance(of(a), of(b)) } else { 0.0 };
        ((sum.0 / n, sum.1 / n), apart)
    }

    /// When [`Self::tick`] has something to do, if nothing else happens before.
    pub fn deadline(&self) -> Option<u64> {
        let hold = (self.doing == Doing::Waiting && self.fingers.len() == 1 && self.most_fingers == 1).then_some(self.since + HOLD);
        [self.release_at, hold].into_iter().flatten().min()
    }

    /// Does what time alone brings about.
    pub fn tick(&mut self, now: u64) -> Vec<Act> {
        let mut out = vec![];
        if self.release_at.is_some_and(|t| t <= now) && self.fingers.is_empty() {
            self.release_at = None;
            out.push(Act::Button(Left, false));
        }
        if self.release_at.is_none() && self.doing == Doing::Waiting && self.most_fingers == 1 && self.fingers.len() == 1 && now >= self.since + HOLD {
            out.push(Act::Buzz);
            if self.touchpad {
                self.doing = Doing::Dragging;
                out.push(Act::Button(Left, true));
            } else {
                self.doing = Doing::Held;
            }
        }
        out
    }

    pub fn touch(&mut self, phase: Phase, id: i64, x: f32, y: f32, now: u64) -> Vec<Act> {
        if !x.is_finite() || !y.is_finite() {
            return vec![];
        }
        let p = (x, y);
        let mut out = vec![];
        match phase {
            Phase::Down => {
                out = self.tick(now);
                self.fingers.retain(|f| f.id != id);
                self.fingers.push(Finger { id, first: p, now: p });
                if self.fingers.len() == 1 {
                    (self.doing, self.since, self.most_fingers, self.wheel) = (Doing::Waiting, now, 0, (0.0, 0.0));
                    self.pointer_shown = self.touchpad;
                } else if self.doing == Doing::Dragging {
                    // Another finger does not let go of what is dragged.
                } else {
                    if self.doing != Doing::Waiting && self.doing != Doing::Over {
                        // Two fingers go on from wherever one has got to.
                        self.doing = Doing::Waiting;
                        self.since = 0;
                    }
                    self.restart();
                }
                self.most_fingers = self.most_fingers.max(self.fingers.len());
            }
            Phase::Move => {
                let Some(i) = self.fingers.iter().position(|f| f.id == id) else { return out };
                let before = self.fingers[i].now;
                let (old_middle, old_apart) = self.middle(|f| f.now);
                self.fingers[i].now = p;
                self.moved(i, before, old_middle, old_apart, now, &mut out);
            }
            Phase::Up | Phase::Cancel => {
                let Some(i) = self.fingers.iter().position(|f| f.id == id) else { return out };
                if !self.fingers[i].now.eq(&p) && phase == Phase::Up {
                    out.extend(self.touch(Phase::Move, id, x, y, now));
                }
                // The first one is gone after this, and with it where it began.
                let first = self.fingers[i].first;
                self.fingers.remove(i);
                self.restart();
                if self.fingers.is_empty() {
                    self.ended(phase == Phase::Cancel, first, now, &mut out);
                    self.doing = Doing::Nothing;
                }
            }
        }
        self.last = now;
        out
    }

    /// Measures from here on.
    fn restart(&mut self) {
        self.fingers.iter_mut().for_each(|f| f.first = f.now);
    }

    fn moved(&mut self, i: usize, before: Point, old_middle: Point, old_apart: f32, now: u64, out: &mut Vec<Act>) {
        let slop = SLOP * self.density;
        let f = &self.fingers[i];
        let (first, at) = (f.first, f.now);
        if self.doing == Doing::Waiting {
            if self.fingers.len() == 1 && self.most_fingers == 1 {
                if distance(first, at) < slop {
                    return;
                }
                if self.touchpad {
                    // After a tap, the button is still down.
                    self.doing = if self.release_at.take().is_some() { Doing::Dragging } else { Doing::Pointing };
                    // From here on, so that it does not jump.
                    return;
                }
                self.point_at(first, out);
                self.doing = Doing::Scrolling;
            } else if self.fingers.len() >= 2 {
                let ((from, apart_first), (to, apart)) = (self.middle(|f| f.first), self.middle(|f| f.now));
                if (apart - apart_first).abs() > PINCH * self.density {
                    self.doing = Doing::Zooming;
                } else if distance(from, to) > slop {
                    self.doing = if self.touchpad { Doing::Scrolling } else { Doing::Zooming };
                } else {
                    return;
                }
                // A tap before this was only a tap.
                if self.release_at.take().is_some() {
                    out.push(Act::Button(Left, false));
                }
            } else {
                return;
            }
        }
        let (middle, apart) = self.middle(|f| f.now);
        match self.doing {
            Doing::Held if distance(first, at) >= slop => {
                self.point_at(first, out);
                out.push(Act::Button(Left, true));
                self.doing = Doing::Dragging;
                self.point_at(at, out);
            }
            Doing::Pointing | Doing::Dragging if self.touchpad => {
                let by = (at.0 - before.0, at.1 - before.1);
                // Slow for exact places, fast for far ones.
                let speed = by.0.hypot(by.1) / self.density / (now.saturating_sub(self.last).clamp(4, 50) as f32);
                let gain = (1.0 + speed * 0.9).min(3.0) / self.scale();
                self.pointer = self.inside((self.pointer.0 + by.0 * gain, self.pointer.1 + by.1 * gain));
                out.push(Act::Move(self.pointer.0, self.pointer.1));
                self.follow();
            }
            Doing::Dragging => self.point_at(at, out),
            Doing::Scrolling => {
                let by = WHEEL / self.density;
                // The content goes with the fingers.
                self.wheel.0 -= (middle.0 - old_middle.0) * by;
                self.wheel.1 -= (middle.1 - old_middle.1) * by;
                // Not a message for every pixel.
                let whole = |v: &mut f32| {
                    let n = if v.abs() >= 8.0 { v.trunc() } else { 0.0 };
                    *v -= n;
                    n as i32
                };
                let (dx, dy) = (whole(&mut self.wheel.0), whole(&mut self.wheel.1));
                if (dx, dy) != (0, 0) {
                    out.push(Act::Wheel(dx, dy));
                }
            }
            Doing::Zooming if self.fingers.len() >= 2 => {
                if old_apart > 1.0 && apart > 1.0 {
                    self.zoom_to(self.zoom * apart / old_apart, old_middle);
                }
                self.corner.0 += middle.0 - old_middle.0;
                self.corner.1 += middle.1 - old_middle.1;
                self.settle();
                if self.touchpad {
                    // It stays in sight, or the next movement would bring the picture back.
                    let (s, room) = (self.scale(), (self.window.0, self.window.1 - self.covered));
                    let near = |p: f32, corner: f32, room: f32| p.clamp((room * 0.15 - corner) / s, (room * 0.85 - corner) / s);
                    if self.zoom > 1.0 {
                        let p = self.inside((near(self.pointer.0, self.corner.0, room.0), near(self.pointer.1, self.corner.1, room.1)));
                        if p != self.pointer {
                            self.pointer = p;
                            out.push(Act::Move(p.0, p.1));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn ended(&mut self, canceled: bool, first: Point, now: u64, out: &mut Vec<Act>) {
        let click = |b, out: &mut Vec<Act>| out.extend([Act::Button(b, true), Act::Button(b, false)]);
        match self.doing {
            Doing::Dragging => out.push(Act::Button(Left, false)),
            Doing::Held if !canceled => {
                self.point_at(first, out);
                click(Right, out);
            }
            Doing::Waiting if !canceled && now.saturating_sub(self.since) <= HOLD.max(TAP) => match self.most_fingers {
                1 if self.touchpad => {
                    if self.release_at.take().is_some() {
                        // The second tap of a double click.
                        out.push(Act::Button(Left, false));
                        click(Left, out);
                    } else {
                        out.push(Act::Button(Left, true));
                        self.release_at = Some(now + SECOND_TAP);
                    }
                }
                1 => {
                    let near = self.tapped.filter(|(t, p)| now.saturating_sub(*t) < 400 && distance(*p, first) < 24.0 * self.density);
                    let place = near.map_or(first, |t| t.1);
                    self.tapped = Some((now, place));
                    self.point_at(place, out);
                    click(Left, out);
                }
                n => {
                    if self.release_at.take().is_some() {
                        out.push(Act::Button(Left, false));
                    }
                    if !self.touchpad {
                        self.point_at(first, out);
                    }
                    click(if n == 2 { Right } else { Middle }, out);
                }
            },
            _ => {}
        }
        if canceled && self.release_at.take().is_some() {
            out.push(Act::Button(Left, false));
        }
    }

    /// A real mouse is at this place in the window.
    pub fn mouse(&mut self, x: f32, y: f32) -> Act {
        self.pointer_shown = true;
        self.pointer = self.on_desktop((x, y));
        Act::Move(self.pointer.0, self.pointer.1)
    }

    /// A captured mouse moved by this much.
    pub fn mouse_by(&mut self, dx: f32, dy: f32) -> Act {
        self.pointer_shown = true;
        let s = self.scale();
        self.pointer = self.inside((self.pointer.0 + dx / s, self.pointer.1 + dy / s));
        self.follow();
        Act::Move(self.pointer.0, self.pointer.1)
    }

    /// Between the whole desktop and one that is large enough to read.
    pub fn toggle_zoom(&mut self) {
        let to = if self.zoom > 1.05 { 1.0 } else { 2.5 };
        let around = if self.pointer_shown { self.pointer_place() } else { (self.window.0 / 2.0, (self.window.1 - self.covered) / 2.0) };
        self.zoom_to(to, around);
        self.settle();
        self.follow();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phase::*;

    fn view(touchpad: bool) -> View {
        let mut v = View::new(1.0, touchpad);
        v.set_window(1000.0, 500.0);
        v.set_desktop(2000.0, 1000.0);
        v
    }
    fn click(b: MouseButton) -> [Act; 2] {
        [Act::Button(b, true), Act::Button(b, false)]
    }

    #[test]
    fn a_tap_clicks_where_the_finger_is() {
        let mut v = view(false);
        assert_eq!(v.touch(Down, 1, 100.0, 50.0, 0), []);
        assert_eq!(v.touch(Up, 1, 102.0, 50.0, 80), [&[Act::Move(200.0, 100.0)][..], &click(Left)].concat());
        // The second one hits the same place, or it would not be a double click.
        v.touch(Down, 1, 110.0, 55.0, 200);
        assert_eq!(v.touch(Up, 1, 110.0, 55.0, 260)[0], Act::Move(200.0, 100.0));
        assert!(!v.pointer_shown);
    }

    #[test]
    fn holding_a_finger_is_the_right_button_or_drags() {
        let mut v = view(false);
        v.touch(Down, 1, 100.0, 50.0, 0);
        assert_eq!(v.deadline(), Some(HOLD));
        assert_eq!(v.tick(HOLD - 1), []);
        assert_eq!(v.tick(HOLD), [Act::Buzz]);
        assert_eq!(v.touch(Up, 1, 100.0, 50.0, 600), [&[Act::Move(200.0, 100.0)][..], &click(Right)].concat());
        v.touch(Down, 1, 100.0, 50.0, 1000);
        v.tick(1000 + HOLD);
        assert_eq!(v.touch(Move, 1, 150.0, 50.0, 1600), [Act::Move(200.0, 100.0), Act::Button(Left, true), Act::Move(300.0, 100.0)]);
        assert_eq!(v.touch(Up, 1, 150.0, 50.0, 1700), [Act::Button(Left, false)]);
        assert_eq!(v.deadline(), None);
    }

    #[test]
    fn a_finger_on_the_desktop_scrolls_what_is_under_it() {
        let mut v = view(false);
        v.touch(Down, 1, 100.0, 200.0, 0);
        let a = v.touch(Move, 1, 100.0, 180.0, 20);
        assert_eq!(a, [Act::Move(200.0, 400.0), Act::Wheel(0, 50)]);
        assert_eq!(v.touch(Up, 1, 100.0, 180.0, 40), []);
    }

    #[test]
    fn as_a_touchpad_it_moves_the_pointer_from_where_it_was() {
        let mut v = view(true);
        assert_eq!(v.pointer, (1000.0, 500.0));
        v.touch(Down, 1, 10.0, 10.0, 0);
        assert_eq!(v.touch(Move, 1, 30.0, 10.0, 20), []);
        let a = v.touch(Move, 1, 31.0, 10.0, 70);
        assert!(matches!(a[..], [Act::Move(x, 500.0)] if x > 1001.9 && x < 1003.0), "{a:?}");
        assert_eq!(v.touch(Up, 1, 31.0, 10.0, 90), []);
        assert!(v.pointer_shown);
    }

    #[test]
    fn a_touchpad_clicks_double_clicks_and_drags() {
        let mut v = view(true);
        v.touch(Down, 1, 10.0, 10.0, 0);
        assert_eq!(v.touch(Up, 1, 10.0, 10.0, 60), [Act::Button(Left, true)]);
        assert_eq!(v.deadline(), Some(60 + SECOND_TAP));
        assert_eq!(v.tick(60 + SECOND_TAP), [Act::Button(Left, false)]);
        // Twice.
        v.touch(Down, 1, 10.0, 10.0, 1000);
        v.touch(Up, 1, 10.0, 10.0, 1050);
        assert_eq!(v.touch(Down, 1, 10.0, 10.0, 1150), []);
        assert_eq!(v.touch(Up, 1, 10.0, 10.0, 1200), [&[Act::Button(Left, false)][..], &click(Left)].concat());
        // A tap, and then a drag.
        v.touch(Down, 1, 10.0, 10.0, 2000);
        v.touch(Up, 1, 10.0, 10.0, 2050);
        v.touch(Down, 1, 10.0, 10.0, 2150);
        assert_eq!(v.touch(Move, 1, 40.0, 10.0, 2200), []);
        assert!(matches!(v.touch(Move, 1, 60.0, 10.0, 2220)[..], [Act::Move(..)]));
        assert_eq!(v.touch(Up, 1, 60.0, 10.0, 2300), [Act::Button(Left, false)]);
        assert_eq!(v.deadline(), None);
    }

    #[test]
    fn a_touchpad_drags_after_a_long_press() {
        let mut v = view(true);
        v.touch(Down, 1, 10.0, 10.0, 0);
        assert_eq!(v.tick(HOLD), [Act::Buzz, Act::Button(Left, true)]);
        assert!(matches!(v.touch(Move, 1, 12.0, 10.0, 500)[..], [Act::Move(..)]));
        assert_eq!(v.touch(Cancel, 1, 12.0, 10.0, 600), [Act::Button(Left, false)]);
    }

    #[test]
    fn taps_with_more_fingers_are_the_other_buttons() {
        for (touchpad, n, button) in [(true, 2, Right), (true, 3, Middle), (false, 2, Right)] {
            let mut v = view(touchpad);
            (0..n).for_each(|i| assert_eq!(v.touch(Down, i, 100.0 + 50.0 * i as f32, 50.0, 0), []));
            let a: Vec<_> = (0..n).flat_map(|i| v.touch(Up, i, 100.0 + 50.0 * i as f32, 50.0, 100)).collect();
            assert!(a.ends_with(&click(button)), "{a:?}");
        }
    }

    #[test]
    fn two_fingers_on_a_touchpad_scroll() {
        let mut v = view(true);
        v.touch(Down, 1, 100.0, 100.0, 0);
        v.touch(Down, 2, 150.0, 100.0, 5);
        let mut sum = 0;
        for i in 1..=20 {
            for id in [1, 2] {
                for a in v.touch(Move, id, 50.0 + 50.0 * id as f32, 100.0 + 5.0 * i as f32, 10 * i) {
                    let Act::Wheel(0, y) = a else { panic!("{a:?}") };
                    sum += y;
                }
            }
        }
        // Up, by nearly as much as the fingers moved.
        assert!((-250..-200).contains(&sum), "{sum}");
        assert!(v.touch(Up, 1, 100.0, 200.0, 300).is_empty() && v.touch(Up, 2, 150.0, 200.0, 310).is_empty());
        assert_eq!(v.zoom, 1.0);
    }

    #[test]
    fn a_pinch_zooms_around_the_fingers_and_never_leaves_a_gap() {
        let mut v = view(false);
        v.touch(Down, 1, 450.0, 250.0, 0);
        v.touch(Down, 2, 550.0, 250.0, 5);
        for i in 0..=100 {
            assert_eq!(v.touch(Move, 1, 450.0 - i as f32, 250.0, 10 + i as u64), []);
            v.touch(Move, 2, 550.0 + i as f32, 250.0, 10 + i as u64);
        }
        assert!((2.4..3.1).contains(&v.zoom), "{}", v.zoom);
        let c = v.on_desktop((500.0, 250.0));
        assert!((c.0 - 1000.0).abs() < 30.0 && (c.1 - 500.0).abs() < 5.0, "{c:?}");
        v.touch(Up, 1, 350.0, 250.0, 200);
        assert_eq!(v.touch(Up, 2, 650.0, 250.0, 210), []);
        // Far to one side.
        v.touch(Down, 1, 100.0, 250.0, 1000);
        v.touch(Down, 2, 200.0, 250.0, 1000);
        for i in 0..80 {
            v.touch(Move, 1, 100.0 + 20.0 * i as f32, 250.0, 1010 + i as u64);
            v.touch(Move, 2, 200.0 + 20.0 * i as f32, 250.0, 1010 + i as u64);
            let [x, y, w, h] = v.place();
            assert!(x <= 0.0 && x + w >= 999.0 && y <= 0.0 && y + h >= 499.0, "{x} {y} {w} {h}");
        }
    }

    #[test]
    fn the_picture_follows_the_pointer_and_makes_room_for_the_keyboard() {
        let mut v = view(true);
        v.toggle_zoom();
        assert!(v.zoom > 2.0);
        v.touch(Down, 1, 0.0, 0.0, 0);
        for i in 1..200 {
            v.touch(Move, 1, 5.0 * i as f32, 5.0 * i as f32, 10 * i);
        }
        assert_eq!(v.pointer, (1999.0, 999.0));
        let p = v.pointer_place();
        assert!((0.0..=1000.0).contains(&p.0) && (0.0..=500.0).contains(&p.1), "{p:?}");
        v.set_covered(300.0);
        assert!(v.pointer_place().1 <= 200.0);
        v.set_covered(0.0);
        v.toggle_zoom();
        assert_eq!(v.place(), [0.0, 0.0, 1000.0, 500.0]);
        // Turned around, it is centered.
        v.set_window(500.0, 1000.0);
        assert_eq!(v.place(), [0.0, 375.0, 500.0, 250.0]);
    }
}
