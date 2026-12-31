//! The connection: reaching the host, logging in, and connecting again whenever the line breaks.

use crate::{camera::{self, Camera}, hosts::{self, Hosts}, microphone, print, sound, transfers::{self, Give}, usb};
use anyhow::{bail, ensure, Context, Result};
use slip_net::{Frame, quinn::{Connection, ConnectionError, RecvStream, SendStream}, write_msg, Client, Dialed, OtherVersion, PairingKey, Refused, WrongHost};
use slip_proto::{Accepts, Auth, ClientHello, ClientMsg, CursorImage, RejectKind, ScreenMode, Offer, Opening, PrintJob, ServerMsg, Settings, StreamInfo, TouchPhase, Warning, MAX_DOCUMENT, MAX_SCREENS};
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender}, oneshot};

/// Where to connect, and as whom.
#[derive(Clone, Default)]
pub struct Target {
    pub address: String,
    pub user: String,
    pub password: String,
    /// Takes the place of an account, and tells how to recognize the host.
    pub key: Option<PairingKey>,
    /// How to recognize the host, if that is known from elsewhere.
    pub fingerprint: Option<[u8; 32]>,
    /// Do not ask about hosts never seen before.
    pub accept_new: bool,
    /// Look the host up among the known ones, and keep it there once it let us in.
    pub remember: bool,
}

/// News about one screen's picture.
pub enum Update {
    /// A frame, and when it arrived.
    Frame(Frame, Instant),
    /// Frames of a new connection follow.
    Restart,
    /// There is no desktop to show any longer.
    Clear,
}

/// Takes the updates of one screen, on the network's thread. False means that nobody watches it now.
pub type Watcher = Box<dyn Fn(Update) -> bool + Send>;

/// What the window has to show or ask.
#[derive(Debug)]
pub enum Event {
    Status(String),
    /// The host is new, or not the one that was there before. Needs [`Answer::Trust`].
    Trust { fingerprint: [u8; 32], changed: bool },
    /// Needs [`Answer::Login`].
    Login { wrong: Option<String> },
    Connected(StreamInfo),
    Lost,
    /// Someone ended this on purpose. Needs [`Answer::Again`].
    /// Ended on purpose, in words; the flag is true if another viewer took over.
    Ask(String, bool),
    Ended(String),
    Cursor(Option<CursorImage>),
    Clipboard(String),
    /// An image was copied there. This is a PNG file.
    CopiedImage(Vec<u8>),
    /// Files were copied there, and are here now. They stay for a while.
    CopiedFiles(Vec<PathBuf>),
    /// Files are on their way. Comes often.
    Transfer(Transfer),
    /// They arrived, or did not, for this reason. There is no [`Event::Transfer`] before it if that was quick.
    TransferEnded { transfer: Transfer, error: Option<String> },
    /// Which devices the host can use.
    Accepts(Accepts),
    /// What makes the desktop slow or awkward, in place of what was said before.
    Warnings(Vec<Warning>),
    /// A program there started or stopped to record from the microphone.
    Recording(bool),
    /// A program there started or stopped to film with the camera.
    Filming(bool),
    /// Something about a device went wrong, or a document arrived.
    Notice(String),
    /// A USB device is attached to the remote computer now, or no longer. With a reason if that was not asked for.
    Usb(String, bool, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    /// For [`Give::Cancel`].
    pub id: u64,
    /// The name of a file, and how many others there are.
    pub name: String,
    pub sending: bool,
    /// They go to the downloads there, and not on the clipboard.
    pub dropped: bool,
    pub done: u64,
    pub total: u64,
}

pub enum Answer {
    Trust,
    Login { user: String, password: String },
    Again,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Trust => "Trust",
            Self::Login { .. } => "Login(..)",
            Self::Again => "Again",
        })
    }
}

/// What the host may use of this computer. Nothing, unless somebody chooses otherwise.
#[derive(Default)]
pub struct Offers {
    /// Checked for every bit of sound, so that nothing is heard once it is off, whatever the host says.
    pub microphone: Arc<AtomicBool>,
    /// Which camera to share, or nothing. Then the one that was found for it, which is checked for every picture.
    camera_name: Mutex<String>,
    camera: Arc<Mutex<Option<Camera>>>,
    /// Images and files copied there come here, which is where the clipboard takes more than text.
    pub copies: AtomicBool,
    printing: Mutex<print::To>,
    /// Names of USB devices on this computer's buses.
    usb: Mutex<Vec<String>>,
    changed: tokio::sync::Notify,
}

