//! The clipboard of an X server, which is a conversation with the program that owns what was copied.

use crate::{data, kinds_for, newest, understand, wanted, Changed, Copied, Incoming, Look, MAX_IMAGE, TICK};
use anyhow::Result;
use std::{cell::RefCell, collections::VecDeque, time::{Duration, Instant}};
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
    Atoms: AtomsCookie { CLIPBOARD, TARGETS, INCR, SLIP_DATA, }
}

/// Something too long for one message, on its way to a program that takes it in pieces.
struct Sending {
    to: Window,
    property: Atom,
    kind: Atom,
    data: Vec<u8>,
    sent: usize,
    since: Instant,
}

/// Something on its way from the owner.
#[derive(Default)]
struct Reading {
    /// Names still to try, the first of which was asked for.
    kinds: VecDeque<&'static str>,
    pieces: Option<Vec<u8>>,
    /// The window that gets the answers.
    to: Window,
    /// When the owner took the clipboard, which it repeats in its first answer.
    since: Timestamp,
}

/// The clipboard may change hands again before the last owner has answered. Late answers must not mix with the new ones, so
/// each time another of these windows asks. With only one, XFCE's clipboard manager, which takes over whatever is copied,
/// sometimes never sent an image while the program that had copied it was still sending its own.
const READERS: usize = 8;

