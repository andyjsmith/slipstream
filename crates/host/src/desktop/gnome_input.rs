//! Sends the viewer's mouse and keyboard to GNOME before version 45, which has no libei, through its remote control session.

use anyhow::Result;
use slip_proto::{ClientMsg, MouseButton, TouchPhase};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::UnboundedReceiver;
use zbus::{export::serde::Serialize, wire::DynamicType, Proxy};

/// A screen as seen from the corner of the first one, in the desktop's own units.
#[derive(Clone, Copy)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
pub type Places = Arc<Mutex<Vec<Place>>>;

pub struct Input {
    session: Proxy<'static>,
    /// The first screen. Places are given relative to it, and GNOME takes some outside of it too.
    stream: String,
    places: Places,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<i32>,
    touching: BTreeSet<u8>,
    /// What is left of the wheel after whole notches.
    wheel: [i32; 2],
}

impl Input {
    pub fn new(session: Proxy<'static>, stream: String, places: Places) -> Self {
        Self { session, stream, places, keys: BTreeSet::new(), buttons: BTreeSet::new(), touching: BTreeSet::new(), wheel: [0; 2] }
    }

    /// Runs until every sender is gone or the message bus is.
    pub async fn run(mut self, mut rx: UnboundedReceiver<ClientMsg>) -> Result<()> {
        while let Some(mut msg) = rx.recv().await {
            // Only the last of several places matters, and GNOME takes a while for each.
            while let ClientMsg::MouseMove { .. } = msg {
                let Ok(next) = rx.try_recv() else { break };
                if !matches!(next, ClientMsg::MouseMove { .. }) {
                    self.send(msg).await?;
                }
                msg = next;
            }
            self.send(msg).await?;
        }
        Ok(())
    }

    /// Without waiting for an answer: messages stay in order.
    async fn tell<B: Serialize + DynamicType>(&self, method: &str, body: &B) -> Result<()> {
        Ok(self.session.call_noreply(method, body).await?)
    }

    /// A place on a screen, from the corner of the first one.
    fn place(&self, screen: u8, x: u16, y: u16) -> Option<(f64, f64)> {
        let places = self.places.lock().unwrap_or_else(|e| e.into_inner());
        let p = places.get(usize::from(screen)).or(places.first())?;
        let at = |v: u16, len: f64| (f64::from(v) / 65535.0 * len).min(len - 0.01);
        Some((p.x + at(x, p.width), p.y + at(y, p.height)))
    }

    async fn send(&mut self, msg: ClientMsg) -> Result<()> {
        match msg {
            ClientMsg::MouseMove { screen, x, y } => {
                let Some((x, y)) = self.place(screen, x, y) else { return Ok(()) };
                self.tell("NotifyPointerMotionAbsolute", &(self.stream.as_str(), x, y)).await
            }
            ClientMsg::Touch { screen, finger, phase, x, y } => {
                let Some((x, y)) = self.place(screen, x, y) else { return Ok(()) };
                let slot = u32::from(finger);
                match phase {
                    TouchPhase::Down if self.touching.insert(finger) => self.tell("NotifyTouchDown", &(self.stream.as_str(), slot, x, y)).await,
                    TouchPhase::Move if self.touching.contains(&finger) => self.tell("NotifyTouchMotion", &(self.stream.as_str(), slot, x, y)).await,
                    TouchPhase::Up | TouchPhase::Cancel if self.touching.remove(&finger) => self.tell("NotifyTouchUp", &(slot,)).await,
                    _ => Ok(()),
                }
            }
            ClientMsg::MouseMotion { dx, dy } => self.tell("NotifyPointerMotionRelative", &(f64::from(dx), f64::from(dy))).await,
            ClientMsg::MouseButton { button, pressed } => {
                let code = match button {
                    MouseButton::Left => 0x110,
                    MouseButton::Right => 0x111,
                    MouseButton::Middle => 0x112,
                    MouseButton::Back => 0x113,
                    MouseButton::Forward => 0x114,
                };
                self.button(code, pressed).await
            }
            ClientMsg::Wheel { dx, dy } => {
                for (axis, by) in [(0, dy), (1, dx)] {
                    let steps = notches(&mut self.wheel[axis], by);
                    if steps != 0 {
                        self.tell("NotifyPointerAxisDiscrete", &(axis as u32, steps)).await?;
                    }
                }
                Ok(())
            }
            ClientMsg::Key { code, pressed } => self.key(code, pressed).await,
            ClientMsg::ReleaseAll => {
                for k in self.keys.clone() {
                    self.key(k, false).await?;
                }
                for b in self.buttons.clone() {
                    self.button(b, false).await?;
                }
                for f in std::mem::take(&mut self.touching) {
                    self.tell("NotifyTouchUp", &(u32::from(f),)).await?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn key(&mut self, code: u16, pressed: bool) -> Result<()> {
        // The desktop repeats held keys itself, so repeats from the viewer are dropped here.
        if if pressed { self.keys.insert(code) } else { self.keys.remove(&code) } {
            self.tell("NotifyKeyboardKeycode", &(u32::from(code), pressed)).await?;
        }
        Ok(())
    }

    async fn button(&mut self, code: i32, pressed: bool) -> Result<()> {
        if if pressed { self.buttons.insert(code) } else { self.buttons.remove(&code) } {
            self.tell("NotifyPointerButton", &(code, pressed)).await?;
        }
        Ok(())
    }
}

/// Whole notches of 120 units. The rest waits for more, unless the wheel turns back.
fn notches(rest: &mut i32, by: i32) -> i32 {
    if by.signum() == -rest.signum() {
        *rest = 0;
    }
    *rest = rest.saturating_add(by).clamp(-12_000, 12_000);
    let steps = *rest / 120;
    *rest %= 120;
    steps
}

#[cfg(test)]
mod tests {
    #[test]
    fn collects_small_turns_of_the_wheel() {
        let mut rest = 0;
        let mut turn = |by| super::notches(&mut rest, by);
        assert_eq!([turn(120), turn(-240), turn(60), turn(60), turn(0), turn(100), turn(-60), turn(-60)], [1, -2, 0, 1, 0, 0, 0, -1]);
        assert_eq!(turn(i32::MAX), 100);
    }
}
