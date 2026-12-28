//! Files dropped on the windows on Wayland, which winit does not tell about.

use slip_clipboard::{understand, Copied};
use std::{
    os::fd::{AsFd, AsRawFd},
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc},
    thread::JoinHandle,
};
use wayland_backend::client::Backend;
use wayland_client::{
    event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_data_device::{self as device, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self as offer, WlDataOffer},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
    },
    Connection, Dispatch, Proxy, QueueHandle,
};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

const FILES: &str = "text/uri-list";

pub enum Drag {
    /// Files are over one of the windows, or no longer.
    Over(bool),
    Dropped(Vec<PathBuf>),
}

type Tell = Arc<dyn Fn(Drag) + Send + Sync>;

struct State {
    tell: Tell,
    /// The newest offer, and whether it has files.
    offer: Option<(WlDataOffer, bool)>,
    over: bool,
}

/// Listens on the connection of winit, so it has to be dropped before that ends.
pub struct Drops(Arc<AtomicBool>, Option<JoinHandle<()>>);

impl Drop for Drops {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
        let _ = self.1.take().map(JoinHandle::join);
    }
}

pub fn listen(of: &impl HasDisplayHandle, tell: impl Fn(Drag) + Send + Sync + 'static) -> Option<Drops> {
    let RawDisplayHandle::Wayland(d) = of.display_handle().ok()?.as_raw() else { return None };
    // SAFETY: a valid display, which outlives the thread below.
    let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) });
    let stop = Arc::new(AtomicBool::new(false));
    let (stopped, tell) = (stop.clone(), Arc::new(tell));
    let thread = std::thread::Builder::new().name("drops".into()).spawn(move || {
        if let Err(e) = run(&conn, tell, &stopped) {
            eprintln!("files cannot be dropped here: {e:#}");
        }
    });
    Some(Drops(stop, Some(thread.ok()?)))
}

fn run(conn: &Connection, tell: Tell, stop: &AtomicBool) -> anyhow::Result<()> {
    let (globals, mut queue) = registry_queue_init::<State>(conn)?;
    let qh = queue.handle();
    let manager: WlDataDeviceManager = globals.bind(&qh, 3..=3, ())?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let device = manager.get_data_device(&seat, &qh, ());
    let mut state = State { tell, offer: None, over: false };
    while !stop.load(Relaxed) {
        queue.dispatch_pending(&mut state)?;
        conn.flush()?;
        let Some(guard) = queue.prepare_read() else { continue };
        let mut p = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid entry.
        if unsafe { libc::poll(&mut p, 1, 200) } > 0 {
            guard.read()?;
        }
    }
    if let Some((o, _)) = state.offer {
        o.destroy();
    }
    device.release();
    conn.flush()?;
    Ok(())
}

impl State {
    fn over(&mut self, over: bool) {
        if std::mem::replace(&mut self.over, over) != over {
            (self.tell)(Drag::Over(over));
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(s: &mut Self, _: &WlDataDevice, e: device::Event, (): &(), conn: &Connection, _: &QueueHandle<Self>) {
        match e {
            device::Event::DataOffer { id } => {
                if let Some((old, _)) = s.offer.replace((id, false)) {
                    old.destroy();
                }
            }
            device::Event::Enter { serial, id: Some(id), .. } => {
                let files = s.offer.as_ref().is_some_and(|(o, files)| *files && o.id() == id.id());
                if files {
                    id.accept(serial, Some(FILES.into()));
                    id.set_actions(DndAction::Copy, DndAction::Copy);
                }
                s.over(files);
            }
            device::Event::Leave => s.over(false),
            device::Event::Drop if s.over => {
                s.over(false);
                let (Some((offer, _)), Ok((from, to))) = (s.offer.take(), std::io::pipe()) else { return };
                offer.receive(FILES.into(), to.as_fd());
                let _ = conn.flush();
                drop(to);
                let (tell, conn) = (s.tell.clone(), conn.clone());
                std::thread::spawn(move || {
                    if let Some(Copied::Files(files)) = understand(FILES, from) {
                        tell(Drag::Dropped(files));
                    }
                    offer.finish();
                    offer.destroy();
                    let _ = conn.flush();
                });
            }
            _ => {}
        }
    }
    event_created_child!(State, WlDataDevice, [device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ())]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(s: &mut Self, o: &WlDataOffer, e: offer::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        if let (offer::Event::Offer { mime_type }, Some((mine, files))) = (e, &mut s.offer) {
            *files |= mine.id() == o.id() && mime_type == FILES;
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
no_events!(WlDataDeviceManager, WlSeat);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>,
    ) {
    }
}
