//! Fingers on the viewer's touchscreen, for desktops that cannot take them as such: they become a mouse.

use slip_proto::{ClientMsg, MouseButton, TouchPhase};
use std::time::{Duration, Instant};
#[cfg(target_os = "linux")]
use {std::collections::VecDeque, tokio::sync::mpsc::UnboundedReceiver};

/// A finger that rests this long asks for the menu, as a right click does.
const LONG: Duration = Duration::from_millis(600);
/// How far a finger may slip and still not move, of 65535 across the screen.
const SLIP: i32 = 700;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Doing {
    /// Nothing, or nothing any more until all fingers are gone.
    #[default]
    Nothing,
    /// One finger is down, and it is not known yet what for.
    Waiting,
    Dragging,
    Scrolling,
}

/// One finger clicks and drags, a long touch is a right click, and two fingers scroll.
#[derive(Default)]
pub struct Fingers {
    down: Vec<(u8, (i32, i32))>,
    doing: Doing,
    start: (i32, i32),
    since: Option<Instant>,
    /// Parts of the wheel's units that were not sent yet.
    rest: (i32, i32),
}

impl Fingers {
    /// The mouse messages that say the same as this message, or the message itself if it is about something else.
    pub fn as_mouse(&mut self, msg: ClientMsg) -> Vec<ClientMsg> {
        self.at(msg, Instant::now())
    }

    fn at(&mut self, msg: ClientMsg, now: Instant) -> Vec<ClientMsg> {
        let ClientMsg::Touch { screen, finger, phase, x, y } = msg else {
            if matches!(msg, ClientMsg::ReleaseAll) {
                *self = Self::default();
            }
            return vec![msg];
        };
        let to = |(x, y): (i32, i32)| ClientMsg::MouseMove { screen, x: x as u16, y: y as u16 };
        let button = |button, pressed| ClientMsg::MouseButton { button, pressed };
        let place = (i32::from(x), i32::from(y));
        let index = self.down.iter().position(|(f, _)| *f == finger);
        match (phase, index) {
            (TouchPhase::Down, None) => {
                self.down.push((finger, place));
                if self.down.len() == 1 {
                    (self.doing, self.start, self.since, self.rest) = (Doing::Waiting, place, Some(now), (0, 0));
                    return vec![to(place)];
                }
                if self.doing == Doing::Waiting {
                    self.doing = Doing::Scrolling;
                }
                vec![]
            }
            (TouchPhase::Move, Some(i)) => {
                let was = std::mem::replace(&mut self.down[i].1, place);
                match self.doing {
                    Doing::Waiting if (place.0 - self.start.0).abs() < SLIP && (place.1 - self.start.1).abs() < SLIP => vec![],
                    Doing::Waiting => {
                        self.doing = Doing::Dragging;
                        vec![button(MouseButton::Left, true), to(place)]
                    }
                    Doing::Dragging if i == 0 => vec![to(place)],
                    // The content follows the fingers. A notch is about 50 pixels, and screens are about 1920x1080. Each
                    // finger counts for its share.
                    Doing::Scrolling => {
                        let n = self.down.len() as i32;
                        self.rest.0 += (was.0 - place.0) * 1920 / 50 * 120 / n;
                        self.rest.1 += (was.1 - place.1) * 1080 / 50 * 120 / n;
                        let (dx, dy) = (self.rest.0 / 65535, self.rest.1 / 65535);
                        self.rest = (self.rest.0 % 65535, self.rest.1 % 65535);
                        if (dx, dy) == (0, 0) { vec![] } else { vec![ClientMsg::Wheel { dx, dy }] }
                    }
                    _ => vec![],
                }
            }
            (TouchPhase::Up | TouchPhase::Cancel, Some(i)) => {
                self.down.remove(i);
                let was = self.doing;
                if self.down.is_empty() || (was == Doing::Dragging && i == 0) {
                    self.doing = Doing::Nothing;
                }
                match was {
                    Doing::Dragging if i == 0 => vec![button(MouseButton::Left, false)],
                    Doing::Waiting if phase == TouchPhase::Up => {
                        let long = self.since.is_some_and(|s| now - s >= LONG);
                        let b = if long { MouseButton::Right } else { MouseButton::Left };
                        vec![button(b, true), button(b, false)]
                    }
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }
}

/// The viewer's messages, with the fingers as a mouse.
#[cfg(target_os = "linux")]
pub struct AsMouse {
    rx: UnboundedReceiver<ClientMsg>,
    fingers: Fingers,
    next: VecDeque<ClientMsg>,
}

#[cfg(target_os = "linux")]
impl AsMouse {
    pub fn new(rx: UnboundedReceiver<ClientMsg>) -> Self {
        Self { rx, fingers: Fingers::default(), next: VecDeque::new() }
    }

    pub async fn recv(&mut self) -> Option<ClientMsg> {
        while self.next.is_empty() {
            let m = self.rx.recv().await?;
            self.next.extend(self.fingers.as_mouse(m));
        }
        self.next.pop_front()
    }

    pub fn blocking_recv(&mut self) -> Option<ClientMsg> {
        while self.next.is_empty() {
            let m = self.rx.blocking_recv()?;
            self.next.extend(self.fingers.as_mouse(m));
        }
        self.next.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TouchPhase::*;

    fn play(events: &[(u8, TouchPhase, u16, u16, u64)]) -> Vec<ClientMsg> {
        let (mut f, start) = (Fingers::default(), Instant::now());
        events.iter().flat_map(|(finger, phase, x, y, ms)| {
            f.at(ClientMsg::Touch { screen: 1, finger: *finger, phase: *phase, x: *x, y: *y }, start + Duration::from_millis(*ms))
        }).collect()
    }
    fn to(x: u16, y: u16) -> ClientMsg {
        ClientMsg::MouseMove { screen: 1, x, y }
    }
    fn button(button: MouseButton, pressed: bool) -> ClientMsg {
        ClientMsg::MouseButton { button, pressed }
    }

    #[test]
    fn one_finger_clicks_and_drags() {
        use MouseButton::*;
        assert_eq!(play(&[(0, Down, 500, 600, 0), (0, Move, 520, 610, 50), (0, Up, 520, 610, 90)]), [to(500, 600), button(Left, true), button(Left, false)]);
        assert_eq!(play(&[(3, Down, 500, 600, 0), (3, Up, 500, 600, 700)]), [to(500, 600), button(Right, true), button(Right, false)]);
        assert_eq!(play(&[(0, Down, 500, 600, 0), (0, Move, 5000, 600, 50), (0, Move, 6000, 600, 60), (0, Up, 6000, 600, 90)]),
            [to(500, 600), button(Left, true), to(5000, 600), to(6000, 600), button(Left, false)]);
        assert_eq!(play(&[(0, Down, 500, 600, 0), (0, Cancel, 500, 600, 90)]), [to(500, 600)]);
    }

    #[test]
    fn two_fingers_scroll_and_do_not_click() {
        let all = play(&[(0, Down, 9000, 30000, 0), (1, Down, 12000, 30000, 9), (0, Move, 9000, 20000, 20), (1, Move, 12000, 20000, 21), (0, Up, 9000, 20000, 30), (1, Up, 12000, 20000, 31)]);
        let wheel: i32 = all.iter().map(|m| if let ClientMsg::Wheel { dx: 0, dy } = m { *dy } else { 0 }).sum();
        // Up by 165 pixels, so down in the page by three notches and a bit.
        assert!((380..=396).contains(&wheel), "{wheel}");
        assert_eq!(all.iter().filter(|m| !matches!(m, ClientMsg::Wheel { .. })).count(), 1);
    }
}
