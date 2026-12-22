//! The clipboard of Wayland desktops with the "ext-data-control" protocol, such as KDE. GNOME has none of this.

use crate::{newest, read_text, Changed, Incoming, TICK};
use anyhow::{Context, Result};
use std::{
    io::Write,
    os::fd::{AsFd, AsRawFd},
    sync::Arc,
};
use wayland_client::{
    event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
    ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
    ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
    ext_data_control_source_v1::{self as source, ExtDataControlSourceV1 as Source},
};

/// Marks our own texts, so that they are not taken for someone else's.
const OURS: &str = "application/x-slipstream";
const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT"];

struct State {
    changed: Changed,
    /// The newest offer and its types.
    offer: Option<(Offer, Vec<String>)>,
    text: Arc<str>,
    first: bool,
}

pub fn run(mut incoming: Incoming, changed: Changed) -> Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 1..=1, ()).context("this desktop does not share its clipboard")?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let device = manager.get_data_device(&seat, &qh, ());
    let mut state = State { changed, offer: None, text: "".into(), first: true };
    // What was there before is nobody's news.
    queue.roundtrip(&mut state)?;
    state.first = false;
    while let Ok(new) = newest(&mut incoming) {
        if let Some(t) = new {
            state.text = t.into();
            let s = manager.create_data_source(&qh, ());
            for kind in TEXT.into_iter().chain([OURS]) {
                s.offer(kind.into());
            }
            device.set_selection(Some(&s));
        }
        queue.dispatch_pending(&mut state)?;
        conn.flush()?;
        if let Some(guard) = conn.prepare_read() {
            let mut p = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid entry.
            if unsafe { libc::poll(&mut p, 1, TICK.as_millis() as i32) } > 0 {
                guard.read()?;
            }
        }
        queue.dispatch_pending(&mut state)?;
    }
    Ok(())
}

impl Dispatch<Device, ()> for State {
    fn event(s: &mut Self, _: &Device, e: device::Event, (): &(), conn: &Connection, _: &QueueHandle<Self>) {
        match e {
            device::Event::DataOffer { id } => {
                if let Some((old, _)) = s.offer.replace((id, vec![])) {
                    old.destroy();
                }
            }
            device::Event::Selection { id: Some(id) } => {
                let Some((offer, kinds)) = s.offer.as_ref().filter(|o| o.0.id() == id.id()) else { return };
                let Some(kind) = TEXT.iter().find(|t| kinds.iter().any(|k| k == *t)) else { return };
                if s.first || kinds.iter().any(|k| k == OURS) {
                    return;
                }
                let Ok((from, to)) = std::io::pipe() else { return };
                offer.receive((*kind).into(), to.as_fd());
                let _ = conn.flush();
                drop(to);
                let changed = s.changed.clone();
                // The owner may take its time, or never answer.
                std::thread::spawn(move || {
                    if let Some(t) = read_text(from) {
                        changed(t);
                    }
                });
            }
            _ => {}
        }
    }
    event_created_child!(State, Device, [device::EVT_DATA_OFFER_OPCODE => (Offer, ())]);
}

impl Dispatch<Offer, ()> for State {
    fn event(s: &mut Self, o: &Offer, e: offer::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        if let (offer::Event::Offer { mime_type }, Some((mine, kinds))) = (e, &mut s.offer) {
            if mine.id() == o.id() {
                kinds.push(mime_type);
            }
        }
    }
}

impl Dispatch<Source, ()> for State {
    fn event(s: &mut Self, o: &Source, e: source::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            source::Event::Send { fd, .. } => {
                let text = s.text.clone();
                std::thread::spawn(move || drop(crate::waiting_file(fd).write_all(text.as_bytes())));
            }
            source::Event::Cancelled => o.destroy(),
            _ => {}
        }
    }
}

macro_rules! no_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
no_events!(Manager, WlSeat);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>,
    ) {
    }
}
