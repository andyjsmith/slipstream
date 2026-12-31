//! Hands keys and mouse events to Windows.

use super::windows::follow_desktop;
use std::{sync::{mpsc, Mutex}, time::{Duration, Instant}};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};

/// Longer than Windows waits for any program that wants to see input first.
const STUCK: Duration = Duration::from_secs(3);

static QUEUE: Mutex<Option<mpsc::Sender<INPUT>>> = Mutex::new(None);
/// Since when Windows has had the current event.
static BUSY: Mutex<Option<Instant>> = Mutex::new(None);

/// Never waits. Windows can stop taking input from programs until it is restarted, and `SendInput` then does not return.
/// Whoever calls this must go on, above all to lock the computer. `needed` events release something that is held, and are
/// kept for when Windows goes on.
pub fn send(i: INPUT, needed: bool) {
    let stuck = BUSY.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() > STUCK);
    if stuck && !needed {
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let tx = queue.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(&rx));
        std::thread::spawn(watch);
        tx
    });
    let _ = tx.send(i);
}

fn run(rx: &mpsc::Receiver<INPUT>) {
    for i in rx {
        *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        // SAFETY: one valid event of the stated size.
        let go = || unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
        if go() == 0 {
            // Another desktop is shown now, such as the one for signing in.
            follow_desktop();
            go();
        }
        *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Tells once when it is stuck, and once when it goes on.
fn watch() {
    let mut told = false;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let stuck = BUSY.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() > STUCK);
        if stuck != told {
            told = stuck;
            eprintln!("{}", if stuck { "Windows does not take keys and mouse events from programs anymore: restart the computer" } else { "Windows takes keys and mouse events again" });
        }
    }
}