impl Offers {
    pub fn set(&self, microphone: bool, printing: print::To, copies: bool) {
        self.microphone.store(microphone, Relaxed);
        self.copies.store(copies, Relaxed);
        *lock(&self.printing) = printing;
        self.changed.notify_one();
    }
    /// Shares the camera with this name, [`camera::ANY`], or none if it is empty.
    pub fn set_camera(&self, name: &str) {
        let mut now = lock(&self.camera_name);
        if *now != name {
            *now = name.into();
            *lock(&self.camera) = None;
            self.changed.notify_one();
        }
    }
    /// Attaches these to the remote computer, and takes all others back.
    pub fn set_usb(&self, devices: Vec<String>) {
        *lock(&self.usb) = devices;
        self.changed.notify_one();
    }
    pub fn printing(&self) -> print::To {
        *lock(&self.printing)
    }
}

/// What the window, the picture threads and the connection have in common.
#[derive(Default)]
pub struct Shared {
    wanted: Mutex<(Settings, Vec<ScreenMode>)>,
    screens: Mutex<[Option<Watcher>; MAX_SCREENS]>,
    feedback: Mutex<Option<UnboundedSender<ClientMsg>>>,
    gives: Mutex<Option<UnboundedSender<Give>>>,
    pub(crate) shelf: slip_net::transfer::Shelf,
    pub rtt_us: AtomicU64,
    /// Texts copied on one side go to the other.
    pub clipboard: AtomicBool,
    /// The host can move its mouse by an amount, as games need. It ignores [`ClientMsg::MouseMotion`] otherwise.
    pub motion: AtomicBool,
    /// Which ones it may use.
    pub offers: Offers,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// What the next connection starts with.
    pub fn want(&self, settings: Settings, screens: Vec<ScreenMode>) {
        *lock(&self.wanted) = (settings, screens);
    }
    pub fn want_settings(&self, settings: Settings) {
        lock(&self.wanted).0 = settings;
    }
    pub fn want_screens(&self, screens: Vec<ScreenMode>) {
        lock(&self.wanted).1 = screens;
    }
    /// Sends one screen's pictures there from now on.
    pub fn show_on(&self, screen: usize, watcher: Option<Watcher>) {
        if let Some(s) = lock(&self.screens).get_mut(screen) {
            *s = watcher;
        }
    }
    /// Messages about pictures, which must not wait behind input.
    pub fn feedback(&self, m: ClientMsg) {
        if let Some(f) = lock(&self.feedback).as_ref() {
            let _ = f.send(m);
        }
    }
    /// Sends files or an image, as far as the host takes them.
    pub fn give(&self, g: Give) {
        if let Some(to) = lock(&self.gives).as_ref() {
            let _ = to.send(g);
        }
    }
    fn to_all(&self, update: impl Fn() -> Update) {
        lock(&self.screens).iter().flatten().for_each(|s| {
            s(update());
        });
    }
}

/// A running connection. Dropping it says goodbye to the host.
pub struct Link {
    pub input: UnboundedSender<ClientMsg>,
    answers: UnboundedSender<Answer>,
    _stop: oneshot::Sender<()>,
    pub task: tokio::task::JoinHandle<()>,
}

impl Link {
    pub fn answer(&self, a: Answer) {
        let _ = self.answers.send(a);
    }
    /// Says goodbye, and returns once nothing more will happen.
    pub async fn close(self) {
        drop(self._stop);
        let _ = self.task.await;
    }
}

