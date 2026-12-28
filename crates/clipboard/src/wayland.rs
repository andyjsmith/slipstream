//! The clipboard of Wayland desktops with the "ext-data-control" protocol, such as KDE. GNOME has none of this.

use crate::{data, kinds_for, newest, understand, wanted, Changed, Copied, Incoming, Look, TICK};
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

/// Marks what we put there, so that it is not taken for someone else's.
const OURS: &str = "application/x-slipstream";

struct State {
    changed: Changed,
    /// The newest offer and its types.
    offer: Option<(Offer, Vec<String>)>,
    /// It was not read yet.
    unread: bool,
    mine: Option<Arc<Copied>>,
}

/// Whether this desktop has the protocol.
pub fn possible() -> bool {
    let Ok(conn) = Connection::connect_to_env() else { return false };
    let Ok((globals, _)) = registry_queue_init::<State>(&conn) else { return false };
    let found = globals.contents().with_list(|all| all.iter().any(|g| g.interface == Manager::interface().name));
    found
}

pub fn run(mut incoming: Incoming, changed: Changed, look: Look) -> Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 1..=1, ()).context("this desktop does not share its clipboard")?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let device = manager.get_data_device(&seat, &qh, ());
    let mut state = State { changed, offer: None, unread: false, mine: None };
    queue.roundtrip(&mut state)?;
    state.unread &= look.old;
    while let Ok(new) = newest(&mut incoming) {
        if let Some(new) = new {
            let new = Arc::new(new);
            let s = manager.create_data_source(&qh, new.clone());
            for kind in kinds_for(&new).iter().chain([&OURS]) {
                s.offer(kind.to_string());
            }
            device.set_selection(Some(&s));
            (state.mine, state.unread) = (Some(new), false);
        }
        if state.unread && look.now() {
            state.unread = false;
            state.read(&conn);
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

impl State {
    fn read(&self, conn: &Connection) {
        let Some((offer, kinds)) = &self.offer else { return };
        let (offer, conn, kinds) = (offer.clone(), conn.clone(), wanted(kinds));
        let (changed, mine) = (self.changed.clone(), self.mine.clone());
        // The owner may take its time, or never answer. If there is a new offer meanwhile, this one stays empty.
        std::thread::spawn(move || {
            let read = |kind: &str| {
                let (from, to) = std::io::pipe().ok()?;
                offer.receive(kind.into(), to.as_fd());
                conn.flush().ok()?;
                drop(to);
                understand(kind, from)
            };
            // Clipboard managers take things over from us.
            if let Some(c) = kinds.into_iter().find_map(read).filter(|c| mine.as_deref() != Some(c)) {
                changed(c);
            }
        });
    }
}

impl Dispatch<Device, ()> for State {
    fn event(s: &mut Self, _: &Device, e: device::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            device::Event::DataOffer { id } => {
                if let Some((old, _)) = s.offer.replace((id, vec![])) {
                    old.destroy();
                }
            }
            device::Event::Selection { id: Some(id) } => {
                let Some((_, kinds)) = s.offer.as_ref().filter(|o| o.0.id() == id.id()) else { return };
                s.unread = !kinds.iter().any(|k| k == OURS);
            }
            device::Event::Selection { id: None } => s.unread = false,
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

impl Dispatch<Source, Arc<Copied>> for State {
    fn event(_: &mut Self, o: &Source, e: source::Event, what: &Arc<Copied>, _: &Connection, _: &QueueHandle<Self>) {
        match e {
            source::Event::Send { fd, mime_type } => {
                let what = what.clone();
                std::thread::spawn(move || drop(crate::waiting_file(fd).write_all(&data(&what, &mime_type))));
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