pub fn run(mut incoming: Incoming, changed: Changed, look: Look) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    conn.xfixes_query_version(5, 0)?.reply()?;
    conn.prefetch_maximum_request_bytes();
    let a = Atoms::new(&conn)?.reply()?;
    let atom = |name: &str| -> Result<Atom> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let mut rounds = 0;
    let root = conn.setup().roots[screen].root;
    let window = || -> Result<Window> {
        let (id, aux) = (conn.generate_id()?, CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE));
        conn.create_window(COPY_DEPTH_FROM_PARENT, id, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &aux)?;
        Ok(id)
    };
    let me = window()?;
    let readers = (0..READERS).map(|_| window()).collect::<Result<Vec<_>>>()?;
    conn.xfixes_select_selection_input(me, a.CLIPBOARD, SelectionEventMask::SET_SELECTION_OWNER)?;
    let mut mine: Option<(Copied, Vec<Atom>)> = None;
    let last: RefCell<Option<Copied>> = RefCell::default();
    let mut reading = Reading::default();
    let mut sending: Vec<Sending> = vec![];
    // Someone else's that was not read yet, and since when it is theirs.
    let mut unread = (look.old && conn.get_selection_owner(a.CLIPBOARD)?.reply()?.owner != NONE).then_some(CURRENT_TIME);
    let ask = |r: &Reading, kind| conn.convert_selection(r.to, a.CLIPBOARD, kind, a.SLIP_DATA, CURRENT_TIME);
    // Reading the property also asks for the next piece.
    let answer = |to| conn.get_property(true, to, a.SLIP_DATA, AtomEnum::ANY, 0, (MAX_IMAGE / 4 + 1) as u32);
    let arrived = |r: &mut Reading, buf: Vec<u8>, mine: Option<&Copied>| -> Result<()> {
        let kind = r.kinds.pop_front().unwrap_or_default();
        match understand(kind, &buf[..]) {
            Some(c) => {
                r.kinds.clear();
                // Some programs claim the clipboard over and over. The same files may have other contents now.
                if mine != Some(&c) && (last.borrow().as_ref() != Some(&c) || matches!(c, Copied::Files(_))) {
                    last.replace(Some(c.clone()));
                    changed(c);
                }
            }
            None => {
                if let Some(next) = r.kinds.front() {
                    ask(r, atom(next)?)?;
                }
            }
        }
        Ok(())
    };
    while let Ok(new) = newest(&mut incoming) {
        if let Some(c) = new {
            let kinds = kinds_for(&c).iter().map(|k| atom(k)).collect::<Result<_>>()?;
            (mine, unread) = (Some((c, kinds)), None);
            last.take();
            conn.set_selection_owner(me, a.CLIPBOARD, CURRENT_TIME)?;
        }
        if unread.is_some() && look.now() {
            rounds += 1;
            reading = Reading { to: readers[rounds % READERS], since: unread.take().unwrap_or(CURRENT_TIME), ..Default::default() };
            conn.convert_selection(reading.to, a.CLIPBOARD, a.TARGETS, a.SLIP_DATA, reading.since)?;
        }
        conn.flush()?;
        while let Some(e) = conn.poll_for_event()? {
            match e {
                Event::XfixesSelectionNotify(e) if e.owner != me && e.owner != NONE => {
                    unread = Some(e.timestamp);
                    reading = Reading::default();
                }
                Event::XfixesSelectionNotify(_) => unread = None,
                // Too late. Taking it lets the program finish.
                Event::SelectionNotify(e) if e.requestor != reading.to => {
                    if e.property != NONE && readers.contains(&e.requestor) {
                        conn.delete_property(e.requestor, e.property)?;
                    }
                }
                Event::PropertyNotify(e) if e.window != reading.to && e.state == Property::NEW_VALUE => {
                    if readers.contains(&e.window) {
                        conn.delete_property(e.window, e.atom)?;
                    }
                }
                Event::SelectionNotify(e) if e.target == a.TARGETS && e.property == NONE && e.time != reading.since => {}
                Event::SelectionNotify(e) if e.target == a.TARGETS => {
                    (reading.kinds, reading.pieces) = Default::default();
                    if e.property == NONE {
                        // Very old programs cannot say what they have.
                        reading.kinds.push_back("UTF8_STRING");
                    } else {
                        let names: Vec<_> = answer(reading.to)?.reply()?.value32().into_iter().flatten().take(200).map(|t| conn.get_atom_name(t)).collect::<Result<_, _>>()?;
                        let names: Vec<_> = names.into_iter().filter_map(|n| Some(String::from_utf8_lossy(&n.reply().ok()?.name).into_owned())).collect();
                        reading.kinds = wanted(&names).into();
                    }
                    if let Some(first) = reading.kinds.front() {
                        ask(&reading, atom(first)?)?;
                    }
                }
                Event::SelectionNotify(e) => {
                    // The answer to a question that is no longer of interest.
                    if reading.kinds.front().map(|k| atom(k)).transpose()? != Some(e.target) {
                        continue;
                    }
                    let mine = mine.as_ref().map(|m| &m.0);
                    if e.property == NONE {
                        arrived(&mut reading, vec![], mine)?;
                        continue;
                    }
                    let r = answer(reading.to)?.reply()?;
                    if r.type_ == a.INCR { reading.pieces = Some(vec![]) } else { arrived(&mut reading, r.value, mine)? }
                }
                Event::PropertyNotify(e) if e.state == Property::NEW_VALUE && reading.pieces.is_some() => {
                    let r = answer(reading.to)?.reply()?;
                    if r.value.is_empty() {
                        let all = reading.pieces.take().unwrap_or_default();
                        arrived(&mut reading, all, mine.as_ref().map(|m| &m.0))?;
                    } else if let Some(p) = reading.pieces.as_mut().filter(|p| p.len() <= MAX_IMAGE) {
                        p.extend(r.value);
                    }
                }
                Event::PropertyNotify(e) if e.state == Property::DELETE => {
                    let Some(i) = sending.iter().position(|s| (s.to, s.property) == (e.window, e.atom)) else { continue };
                    let s = &mut sending[i];
                    let piece = &s.data[s.sent..(s.sent + (256 << 10)).min(s.data.len())];
                    // The end is a piece without anything in it. The program may also be gone.
                    let ok = conn.change_property8(PropMode::REPLACE, s.to, s.property, s.kind, piece)?.check().is_ok();
                    (s.sent, s.since) = (s.sent + piece.len(), Instant::now());
                    if piece.is_empty() || !ok {
                        sending.swap_remove(i);
                    }
                }
                Event::SelectionRequest(e) => {
                    // Very old programs name no property.
                    let property = if e.property == NONE { e.target } else { e.property };
                    let known = mine.as_ref().and_then(|(c, kinds)| Some((c, kinds_for(c)[kinds.iter().position(|k| *k == e.target)?])));
                    let ok = if e.target == a.TARGETS {
                        let list: Vec<_> = [a.TARGETS].into_iter().chain(mine.iter().flat_map(|m| m.1.clone())).collect();
                        conn.change_property32(PropMode::REPLACE, e.requestor, property, AtomEnum::ATOM, &list)?.check().is_ok()
                    } else if let Some((c, kind)) = known {
                        let data = data(c, kind);
                        if data.len() + 64 < conn.maximum_request_bytes() {
                            conn.change_property8(PropMode::REPLACE, e.requestor, property, e.target, &data)?.check().is_ok()
                        } else {
                            let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                            let ok = conn.change_window_attributes(e.requestor, &watch)?.check().is_ok()
                                && conn.change_property32(PropMode::REPLACE, e.requestor, property, a.INCR, &[data.len() as u32])?.check().is_ok();
                            sending.push(Sending { to: e.requestor, property, kind: e.target, data, sent: 0, since: Instant::now() });
                            ok
                        }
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
            conn.flush()?;
        }
        sending.retain(|s| s.since.elapsed() < Duration::from_secs(10));
        // Pieces come and go one by one, and each would wait here.
        std::thread::sleep(if sending.is_empty() && reading.pieces.is_none() { TICK } else { Duration::from_millis(1) });
    }
    Ok(())
}
