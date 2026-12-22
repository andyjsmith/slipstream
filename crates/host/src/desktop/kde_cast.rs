//! More screens on KDE, through KWin's own protocol. The desktop file that the session writes asks KWin for access.

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
    },
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols_plasma::screencast::v1::client::{
    zkde_screencast_stream_unstable_v1::{Event, ZkdeScreencastStreamUnstableV1 as Stream},
    zkde_screencast_unstable_v1::{Pointer, ZkdeScreencastUnstableV1 as Manager},
};

#[derive(Default)]
struct State {
    outputs: HashMap<u32, (WlOutput, String)>,
    /// What came of the stream asked for last.
    answer: Option<Result<u32, String>>,
}

pub struct Cast {
    queue: EventQueue<State>,
    state: State,
    manager: Manager,
}

/// A virtual screen. KWin removes it once this is dropped.
pub struct Extra {
    /// KWin's name for it.
    pub name: String,
    screen: Stream,
    picture: Option<Stream>,
}

impl Drop for Extra {
    fn drop(&mut self) {
        self.picture.iter().for_each(|p| p.close());
        self.screen.close();
        if let Some(c) = self.screen.backend().upgrade() {
            let _ = c.flush();
        }
    }
}

impl Cast {
    pub fn open() -> Result<Self> {
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let manager = globals.bind::<Manager, _, _>(&queue.handle(), 2..=4, ()).context("KWin does not offer more screens")?;
        let mut state = State::default();
        globals.contents().with_list(|list| {
            for g in list.iter().filter(|g| g.interface == "wl_output" && g.version >= 4) {
                state.add(globals.registry(), g.name, &queue.handle());
            }
        });
        queue.roundtrip(&mut state)?;
        Ok(Self { queue, state, manager })
    }

    /// Adds a screen. Its size and rate can be changed before [`Cast::picture`] asks for what it shows.
    pub fn add(&mut self, name: &str, (w, h): (u32, u32)) -> Result<Extra> {
        let screen = self.manager.stream_virtual_output(
            name.into(), w as i32, h as i32, 1.0, Pointer::Hidden.into(), &self.queue.handle(), (),
        );
        let mut new = Extra { name: format!("Virtual-{name}"), screen, picture: None };
        self.node()?;
        // The real graphics backend and the one without a screen name it differently.
        let found = self.state.outputs.values().find(|o| o.1.ends_with(name)).context("KWin did not add a screen")?;
        new.name = found.1.clone();
        Ok(new)
    }

    /// The PipeWire node with the pictures of this screen.
    pub fn picture(&mut self, of: &mut Extra) -> Result<u32> {
        let output = self.state.outputs.values().find(|o| o.1 == of.name).context("the screen is gone")?;
        of.picture = Some(self.manager.stream_output(&output.0, Pointer::Metadata.into(), &self.queue.handle(), ()));
        self.node()
    }

    fn node(&mut self) -> Result<u32> {
        self.state.answer = None;
        // KWin answers every request, so this ends.
        loop {
            match self.state.answer.take() {
                Some(Ok(node)) => {
                    // The names of new screens may come a little later.
                    self.queue.roundtrip(&mut self.state)?;
                    self.queue.roundtrip(&mut self.state)?;
                    return Ok(node);
                }
                Some(Err(why)) => bail!("KWin did not share a screen: {why}"),
                None => self.queue.blocking_dispatch(&mut self.state)?,
            };
        }
    }
}

impl State {
    fn add(&mut self, registry: &WlRegistry, name: u32, qh: &QueueHandle<Self>) {
        self.outputs.insert(name, (registry.bind::<WlOutput, _, _>(name, 4, qh, name), String::new()));
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(s: &mut Self, r: &WlRegistry, e: wl_registry::Event, _: &GlobalListContents, _: &Connection, qh: &QueueHandle<Self>) {
        match e {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" && version >= 4 => s.add(r, name, qh),
            wl_registry::Event::GlobalRemove { name } => {
                if let Some((o, _)) = s.outputs.remove(&name) {
                    o.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(s: &mut Self, _: &WlOutput, e: wl_output::Event, id: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let (wl_output::Event::Name { name }, Some(o)) = (e, s.outputs.get_mut(id)) {
            o.1 = name;
        }
    }
}

impl Dispatch<Stream, ()> for State {
    fn event(s: &mut Self, _: &Stream, e: Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            Event::Created { node } => s.answer = Some(Ok(node)),
            Event::Failed { error } => s.answer = Some(Err(error)),
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(State: ignore Manager);
