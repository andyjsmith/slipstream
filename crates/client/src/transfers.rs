//! Files and images on their way between the two computers.

use crate::link::{lock, Emit, Event, Shared, Transfer};
use anyhow::{bail, ensure, Result};
use slip_net::{quinn::{Connection, RecvStream, SendStream}, transfer::{self, as_is, Listing}};
use slip_proto::{Accepts, Opening, MAX_COPIED, MAX_IMAGE};
use std::{
    path::PathBuf,
    sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::{sync::mpsc::UnboundedReceiver, task::{AbortHandle, JoinSet}};

/// Something for the remote computer.
pub enum Give {
    /// An image that was copied, as a PNG file.
    Image(Arc<[u8]>),
    /// Files and folders that were copied.
    Copied(Vec<PathBuf>),
    /// Files and folders for the downloads there.
    Dropped(Vec<PathBuf>),
    /// Text was copied, which goes by another way. What was copied before is of no use now.
    Outdated,
    /// Ends this transfer.
    Cancel(u64),
}

/// What is known once somebody has looked at the files.
#[derive(Default)]
struct State {
    about: OnceLock<(String, u64)>,
    done: AtomicU64,
}

pub(crate) struct Running {
    id: u64,
    sending: bool,
    dropped: bool,
    state: Arc<State>,
    task: AbortHandle,
}

impl Running {
    fn now(&self) -> Option<Transfer> {
        let (name, total) = self.state.about.get()?.clone();
        Some(Transfer { id: self.id, name, sending: self.sending, dropped: self.dropped, done: self.state.done.load(Relaxed), total })
    }
    fn ended(&self, error: Option<String>, emit: &Emit) {
        self.task.abort();
        let unknown = Transfer { id: self.id, name: String::new(), sending: self.sending, dropped: self.dropped, done: 0, total: 0 };
        emit(Event::TransferEnded { transfer: self.now().unwrap_or(unknown), error });
    }
}

/// Tells about those that were not done when the connection ended.
pub(crate) fn broke_off(running: Vec<Running>, emit: &Emit) {
    running.iter().for_each(|r| r.ended(Some("The connection was lost.".into()), emit));
}

enum Done {
    Sent,
    Image(Vec<u8>),
    Files(Vec<PathBuf>),
}

pub(crate) async fn run(
    conn: &Connection, shared: &Shared, accepts: &Mutex<Accepts>, gives: &mut UnboundedReceiver<Give>,
    mut arriving: UnboundedReceiver<(Opening, SendStream, RecvStream)>, running: &mut Vec<Running>, emit: &Emit,
) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut tasks = JoinSet::<(u64, Result<Done>)>::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Only the newest thing that was copied counts, in each direction.
    let replace = |running: &mut Vec<Running>, sending: bool| {
        running.retain(|r| {
            let old = r.sending == sending && !r.dropped;
            if old {
                r.ended(None, emit);
            }
            !old
        });
    };
    loop {
        tokio::select! {
            Some(g) = gives.recv() => {
                let can = *lock(accepts);
                let dropped = matches!(g, Give::Dropped(_));
                match g {
                    Give::Cancel(id) => {
                        running.retain(|r| {
                            if r.id == id {
                                r.ended(None, emit);
                            }
                            r.id != id
                        });
                        continue;
                    }
                    Give::Dropped(_) if !can.drops => {
                        emit(Event::Notice("This host does not take files.".into()));
                        continue;
                    }
                    Give::Dropped(_) => {}
                    _ => replace(running, true),
                }
                let (id, state, conn) = (NEXT.fetch_add(1, Relaxed), Arc::new(State::default()), conn.clone());
                let s = state.clone();
                let task = match g {
                    Give::Image(png) if can.images => tasks.spawn(async move {
                        let r = async {
                            ensure!(png.len() <= MAX_IMAGE, "the image is larger than {} MB", MAX_IMAGE >> 20);
                            transfer::send_image(&conn, &png).await
                        };
                        (id, r.await.map(|()| Done::Sent))
                    }),
                    Give::Copied(paths) | Give::Dropped(paths) if can.files || dropped => tasks.spawn(async move {
                        let r = async {
                            let most = if dropped { u64::MAX } else { MAX_COPIED };
                            let l = Listing::look_up(paths, dropped, most, as_is).await?;
                            let _ = s.about.set((transfer::title(&l.files), l.total));
                            transfer::send(&conn, l, &s.done, as_is).await
                        };
                        (id, r.await.map(|()| Done::Sent))
                    }),
                    _ => continue,
                };
                running.push(Running { id, sending: true, dropped, state, task });
            }
            Some((what, mut tx, mut rx)) = arriving.recv() => {
                replace(running, false);
                let (id, state) = (NEXT.fetch_add(1, Relaxed), Arc::new(State::default()));
                let (s, shelf, wanted) = (state.clone(), shared.shelf.clone(), shared.offers.copies.load(Relaxed));
                let task = tasks.spawn(async move {
                    let r = async {
                        ensure!(wanted, "the viewer does not share its clipboard");
                        match what {
                            Opening::Image => transfer::receive_image(&mut rx).await.map(Done::Image),
                            Opening::Files(files) if !files.dropped => {
                                let total = files.list.iter().filter_map(|f| f.size).fold(0, u64::saturating_add);
                                let _ = s.about.set((transfer::title(&files), total));
                                let into = move || shelf.place(&transfer::cache_folder()?);
                                transfer::receive(&mut rx, files, into, &s.done, as_is).await.map(Done::Files)
                            }
                            _ => bail!("the viewer does not take this"),
                        }
                    };
                    let r = r.await;
                    transfer::answer(&mut tx, &r).await;
                    (id, r)
                });
                running.push(Running { id, sending: false, dropped: false, state, task });
            }
            Some(r) = tasks.join_next() => {
                // Those that were ended are no longer in the list.
                let Ok((id, r)) = r else { continue };
                let Some(i) = running.iter().position(|r| r.id == id) else { continue };
                let was = running.remove(i);
                let error = match r {
                    Ok(Done::Image(png)) => {
                        emit(Event::CopiedImage(png));
                        None
                    }
                    Ok(Done::Files(files)) => {
                        emit(Event::CopiedFiles(files));
                        None
                    }
                    Ok(Done::Sent) => None,
                    Err(e) => Some(format!("{e:#}")),
                };
                was.ended(error, emit);
            }
            _ = tick.tick(), if !running.is_empty() => {
                running.iter().filter_map(Running::now).for_each(|t| emit(Event::Transfer(t)));
            }
        }
    }
}
