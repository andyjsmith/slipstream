//! Puts the viewer's fingers on the Windows desktop.

use super::windows::follow_desktop;
use slip_proto::{TouchPhase, MAX_FINGERS};
use std::{collections::BTreeMap, sync::mpsc, time::Duration};
use windows::Win32::{
    Foundation::{POINT, RECT},
    UI::{
        Input::Pointer::{
            InitializeTouchInjection, InjectTouchInput, POINTER_FLAGS, POINTER_FLAG_CANCELED, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
            POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_INFO, POINTER_TOUCH_INFO, TOUCH_FEEDBACK_DEFAULT,
        },
        WindowsAndMessaging::{PT_TOUCH, TOUCH_MASK_CONTACTAREA},
    },
};

/// Windows takes a finger away that it has not heard of for a while, even one that only rests.
const REMIND: Duration = Duration::from_millis(40);

pub enum Event {
    Finger(u8, TouchPhase, (i32, i32)),
    /// All are gone.
    Release,
}

/// Has a thread of its own, because resting fingers need reminders. Ends when the sender is gone.
pub fn start() -> mpsc::Sender<Event> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || run(&rx));
    tx
}

fn run(rx: &mpsc::Receiver<Event>) {
    let mut ready = false;
    let mut told = false;
    let mut down = BTreeMap::<u8, (i32, i32)>::new();
    loop {
        let event = if down.is_empty() { rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected) } else { rx.recv_timeout(REMIND) };
        let event = match event {
            Ok(e) => Some(e),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            // Nothing may stay pressed.
            Err(mpsc::RecvTimeoutError::Disconnected) if down.is_empty() => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Event::Release),
        };
        let rests = POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
        let mut all: BTreeMap<u8, _> = down.iter().map(|(f, at)| (*f, (*at, rests))).collect();
        match event {
            None => {}
            Some(Event::Finger(f, TouchPhase::Down, at)) if down.len() < usize::from(MAX_FINGERS) && !down.contains_key(&f) => {
                down.insert(f, at);
                all.insert(f, (at, POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT));
            }
            Some(Event::Finger(f, TouchPhase::Move, at)) if down.contains_key(&f) => {
                down.insert(f, at);
                all.insert(f, (at, rests));
            }
            Some(Event::Finger(f, phase @ (TouchPhase::Up | TouchPhase::Cancel), _)) => {
                // It leaves where it was last, as Windows wants it.
                let Some(at) = down.remove(&f) else { continue };
                all.insert(f, (at, if phase == TouchPhase::Up { POINTER_FLAG_UP } else { POINTER_FLAG_UP | POINTER_FLAG_CANCELED }));
            }
            Some(Event::Finger(..)) => continue,
            Some(Event::Release) => {
                down.clear();
                all.values_mut().for_each(|(_, flags)| *flags = POINTER_FLAG_UP | POINTER_FLAG_CANCELED);
            }
        }
        if all.is_empty() {
            continue;
        }
        let all: Vec<_> = all.into_iter().map(|(f, (at, flags))| contact(f, at, flags)).collect();
        // SAFETY: plain calls with valid arguments.
        let mut go = |again: bool| unsafe {
            if !ready || again {
                InitializeTouchInjection(MAX_FINGERS.into(), TOUCH_FEEDBACK_DEFAULT)?;
                ready = true;
            }
            InjectTouchInput(&all)
        };
        if go(false).is_err() {
            // Perhaps another desktop is shown now, such as the one for signing in.
            follow_desktop();
            if let Err(e) = go(true) {
                // Windows has lost track of the fingers, so they have to come down anew.
                down.clear();
                if !std::mem::replace(&mut told, true) {
                    eprintln!("Windows did not take a touch: {e}");
                }
            }
        }
    }
}

fn contact(finger: u8, (x, y): (i32, i32), flags: POINTER_FLAGS) -> POINTER_TOUCH_INFO {
    POINTER_TOUCH_INFO {
        pointerInfo: POINTER_INFO { pointerType: PT_TOUCH, pointerId: finger.into(), pointerFlags: flags, ptPixelLocation: POINT { x, y }, ..Default::default() },
        touchMask: TOUCH_MASK_CONTACTAREA,
        rcContact: RECT { left: x - 2, top: y - 2, right: x + 2, bottom: y + 2 },
        ..Default::default()
    }
}
