//! Sends the viewer's mouse and keyboard to the desktop through libei.

use crate::native::monotonic_us;
use anyhow::{Context, Result};
use futures_util::StreamExt;
use slip_proto::{ClientMsg, MouseButton};
use reis::{ei, event::{Device, DeviceCapability, EiEvent}};
use std::{collections::BTreeSet, os::{fd::OwnedFd, unix::net::UnixStream}};
use tokio::sync::mpsc;

const CAPS: [DeviceCapability; 5] =
    [DeviceCapability::Pointer, DeviceCapability::PointerAbsolute, DeviceCapability::Button, DeviceCapability::Scroll, DeviceCapability::Keyboard];

struct Input {
    conn: reis::event::Connection,
    /// Devices the desktop has given us and that are ready for events.
    devices: Vec<Device>,
    mapping: super::Mapping,
    sequence: u32,
    keys: BTreeSet<u32>,
    buttons: BTreeSet<u32>,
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
    let mut s = Input { conn, devices: vec![], mapping, sequence: 0, keys: BTreeSet::new(), buttons: BTreeSet::new() };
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

    fn send(&mut self, msg: ClientMsg) {
        match msg {
            ClientMsg::MouseMove { screen, x, y } => {
                let screens = self.mapping.lock().unwrap_or_else(|e| e.into_inner());
                let (id, place) = screens.get(usize::from(screen)).or(screens.first()).cloned().unwrap_or_default();
                drop(screens);
                // GNOME has a device for each screen, others have one with several regions.
                let on = |d: &Device| d.regions().iter().any(|r| id.is_some() && r.mapping_id == id);
                let device = self.devices.iter().find(|d| on(d) && d.interface::<ei::PointerAbsolute>().is_some());
                let found = device.or_else(|| self.devices.iter().find(|d| d.interface::<ei::PointerAbsolute>().is_some()));
                let Some((d, p)) = found.and_then(|d| Some((d, d.interface::<ei::PointerAbsolute>()?))) else { return };
                let wanted = d.regions().iter().find(|r| id.is_some() && r.mapping_id == id);
                let wanted = wanted.or_else(|| d.regions().iter().find(|r| (r.x as i32, r.y as i32) == place));
                if let Some(r) = wanted.or(d.regions().first()) {
                    let at = |v: u16, start: u32, len: u32| {
                        start as f32 + (f32::from(v) / 65535.0 * len as f32).min(len as f32 - 0.01)
                    };
                    p.motion_absolute(at(x, r.x, r.width), at(y, r.y, r.height));
                    d.device().frame(self.conn.serial(), monotonic_us());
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
