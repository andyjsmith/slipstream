//! The clipboard of an X server, which is a conversation with the program that owns the text.

use crate::{clean, newest, Changed, Incoming, MAX_TEXT, TICK};
use anyhow::Result;
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::*,
        Event,
    },
    wrapper::ConnectionExt as _,
    COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE,
};

x11rb::atom_manager! {
    Atoms: AtomsCookie { CLIPBOARD, UTF8_STRING, TARGETS, INCR, SLIP_TEXT, TEXT_PLAIN: b"text/plain;charset=utf-8", }
}

pub fn run(mut incoming: Incoming, changed: Changed) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    conn.xfixes_query_version(5, 0)?.reply()?;
    conn.prefetch_maximum_request_bytes();
    let a = Atoms::new(&conn)?.reply()?;
    let me = conn.generate_id()?;
    let root = conn.setup().roots[screen].root;
    let aux = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    conn.create_window(COPY_DEPTH_FROM_PARENT, me, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &aux)?;
    conn.xfixes_select_selection_input(me, a.CLIPBOARD, SelectionEventMask::SET_SELECTION_OWNER)?;
    let mut mine = String::new();
    let mut last = String::new();
    // A long text arriving in pieces.
    let mut pieces: Option<Vec<u8>> = None;
    let mut arrived = |buf: Vec<u8>, mine: &str| {
        if let Some(t) = clean(buf).filter(|t| *t != last && *t != mine) {
            last.clone_from(&t);
            changed(t);
        }
    };
    while let Ok(new) = newest(&mut incoming) {
        if let Some(t) = new {
            mine = t;
            conn.set_selection_owner(me, a.CLIPBOARD, CURRENT_TIME)?;
        }
        conn.flush()?;
        while let Some(e) = conn.poll_for_event()? {
            match e {
                Event::XfixesSelectionNotify(e) if e.owner != me && e.owner != NONE => {
                    pieces = None;
                    conn.convert_selection(me, a.CLIPBOARD, a.UTF8_STRING, a.SLIP_TEXT, e.timestamp)?;
                }
                Event::SelectionNotify(e) if e.property != NONE => {
                    let r = conn.get_property(true, me, a.SLIP_TEXT, AtomEnum::ANY, 0, MAX_TEXT as u32)?.reply()?;
                    // Reading the property also asks for the first piece.
                    if r.type_ == a.INCR { pieces = Some(vec![]) } else { arrived(r.value, &mine) }
                }
                Event::PropertyNotify(e) if e.window == me && e.state == Property::NEW_VALUE && pieces.is_some() => {
                    let r = conn.get_property(true, me, a.SLIP_TEXT, AtomEnum::ANY, 0, MAX_TEXT as u32)?.reply()?;
                    if r.value.is_empty() {
                        arrived(pieces.take().unwrap_or_default(), &mine);
                    } else if let Some(p) = pieces.as_mut().filter(|p| p.len() <= MAX_TEXT) {
                        p.extend(r.value);
                    }
                }
                Event::SelectionRequest(e) => {
                    // Very old programs name no property.
                    let property = if e.property == NONE { e.target } else { e.property };
                    let fits = mine.len() + 64 < conn.maximum_request_bytes();
                    let ok = if e.target == a.TARGETS {
                        let list = [a.TARGETS, a.UTF8_STRING, a.TEXT_PLAIN];
                        conn.change_property32(PropMode::REPLACE, e.requestor, property, AtomEnum::ATOM, &list)?.check().is_ok()
                    } else if fits && (e.target == a.UTF8_STRING || e.target == a.TEXT_PLAIN) {
                        conn.change_property8(PropMode::REPLACE, e.requestor, property, e.target, mine.as_bytes())?.check().is_ok()
                    } else {
                        false
                    };
                    let reply = SelectionNotifyEvent {
                        response_type: SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: e.time,
                        requestor: e.requestor,
                        selection: e.selection,
                        target: e.target,
                        property: if ok { property } else { NONE },
                    };
                    conn.send_event(false, e.requestor, EventMask::NO_EVENT, reply)?;
                    conn.flush()?;
                }
                _ => {}
            }
        }
        std::thread::sleep(TICK);
    }
    Ok(())
}