pub fn start(target: Target, shared: Arc<Shared>, sound: Arc<sound::Player>, emit: impl Fn(Event) + Send + Sync + 'static) -> Link {
    let (input, input_rx) = unbounded_channel();
    let (feedback_tx, feedback) = unbounded_channel();
    let (answers, answers_rx) = unbounded_channel();
    let (stop, mut stopped) = oneshot::channel::<()>();
    *lock(&shared.feedback) = Some(feedback_tx);
    let (gives_tx, gives) = unbounded_channel();
    *lock(&shared.gives) = Some(gives_tx);
    let known = target.key.as_ref().map(|k| k.fingerprint).or(target.fingerprint);
    let fixed = known.is_some();
    let known = known.or_else(|| target.remember.then(|| Hosts::load().fingerprint(&target.address)).flatten());
    let run = Run { target, known, fixed, changed: false, shared, sound, input: input_rx, feedback, gives, answers: answers_rx, emit: Box::new(emit), conn: None };
    let task = tokio::spawn(async move {
        let mut run = run;
        let ended = tokio::select! {
            r = run.run() => Some(r),
            _ = &mut stopped => None,
        };
        match ended {
            Some(Err(e)) => (run.emit)(Event::Ended(format!("{e:#}"))),
            Some(Ok(())) => {}
            None => {
                if let Some(c) = &run.conn {
                    c.close(slip_net::close::DONE.into(), b"viewer closed");
                    // Lets the goodbye reach the host, so it does not wait for a timeout. It is repeated for whatever the
                    // host still sends, in case the first one gets lost.
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            }
        }
        run.shared.to_all(|| Update::Clear);
    });
    Link { input, answers, _stop: stop, task }
}

struct Run {
    target: Target,
    known: Option<[u8; 32]>,
    /// The host's identity was given from outside, so nobody here can decide to accept another.
    fixed: bool,
    changed: bool,
    shared: Arc<Shared>,
    sound: Arc<sound::Player>,
    input: UnboundedReceiver<ClientMsg>,
    feedback: UnboundedReceiver<ClientMsg>,
    gives: UnboundedReceiver<Give>,
    answers: UnboundedReceiver<Answer>,
    emit: Emit,
    conn: Option<Connection>,
}

impl Run {
    async fn run(&mut self) -> Result<()> {
        let mut first = true;
        loop {
            let client = self.connect(first).await?;
            first = false;
            self.shared.motion.store(true, Relaxed);
            self.shared.to_all(|| Update::Restart);
            (self.emit)(Event::Connected(client.info.clone()));
            let why = self.session(client).await;
            self.conn = None;
            eprintln!("disconnected: {why}");
            let (code, reason) = match &why {
                ConnectionError::ApplicationClosed(c) => {
                    (u32::try_from(c.error_code.into_inner()).ok(), String::from_utf8_lossy(&c.reason).into_owned())
                }
                _ => (None, String::new()),
            };
            match code {
                // Taking the desktop back by itself would start a fight between two viewers.
                Some(slip_net::close::REPLACED) => self.ask_first("Another viewer has taken over this desktop.", true).await?,
                Some(slip_net::close::STOPPED) => self.ask_first(if reason.is_empty() { "Sharing was stopped on the remote desktop." } else { &reason }, false).await?,
                Some(slip_net::close::NOT_ALLOWED) => bail!("{reason}"),
                _ => (self.emit)(Event::Lost),
            }
        }
    }

    async fn answer(&mut self) -> Result<Answer> {
        self.answers.recv().await.context("the window is gone")
    }

    async fn ask_first(&mut self, what: &str, taken: bool) -> Result<()> {
        (self.emit)(Event::Ask(what.into(), taken));
        while !matches!(self.answer().await?, Answer::Again) {}
        (self.emit)(Event::Lost);
        Ok(())
    }

    async fn ask_login(&mut self, wrong: Option<String>) -> Result<()> {
        (self.emit)(Event::Login { wrong });
        loop {
            if let Answer::Login { user, password } = self.answer().await? {
                (self.target.user, self.target.password) = (user, password);
                return Ok(());
            }
        }
    }

    /// Tries until there is a desktop. The first time a host that does not answer is an error; later it is waited for.
    async fn connect(&mut self, first: bool) -> Result<Client> {
        let pause = || tokio::time::sleep(Duration::from_millis(500));
        loop {
            if first {
                (self.emit)(Event::Status(format!("Connecting to {}...", self.target.address)));
            }
            let dialed = match reach(&self.target.address, self.known).await {
                Ok(d) => d,
                Err(e) if e.is::<WrongHost>() && !self.fixed => {
                    (self.known, self.changed) = (None, true);
                    continue;
                }
                Err(e) if first || e.is::<WrongHost>() || e.is::<OtherVersion>() => return Err(e),
                Err(_) => {
                    pause().await;
                    continue;
                }
            };
            // Whenever someone has to be asked the host may stop waiting meanwhile, so it is called again afterward.
            if self.known.is_none() {
                let fingerprint = dialed.fingerprint;
                if self.changed || !self.target.accept_new {
                    drop(dialed);
                    (self.emit)(Event::Trust { fingerprint, changed: self.changed });
                    while !matches!(self.answer().await?, Answer::Trust) {}
                    (self.known, self.changed) = (Some(fingerprint), false);
                    continue;
                }
                self.known = Some(fingerprint);
            }
            let t = &self.target;
            let auth = match &t.key {
                Some(k) => Auth::Token(k.token),
                None if t.user.is_empty() || t.password.is_empty() => {
                    drop(dialed);
                    self.ask_login(None).await?;
                    continue;
                }
                None => Auth::Password { user: t.user.clone(), password: t.password.clone() },
            };
            let fingerprint = dialed.fingerprint;
            // What was typed and clicked meanwhile was not meant for the desktop as it will be.
            while self.input.try_recv().is_ok() {}
            while self.feedback.try_recv().is_ok() {}
            while self.gives.try_recv().is_ok() {}
            let (settings, screens) = lock(&self.shared.wanted).clone();
            let emit = &self.emit;
            let machine = slip_proto::split_machine(&self.target.address).1.to_string();
            let hello = ClientHello { machine, settings, screens, ..ClientHello::new(auth) };
            match dialed.login(hello, |w| emit(Event::Status(w.into()))).await {
                Ok(c) => {
                    if self.target.key.is_none() && self.target.remember {
                        Hosts::load().remember(&self.target.address, fingerprint, &self.target.user);
                    }
                    return Ok(c);
                }
                Err(e) => match e.downcast_ref::<Refused>() {
                    Some(Refused { kind: RejectKind::Login, why }) if self.target.key.is_none() => {
                        let why = why.clone();
                        self.target.password.clear();
                        self.ask_login(Some(why)).await?;
                    }
                    Some(r) => bail!("{}", r.why),
                    None if first || e.is::<OtherVersion>() => return Err(e),
                    None => pause().await,
                },
            }
        }
    }

    /// Runs one connection to its end and says why it ended.
    async fn session(&mut self, mut client: Client) -> ConnectionError {
        let conn = client.conn.clone();
        self.conn = Some(conn.clone());
        let mut frames = client.frames();
        let Self { shared, input, feedback, gives, sound, emit, .. } = self;
        let (shared, emit): (&Shared, &Emit) = (shared, emit);
        let pictures = async {
            while let Some(f) = frames.recv().await {
                let (screen, seq) = (f.header.screen, f.header.seq);
                let taken = match lock(&shared.screens).get(usize::from(screen)) {
                    Some(Some(watcher)) => watcher(Update::Frame(f, Instant::now())),
                    _ => false,
                };
                if !taken {
                    // Nobody watches this screen now, but the host must not wait for it.
                    shared.feedback(ClientMsg::Ack { screen, seq });
                }
            }
        };
        let (recording, filming) = (Mutex::new(None), Mutex::new(None));
        let (complain, mut complaints) = unbounded_channel();
        let accepts = Mutex::new(Accepts::default());
        let messages = async {
            while let Ok(Some(msg)) = slip_net::read_known::<ServerMsg>(&mut client.control).await {
                match msg {
                    ServerMsg::Cursor(c) => emit(Event::Cursor(c)),
                    ServerMsg::Clipboard(t) if shared.clipboard.load(Relaxed) => emit(Event::Clipboard(t)),
                    ServerMsg::Accepts(a) => {
                        *lock(&accepts) = a;
                        shared.offers.changed.notify_one();
                        emit(Event::Accepts(a));
                    }
                    ServerMsg::Notice(text) => emit(Event::Notice(text)),
                    ServerMsg::Warnings(w) => emit(Event::Warnings(w)),
                    ServerMsg::Microphone(on) => {
                        let on = on && shared.offers.microphone.load(Relaxed);
                        *lock(&recording) = on.then(|| microphone::start(conn.clone(), shared.offers.microphone.clone()));
                        emit(Event::Recording(on));
                    }
                    ServerMsg::Camera(mode) => {
                        // Two at once could not use the same camera.
                        *lock(&filming) = None;
                        let camera = lock(&shared.offers.camera).clone();
                        let complain = complain.clone();
                        let new = mode.zip(camera).map(|(m, c)| camera::start(conn.clone(), c, m, shared.offers.camera.clone(), move |why| drop(complain.send(why))));
                        emit(Event::Filming(new.is_some()));
                        *lock(&filming) = new;
                    }
                    _ => {}
                }
            }
        };
        let offers = async {
            offer(&conn, &shared.offers, &accepts, feedback_of(shared), emit).await;
        };
        let troubles = async {
            while let Some(why) = complaints.recv().await {
                emit(Event::Notice(why));
            }
        };
        let (jobs, mut waiting) = unbounded_channel();
        let (arrivals, arriving) = unbounded_channel();
        let openings = async {
            while let Ok((tx, mut rx)) = conn.accept_bi().await {
                match slip_net::read_msg::<Opening>(&mut rx).await {
                    Ok(Some(Opening::Print(job))) => drop(jobs.send((job, tx, rx))),
                    Ok(Some(other)) => drop(arrivals.send((other, tx, rx))),
                    _ => {}
                }
            }
        };
        let mut running = vec![];
        let exchange = transfers::run(&conn, shared, &accepts, gives, arriving, &mut running, emit);
        let documents = async {
            while let Some((job, tx, rx)) = waiting.recv().await {
                // One after the other. The host shows the rest as waiting.
                let to = shared.offers.printing();
                if let Err(e) = document(job, tx, rx, to, emit).await {
                    emit(Event::Notice(format!("Printing failed: {e:#}")));
                }
            }
        };
        let timing = async {
            loop {
                shared.rtt_us.store(conn.rtt().as_micros() as u64, Relaxed);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        let all = async {
            tokio::join!(pictures, messages, sound.feed(&conn), timing, offers, troubles, openings, exchange, documents, send_all(&conn, input), send_all(&conn, feedback))
        };
        let why = tokio::select! {
            why = conn.closed() => why,
            _ = all => unreachable!("the timing never ends"),
        };
        transfers::broke_off(running, emit);
        why
    }
}

pub(crate) type Emit = Box<dyn Fn(Event) + Send + Sync>;

fn feedback_of(shared: &Shared) -> Option<UnboundedSender<ClientMsg>> {
    lock(&shared.feedback).clone()
}

/// Tells the host what it may use, and attaches USB devices, now and whenever that changes.
async fn offer(conn: &Connection, offers: &Offers, accepts: &Mutex<Accepts>, tell: Option<UnboundedSender<ClientMsg>>, emit: &Emit) {
    let mut told = Offer::default();
    let mut looked = String::new();
    *lock(&offers.camera) = None;
    let mut attached: std::collections::HashMap<String, oneshot::Sender<()>> = Default::default();
    let (gone_tx, mut gone) = unbounded_channel::<(String, String)>();
    loop {
        let name = if lock(accepts).camera { lock(&offers.camera_name).clone() } else { String::new() };
        if name != looked {
            looked = name.clone();
            let found = if name.is_empty() {
                None
            } else {
                // This can take a moment.
                let found = tokio::task::spawn_blocking(move || Camera::find(&name)).await;
                found.map_err(anyhow::Error::from).flatten().inspect_err(|e| emit(Event::Notice(format!("Cannot use the camera {looked}: {e:#}")))).ok()
            };
            let wish = lock(&offers.camera_name);
            if *wish != looked && !looked.is_empty() {
                // Another one is wanted by now.
                offers.changed.notify_one();
            } else {
                *lock(&offers.camera) = found;
            }
        }
        let copies = offers.copies.load(Relaxed);
        let camera = lock(&offers.camera).as_ref().map(Camera::modes).unwrap_or_default();
        let now = Offer { microphone: offers.microphone.load(Relaxed), printer: offers.printing() != print::To::Nowhere, images: copies, files: copies, camera };
        if now != told {
            told = now.clone();
            if let Some(t) = &tell {
                let _ = t.send(ClientMsg::Offer(now));
            }
        }
        let wanted = lock(&offers.usb).clone();
        // Dropping the sender detaches it.
        attached.retain(|name, _| {
            let keep = wanted.contains(name);
            if !keep {
                emit(Event::Usb(name.clone(), false, None));
            }
            keep
        });
        for name in wanted {
            if attached.contains_key(&name) {
                continue;
            }
            let (stop, stopped) = oneshot::channel();
            attached.insert(name.clone(), stop);
            let (conn, gone) = (conn.clone(), gone_tx.clone());
            tokio::spawn(async move {
                let why = usb::share(&conn, &name, stopped).await;
                // Without a reason, it was ended from here.
                if let Err(e) = why {
                    let _ = gone.send((name, format!("{e:#}")));
                }
            });
        }
        tokio::select! {
            () = offers.changed.notified() => {}
            Some((name, why)) = gone.recv() => {
                if attached.remove(&name).is_some() {
                    lock(&offers.usb).retain(|n| *n != name);
                    emit(Event::Usb(name, false, Some(why)));
                }
            }
        }
    }
}

/// Takes one document from the host and prints it.
async fn document(job: PrintJob, mut tx: SendStream, mut rx: RecvStream, to: print::To, emit: &Emit) -> Result<()> {
    let take = async {
        ensure!(to != print::To::Nowhere, "The viewer does not take documents.");
        let pdf = rx.read_to_end(MAX_DOCUMENT).await?;
        // Other kinds of files could do more than be printed.
        ensure!(pdf.starts_with(b"%PDF-"), "The document is not a PDF file.");
        let title = job.title.clone();
        tokio::task::spawn_blocking(move || print::print(&title, &pdf, to)).await?
    };
    let done = take.await;
    write_msg(&mut tx, &done.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))).await?;
    let _ = tx.finish();
    emit(Event::Notice(format!("{} {}", done?, job.title)));
    Ok(())
}

/// Finds the host and calls all its addresses, a moment apart. The first that answers is taken.
async fn reach(address: &str, known: Option<[u8; 32]>) -> Result<Dialed> {
    let name = hosts::host_of(address);
    if name.is_empty() {
        bail!("no address given");
    }
    let found = match tokio::net::lookup_host(&name).await {
        Ok(a) => Ok(a.collect::<Vec<_>>()),
        Err(_) => tokio::net::lookup_host((name.as_str(), slip_proto::DEFAULT_PORT)).await.map(|a| a.collect()),
    };
    let mut all: Vec<SocketAddr> = found.with_context(|| format!("cannot find {name}"))?;
    // Hosts listen on IPv4 unless told otherwise.
    all.sort_by_key(|a| a.is_ipv6());
    all.dedup();
    let mut calls = tokio::task::JoinSet::new();
    for (i, a) in all.into_iter().take(6).enumerate() {
        calls.spawn(async move {
            tokio::time::sleep(Duration::from_millis(150) * i as u32).await;
            Client::dial(a, known).await
        });
    }
    let mut failed: Option<anyhow::Error> = None;
    while let Some(r) = calls.join_next().await {
        match r.context("connecting broke off")? {
            Ok(d) => return Ok(d),
            // An answer from the wrong one says more than none at all.
            Err(e) => failed = Some(failed.filter(|f| !e.is::<WrongHost>() || f.is::<WrongHost>()).unwrap_or(e)),
        }
    }
    Err(failed.with_context(|| format!("no address for {name}"))?)
}

/// The later of two mouse messages if it can stand for both.
fn joined(a: &ClientMsg, b: &ClientMsg) -> Option<ClientMsg> {
    match (a, b) {
        (ClientMsg::MouseMove { .. }, ClientMsg::MouseMove { .. }) => Some(b.clone()),
        (ClientMsg::MouseMotion { dx, dy }, ClientMsg::MouseMotion { dx: x, dy: y }) => {
            Some(ClientMsg::MouseMotion { dx: dx.saturating_add(*x), dy: dy.saturating_add(*y) })
        }
        (ClientMsg::Touch { screen, finger, phase: TouchPhase::Move, .. }, ClientMsg::Touch { screen: s, finger: f, phase: TouchPhase::Move, .. })
            if (screen, finger) == (s, f) => Some(b.clone()),
        _ => None,
    }
}

/// The shortest time between two messages of a moving mouse. Some mice report 1000 times a second and more, which only
/// makes work for the network and for programs there. This is still twice as often as the fastest streams show a picture.
const MOUSE: Duration = Duration::from_millis(2);

/// Has Windows keep time to the millisecond, rather than to 16 of them, while this lives.
struct FineTimers;
impl FineTimers {
    fn new() -> Self {
        #[cfg(windows)]
        // SAFETY: no preconditions. It is undone once, when this is dropped.
        unsafe { windows::Win32::Media::timeBeginPeriod(1) };
        Self
    }
}
impl Drop for FineTimers {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: as above.
        unsafe { windows::Win32::Media::timeEndPeriod(1) };
    }
}

