//! The viewer's microphone and printer, as this side sees them. What the desktop's programs get to see of them depends on
//! the system: see `printer.rs`, `usb.rs` and [`crate::native::microphone`].

use anyhow::{ensure, Context, Result};
use slip_net::quinn::Connection;
use slip_proto::{jitter::Jitter, Offer, Opening, PrintJob, MAX_DOCUMENT};
use std::{sync::{Condvar, Mutex, MutexGuard}, time::Duration};
use tokio::sync::watch;

/// The microphone of the viewer that is connected, if it shares one.
pub struct Microphone {
    offered: Mutex<bool>,
    changed: Condvar,
    sound: Mutex<Jitter>,
    /// Whether a program records at the moment.
    pub recording: watch::Sender<bool>,
}

impl Microphone {
    pub fn new() -> Self {
        Self { offered: Mutex::new(false), changed: Condvar::new(), sound: Mutex::default(), recording: watch::Sender::new(false) }
    }

    fn offered(&self) -> MutexGuard<'_, bool> {
        self.offered.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sound(&self) -> MutexGuard<'_, Jitter> {
        self.sound.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn offer(&self, on: bool) {
        if std::mem::replace(&mut *self.offered(), on) != on {
            // Every viewer counts its packets from its own start.
            *self.sound() = Jitter::default();
            self.changed.notify_all();
            // A virtual machine may have been recording all along.
            self.recording.send_modify(|_| ());
        }
    }

    /// Whether a program records what the viewer shares.
    pub fn in_use(&self) -> bool {
        *self.offered() && *self.recording.borrow()
    }

    pub fn heard(&self, packet: &[u8]) {
        if let (Some((seq, samples)), true) = (slip_proto::audio::decode(packet), *self.recording.borrow()) {
            self.sound().push(seq, &samples);
        }
    }

    #[cfg(any(windows, test))]
    pub fn is_offered(&self) -> bool {
        *self.offered()
    }

    /// Takes sound out, silence if there is none.
    pub fn pull(&self, samples: &mut [i16]) {
        self.sound().pull(samples);
    }

    pub fn set_recording(&self, on: bool) {
        self.recording.send_if_modified(|was| std::mem::replace(was, on) != on);
    }

    /// Shows programs a microphone whenever there is one. Does not return unless that fails.
    #[cfg(target_os = "linux")]
    pub fn run(&self) -> Result<()> {
        loop {
            drop(self.changed.wait_while(self.offered(), |on| !*on).unwrap_or_else(|e| e.into_inner()));
            let ended = crate::native::microphone(self);
            self.recording.send_replace(false);
            ended?;
        }
    }
}

#[cfg(target_os = "macos")]
impl Microphone {
    /// As above, but the audio server may be restarted at any time, for example to update the driver.
    pub fn run(&self) -> Result<()> {
        loop {
            drop(self.changed.wait_while(self.offered(), |on| !*on).unwrap_or_else(|e| e.into_inner()));
            let ended = crate::native::microphone(self);
            self.set_recording(false);
            if let Err(e) = ended {
                eprintln!("no microphone: {e:#}");
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

#[cfg(windows)]
impl Microphone {
    /// As above, with a driver that the user may install at any time.
    pub fn run(&self) -> Result<()> {
        loop {
            drop(self.changed.wait_while(self.offered(), |on| !*on).unwrap_or_else(|e| e.into_inner()));
            let start = std::time::Instant::now();
            let ended = crate::usb::attach(&crate::usb_microphone::DEVICE).and_then(|driver| crate::usb_microphone::run(driver, self));
            self.set_recording(false);
            if let Err(e) = ended {
                eprintln!("no microphone: {e:#}");
                // Somebody may have unplugged it in Windows. Then it comes back, but not over and over.
                if start.elapsed() < Duration::from_secs(10) {
                    drop(self.changed.wait_while(self.offered(), |on| *on).unwrap_or_else(|e| e.into_inner()));
                }
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl crate::native::Microphone for Microphone {
    fn fill(&self, samples: &mut [i16]) {
        self.pull(samples);
    }
    fn recording(&self, on: bool) {
        self.set_recording(on);
    }
    fn wanted(&self) -> bool {
        *self.offered()
    }
}

/// Why a document was not printed.
#[cfg_attr(windows, allow(dead_code))]
pub enum NotPrinted {
    /// There is no viewer with a printer. There may be one later.
    NoPrinter,
    Failed(anyhow::Error),
}

/// Sends a PDF file to the viewer's printer. Returns once the viewer has passed it on.
#[cfg_attr(windows, allow(dead_code))]
pub async fn print(to: Option<(Connection, Offer)>, title: &str, document: &[u8]) -> Result<(), NotPrinted> {
    let Some((conn, _)) = to.filter(|(_, o)| o.printer) else { return Err(NotPrinted::NoPrinter) };
    let send = async {
        ensure!(document.len() <= MAX_DOCUMENT, "the document is too large");
        let (mut tx, mut rx) = slip_net::open_stream(&conn).await?;
        slip_net::write_msg(&mut tx, &Opening::Print(PrintJob { title: title.chars().filter(|c| !c.is_control()).take(200).collect() })).await?;
        tx.write_all(document).await?;
        tx.finish()?;
        let answer = tokio::time::timeout(Duration::from_secs(120), slip_net::read_msg::<Result<(), String>>(&mut rx));
        answer.await.context("the viewer did not say whether it was printed")??.context("the viewer did not take it")?.map_err(anyhow::Error::msg)
    };
    send.await.map_err(NotPrinted::Failed)
}
