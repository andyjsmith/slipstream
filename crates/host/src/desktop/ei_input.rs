//! Sends the viewer's mouse and keyboard to the desktop through libei.

use crate::native::monotonic_us;
use anyhow::{Context, Result};
use futures_util::StreamExt;
use super::touch::Fingers;
use slip_proto::{ClientMsg, MouseButton, TouchPhase};
use reis::{ei, event::{Device, DeviceCapability, EiEvent}};
use std::{collections::BTreeSet, os::{fd::OwnedFd, unix::net::UnixStream}};
use tokio::sync::mpsc;

const CAPS: [DeviceCapability; 6] =
    [DeviceCapability::Touch, DeviceCapability::Pointer, DeviceCapability::PointerAbsolute, DeviceCapability::Button, DeviceCapability::Scroll, DeviceCapability::Keyboard];

struct Input {
    conn: reis::event::Connection,
    /// Devices the desktop has given us and that are ready for events.
    devices: Vec<Device>,
    mapping: super::Mapping,
    sequence: u32,
    keys: BTreeSet<u32>,
    buttons: BTreeSet<u32>,
    touching: BTreeSet<u8>,
    /// For desktops without a touchscreen.
    fingers: Fingers,
}

/// Runs until the desktop closes the input connection or every sender is gone.
pub async fn run(fd: OwnedFd, mapping: super::Mapping, mut rx: mpsc::UnboundedReceiver<ClientMsg>) -> Result<()> {
    let socket = UnixStream::from(fd);
    socket.set_nonblocking(true)?;
    let ctx = ei::Context::new(socket)?;
    let (conn, mut events) = ctx
        .handshake_tokio("slip-host", ei::handshake::ContextType::Sender)
        .await
        .map_err(|e| anyhow::anyhow!("input handshake failed: {e}"))?;
    let mut s = Input { conn, devices: vec![], mapping, sequence: 0, keys: BTreeSet::new(), buttons: BTreeSet::new(), touching: BTreeSet::new(), fingers: Fingers::default() };
    loop {
        tokio::select! {
            ev = events.next() => {
                let ev = ev.context("the desktop closed the input connection")?.map_err(|e| anyhow::anyhow!("input: {e}"))?;
                s.on_event(ev);
            }
            msg = rx.recv() => match msg {
                Some(msg) => s.send(msg),
                None => return Ok(()),
            }
        }
        s.conn.flush().context("send input")?;
    }
}

impl Input {
    fn on_event(&mut self, ev: EiEvent) {
        match ev {
            EiEvent::SeatAdded(e) => e.seat.bind_capabilities(CAPS.into_iter().collect()),
            EiEvent::DeviceResumed(e) => {
                self.sequence += 1;
                e.device.device().start_emulating(self.conn.serial(), self.sequence);
                self.devices.retain(|d| *d != e.device);
                self.devices.push(e.device);
            }
            EiEvent::DevicePaused(e) => self.devices.retain(|d| *d != e.device),
            EiEvent::DeviceRemoved(e) => self.devices.retain(|d| *d != e.device),
            _ => {}
        }
    }

    /// Runs `f` on the first ready device offering interface `T`, then closes the event group.
    fn with<T: ei::Interface>(&self, f: impl FnOnce(&Device, T)) {
        if let Some((d, i)) = self.devices.iter().find_map(|d| Some((d, d.interface::<T>()?))) {
            f(d, i);
            d.device().frame(self.conn.serial(), monotonic_us());
        }
    }