/// Writes messages in order on a stream of their own. Mouse messages that have to wait become one. The first one after a
/// pause goes out at once, and so does anything else, such as a click.
async fn send_all(conn: &Connection, rx: &mut UnboundedReceiver<ClientMsg>) -> Result<()> {
    let mut s = conn.open_uni().await?;
    let _fine = FineTimers::new();
    let mut pace = Pace::new();
    while let Some(msg) = pace.next(rx).await {
        write_msg(&mut s, &msg).await?;
    }
    Ok(())
}

/// Decides when messages go out.
struct Pace {
    /// It came while mouse messages were collected, and is not one of them.
    next: Option<ClientMsg>,
    /// When the mouse last had a message sent.
    moved: Option<Instant>,
}

impl Pace {
    fn new() -> Self {
        Self { next: None, moved: None }
    }

    async fn next(&mut self, rx: &mut UnboundedReceiver<ClientMsg>) -> Option<ClientMsg> {
        let mut msg = match self.next.take() {
            Some(m) => m,
            None => rx.recv().await?,
        };
        if !matches!(msg, ClientMsg::MouseMove { .. } | ClientMsg::MouseMotion { .. }) {
            return Some(msg);
        }
        let due = self.moved.map(|t| t + MOUSE);
        loop {
            let m = match (rx.try_recv(), due) {
                (Ok(m), _) => m,
                (Err(_), None) => break,
                // The end of the channel is noticed by the next call.
                (Err(_), Some(due)) => match tokio::time::timeout_at(due.into(), rx.recv()).await {
                    Ok(Some(m)) => m,
                    _ => break,
                },
            };
            match joined(&msg, &m) {
                Some(both) => msg = both,
                None => {
                    self.next = Some(m);
                    break;
                }
            }
        }
        self.moved = Some(Instant::now());
        Some(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_fast_mouse_is_slowed_down_and_clicks_are_not() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let start = Instant::now();
        let mouse = tokio::spawn(async move {
            for _ in 0..200 {
                let _ = tx.send(ClientMsg::MouseMotion { dx: 1, dy: 0 });
                tokio::time::sleep(Duration::from_micros(100)).await;
            }
            // Moved, clicked, and moved again: in this order.
            let _ = tx.send(ClientMsg::MouseMotion { dx: 1, dy: 0 });
            let _ = tx.send(ClientMsg::MouseButton { button: slip_proto::MouseButton::Left, pressed: true });
            let _ = tx.send(ClientMsg::MouseMotion { dx: 7, dy: 0 });
        });
        let (mut pace, mut all) = (Pace::new(), vec![]);
        while let Some(m) = pace.next(&mut rx).await {
            all.push(m);
        }
        let took = start.elapsed();
        mouse.await.unwrap();
        let sum: i32 = all.iter().map(|m| if let ClientMsg::MouseMotion { dx, .. } = m { *dx } else { 0 }).sum();
        assert_eq!(sum, 208);
        assert_eq!(all.last(), Some(&ClientMsg::MouseMotion { dx: 7, dy: 0 }));
        assert!(matches!(all[all.len() - 2], ClientMsg::MouseButton { .. }));
        assert!(all.len() as u128 <= took.as_millis() / MOUSE.as_millis() + 4, "{} in {took:?}", all.len());
    }

    #[test]
    fn waiting_mouse_messages_become_one() {
        let (a, b) = (ClientMsg::MouseMotion { dx: 3, dy: -4 }, ClientMsg::MouseMotion { dx: 5, dy: 1 });
        let place = ClientMsg::MouseMove { screen: 0, x: 1, y: 2 };
        assert_eq!(joined(&a, &b), Some(ClientMsg::MouseMotion { dx: 8, dy: -3 }));
        assert_eq!(joined(&a, &place), None);
        assert_eq!(joined(&place, &ClientMsg::MouseMove { screen: 1, x: 5, y: 5 }), Some(ClientMsg::MouseMove { screen: 1, x: 5, y: 5 }));
        assert_eq!(joined(&a, &ClientMsg::ReleaseAll), None);
    }
}
