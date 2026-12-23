//! Plays the host's sound.

use crate::play::play;
use slip_proto::jitter::Jitter;
use std::{sync::{Arc, Condvar, Mutex, MutexGuard}, time::Duration};

/// The sound that waits to be played, and whether nobody wants it any longer.
#[derive(Default)]
struct State(Jitter, bool);

#[derive(Default, Clone)]
pub(crate) struct Shared(Arc<(Mutex<State>, Condvar)>);

pub(crate) struct Locked<'a>(MutexGuard<'a, State>);
impl std::ops::Deref for Locked<'_> {
    type Target = Jitter;
    fn deref(&self) -> &Jitter {
        &self.0 .0
    }
}
impl std::ops::DerefMut for Locked<'_> {
    fn deref_mut(&mut self) -> &mut Jitter {
        &mut self.0 .0
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn jitter(&self) -> Locked<'_> {
        Locked(self.state())
    }
    pub(crate) fn over(&self) -> bool {
        self.state().1
    }
    /// Waits for something to play. False when there never will be.
    fn wait(&self) -> bool {
        !self.0 .1.wait_while(self.state(), |s| s.0.is_empty() && !s.1).unwrap_or_else(|e| e.into_inner()).1
    }
}

/// Plays on a thread of its own until dropped.
pub struct Player(Shared);

pub fn start() -> Player {
    let shared = Shared::default();
    let s = shared.clone();
    if let Err(e) = std::thread::Builder::new().name("sound".into()).spawn(move || play_all(&s)) {
        eprintln!("no sound: {e}");
    }
    Player(shared)
}

impl Player {
    /// Plays sound from a connection until it closes.
    pub async fn feed(&self, conn: &slip_net::quinn::Connection) {
        // Every host counts its packets from its own start.
        *self.0.jitter() = Jitter::default();
        while let Ok(d) = conn.read_datagram().await {
            if let Some((seq, samples)) = slip_proto::audio::decode(&d) {
                self.0.jitter().push(seq, &samples);
                self.0 .0 .1.notify_one();
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.0.state().1 = true;
        self.0 .0 .1.notify_one();
    }
}

fn play_all(shared: &Shared) {
    let mut complained = false;
    // The device is open only while there is something to hear: an open one keeps a computer awake, and reopening
    // picks up a newly plugged-in headset.
    while shared.wait() {
        match play(shared) {
            Ok(()) => complained = false,
            Err(e) => {
                if !std::mem::replace(&mut complained, true) {
                    eprintln!("cannot play sound: {e:#}");
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}