    /// The device for a place on a screen, and where that is for it.
    fn place<T: ei::Interface>(&self, screen: u8, x: u16, y: u16) -> Option<(Device, T, f32, f32)> {
        let screens = self.mapping.lock().unwrap_or_else(|e| e.into_inner());
        let (id, place) = screens.get(usize::from(screen)).or(screens.first()).cloned().unwrap_or_default();
        drop(screens);
        // GNOME has a device for each screen, others have one with several regions.
        let on = |d: &Device| d.regions().iter().any(|r| id.is_some() && r.mapping_id == id);
        let device = self.devices.iter().find(|d| on(d) && d.interface::<T>().is_some());
        let d = device.or_else(|| self.devices.iter().find(|d| d.interface::<T>().is_some()))?;
        let wanted = d.regions().iter().find(|r| id.is_some() && r.mapping_id == id);
        let wanted = wanted.or_else(|| d.regions().iter().find(|r| (r.x as i32, r.y as i32) == place));
        let r = wanted.or(d.regions().first())?;
        let at = |v: u16, start: u32, len: u32| start as f32 + (f32::from(v) / 65535.0 * len as f32).min(len as f32 - 0.01);
        Some((d.clone(), d.interface::<T>()?, at(x, r.x, r.width), at(y, r.y, r.height)))
    }

    fn send(&mut self, msg: ClientMsg) {
        match msg {
            ClientMsg::MouseMove { screen, x, y } => {
                let Some((d, p, x, y)) = self.place::<ei::PointerAbsolute>(screen, x, y) else { return };
                p.motion_absolute(x, y);
                d.device().frame(self.conn.serial(), monotonic_us());
            }
            ClientMsg::Touch { .. } if !self.devices.iter().any(|d| d.interface::<ei::Touchscreen>().is_some()) => {
                self.fingers.as_mouse(msg).into_iter().for_each(|m| self.send(m));
            }
            ClientMsg::Touch { screen, finger, phase, x, y } => {
                let id = u32::from(finger);
                let known = self.touching.contains(&finger);
                let Some((d, t, x, y)) = self.place::<ei::Touchscreen>(screen, x, y) else { return };
                match phase {
                    TouchPhase::Down if !known => t.down(id, x, y),
                    TouchPhase::Move if known => t.motion(id, x, y),
                    // Few desktops know what it is to cancel.
                    TouchPhase::Up | TouchPhase::Cancel if known => t.up(id),
                    _ => return,
                }
                d.device().frame(self.conn.serial(), monotonic_us());
                match phase {
                    TouchPhase::Down => drop(self.touching.insert(finger)),
                    TouchPhase::Move => {}
                    TouchPhase::Up | TouchPhase::Cancel => drop(self.touching.remove(&finger)),
                }
            }
            ClientMsg::MouseMotion { dx, dy } => self.with::<ei::Pointer>(|_, p| p.motion_relative(dx as f32, dy as f32)),
            ClientMsg::MouseButton { button, pressed } => self.button(
                match button {
                    MouseButton::Left => 0x110,
                    MouseButton::Right => 0x111,
                    MouseButton::Middle => 0x112,
                    MouseButton::Back => 0x113,
                    MouseButton::Forward => 0x114,
                },
                pressed,
            ),
            ClientMsg::Wheel { dx, dy } => self.with::<ei::Scroll>(|_, s| s.scroll_discrete(dx, dy)),
            ClientMsg::Key { code, pressed } => self.key(code.into(), pressed),
            ClientMsg::ReleaseAll => {
                self.keys.clone().into_iter().for_each(|k| self.key(k, false));
                self.buttons.clone().into_iter().for_each(|b| self.button(b, false));
                for f in std::mem::take(&mut self.touching) {
                    self.with::<ei::Touchscreen>(|_, t| t.up(f.into()));
                }
                self.fingers = Fingers::default();
            }
            _ => {}
        }
    }

    fn key(&mut self, code: u32, pressed: bool) {
        // The desktop repeats held keys itself, so repeats from the viewer are dropped here.
        if if pressed { self.keys.insert(code) } else { self.keys.remove(&code) } {
            let state = if pressed { ei::keyboard::KeyState::Press } else { ei::keyboard::KeyState::Released };
            self.with::<ei::Keyboard>(|_, k| k.key(code, state));
        }
    }

    fn button(&mut self, code: u32, pressed: bool) {
        if if pressed { self.buttons.insert(code) } else { self.buttons.remove(&code) } {
            let state = if pressed { ei::button::ButtonState::Press } else { ei::button::ButtonState::Released };
            self.with::<ei::Button>(|_, b| b.button(code, state));
        }
    }
}
