//! GNOME on Wayland, through Mutter's own interfaces, which GNOME's built-in remote desktop uses too.
//! They offer a virtual screen that takes the size the capture asks for.

use super::{nearest_scale, one_screen, scaled_places, Desktop, Mapping, ScreenMode};
use crate::{
    native::{self, CaptureControl, Source},
    Sinks,
};
use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use zbus::{
    wire::{self, OwnedObjectPath, OwnedVariant, Variant},
    proxy::SignalStream,
    Connection, Proxy,
};

const REMOTE: &str = "org.gnome.Mutter.RemoteDesktop";
const CAST: &str = "org.gnome.Mutter.ScreenCast";
/// Pointer shape and position arrive beside the picture instead of in it.
const CURSOR_METADATA: u32 = 2;

type Options<'a> = HashMap<&'a str, Variant<'a>>;

/// `borrowed`: the desktop is on real screens, which stay off as long as ours are there.
pub async fn open(fps: u32, borrowed: bool) -> Result<Desktop> {
    let bus = Connection::session().await.context("no session bus")?;
    let remote = Proxy::new(&bus, REMOTE, "/org/gnome/Mutter/RemoteDesktop", REMOTE).await?;
    let path: OwnedObjectPath = remote.call("CreateSession", &()).await.context("GNOME refused remote control")?;
    let session = Proxy::new(&bus, REMOTE, path, "org.gnome.Mutter.RemoteDesktop.Session").await?;
    let id: String = session.get_property("SessionId").await?;

    let cast = Proxy::new(&bus, CAST, "/org/gnome/Mutter/ScreenCast", CAST).await?;
    let options = Options::from([("remote-desktop-session-id", Variant::from(id.as_str()))]);
    let path: OwnedObjectPath = cast.call("CreateSession", &(options,)).await.context("GNOME refused screen sharing")?;
    let casting = Proxy::new(&bus, CAST, path, "org.gnome.Mutter.ScreenCast.Session").await?;
    let first = Stream::record(&bus, &casting).await?;
    let mut added = first.proxy.receive_signal("PipeWireStreamAdded").await?;
    session.call::<_, _, ()>("Start", &()).await.context("GNOME did not start sharing")?;
    let node = node(&mut added).await?;
    let eis: wire::OwnedFd = session
        .call("ConnectToEIS", &(Options::new(),))
        .await
        .map_err(|e| anyhow::anyhow!("GNOME gives no input access, which needs GNOME 45 or newer: {e}"))?;
    let eis = OwnedFd::from(eis);

    let (clip, rt) = (session.clone(), tokio::runtime::Handle::current());
    let size = (1920, 1080);
    let source = Source { fd: None, node, serial: None, max_fps: fps, size: Some(size) };
    let mapping = Mapping::new(Mutex::new(vec![(first.mapping_id.clone(), (0, 0))]));
    let (c, map) = (first.control.clone(), mapping.clone());
    let sinks = Arc::new(OnceLock::new());
    let for_more = sinks.clone();
    let mut screens = Screens { bus: bus.clone(), casting: casting.clone(), streams: vec![first], mapping, sinks: for_more, top_fps: fps, borrowed };
    let (clip_rt, input_rt, input_bus) = (rt.clone(), rt.clone(), bus.clone());
    Ok(Desktop {
        name: "GNOME (Wayland)".into(),
        screens: one_screen(size.0, size.1),
        max_screens: slip_proto::MAX_SCREENS,
        capture: Box::new(move |s| native::capture(source, &c, &mut sinks.get_or_init(|| s).on(0))),
        input: Box::new(move |rx| {
            // GNOME 46 crashes if input asks where a screen is that is not there yet.
            let _ = input_rt.block_on(arrival(&input_bus, 1));
            super::run_ei(eis, map, rx)
        }),
        clipboard: Box::new(move |rx, changed| clip_rt.block_on(clipboard(clip, rx, changed))),
        set_mode: Box::new(move |want, fps| rt.block_on(screens.set(want, fps))),
        alone: borrowed,
        keep: Box::new((bus, session, casting)),
    })
}

async fn node(added: &mut SignalStream<'_>) -> Result<u32> {
    let msg = tokio::time::timeout(Duration::from_secs(10), added.next()).await.context("GNOME shared no screen")?;
    Ok(msg.context("GNOME closed the session")?.body().deserialize()?)
}

/// A virtual screen and its picture.
struct Stream {
    proxy: Proxy<'static>,
    mapping_id: Option<String>,
    control: CaptureControl,
}

impl Stream {
    async fn record(bus: &Connection, casting: &Proxy<'static>) -> Result<Self> {
        let options =
            Options::from([("cursor-mode", Variant::from(CURSOR_METADATA)), ("is-platform", Variant::from(true))]);
        let path: OwnedObjectPath = casting.call("RecordVirtual", &(options,)).await.context("no virtual screen")?;
        let proxy = Proxy::new(bus, CAST, path, "org.gnome.Mutter.ScreenCast.Stream").await?;
        let params: HashMap<String, OwnedVariant> = proxy.get_property("Parameters").await.unwrap_or_default();
        let mapping_id = params.get("mapping-id").and_then(|v| String::try_from(v.clone()).ok());
        Ok(Self { proxy, mapping_id, control: CaptureControl::default() })
    }
}

/// Adds, removes and arranges virtual screens.
struct Screens {
    bus: Connection,
    casting: Proxy<'static>,
    streams: Vec<Stream>,
    mapping: Mapping,
    sinks: Arc<OnceLock<Sinks>>,
    /// GNOME never changes the rate that a screen starts with.
    top_fps: u32,
    borrowed: bool,
}

/// Name, width, height, rate, preferred scale, possible scales and more.
type MonitorMode = (String, i32, i32, f64, f64, Vec<f64>, HashMap<String, OwnedVariant>);
type Named = (String, String, String, String);
type Monitor = (Named, Vec<MonitorMode>, HashMap<String, OwnedVariant>);
type Logical = (i32, i32, f64, u32, bool, Vec<Named>, HashMap<String, OwnedVariant>);

async fn state(bus: &Connection) -> Result<(Proxy<'static>, u32, Vec<Monitor>, Vec<Logical>)> {
    const DISPLAY: &str = "org.gnome.Mutter.DisplayConfig";
    let p = Proxy::new(bus, DISPLAY, "/org/gnome/Mutter/DisplayConfig", DISPLAY).await?;
    let (serial, mut monitors, places, _): (u32, Vec<Monitor>, Vec<Logical>, HashMap<String, OwnedVariant>) =
        p.call("GetCurrentState", &()).await?;
    monitors.retain(|m| m.0 .1 == "MetaVendor");
    monitors.sort_by(|a, b| a.0 .3.cmp(&b.0 .3));
    Ok((p, serial, monitors, places))
}

/// Waits until GNOME has this many of our screens. They come with their first picture.
async fn arrival(bus: &Connection, count: usize) -> Result<()> {
    for _ in 0..500 {
        if state(bus).await?.2.len() == count {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!("GNOME did not set up all screens")
}

impl Screens {
    async fn set(&mut self, want: &[ScreenMode], fps: u32) -> Result<()> {
        let sinks = self.sinks.get().context("the capture is not running yet")?.clone();
        while self.streams.len() > want.len().max(1) {
            if let Some(old) = self.streams.pop() {
                old.proxy.call::<_, _, ()>("Stop", &()).await.context("GNOME kept a screen")?;
            }
        }
        for (s, m) in self.streams.iter().zip(want) {
            ensure!(s.control.request((m.width, m.height), fps), "the capture is not running yet");
        }
        // One after another, as GNOME numbers them in this order.
        for (i, m) in want.iter().enumerate().skip(self.streams.len()) {
            arrival(&self.bus, i).await?;
            let s = Stream::record(&self.bus, &self.casting).await?;
            let mut added = s.proxy.receive_signal("PipeWireStreamAdded").await?;
            s.proxy.call::<_, _, ()>("Start", &()).await.context("GNOME did not share another screen")?;
            let source = Source { fd: None, node: node(&mut added).await?, serial: None, max_fps: self.top_fps, size: Some((m.width, m.height)) };
            let (control, mut sink) = (s.control.clone(), sinks.on(i));
            std::thread::Builder::new().name(format!("capture {i}")).spawn(move || {
                // Ends when GNOME stops the stream. The first screen's end is the desktop's.
                let _ = native::capture(source, &control, &mut sink);
            })?;
            self.streams.push(s);
        }
        *self.mapping.lock().unwrap_or_else(|e| e.into_inner()) = self.streams.iter().map(|s| (s.mapping_id.clone(), (0, 0))).collect();
        self.arrange(want).await?;
        // With only virtual screens left, GNOME 50 forgets to tell the hardware, and the last picture stays on the monitor.
        // Saving power switches everything off, and what is not in use stays off afterward.
        if self.borrowed && crate::seat::screens_on() {
            let display = state(&self.bus).await?.0;
            display.set_property("PowerSaveMode", 3i32).await.context("GNOME kept the screen on")?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            display.set_property("PowerSaveMode", 0i32).await.context("GNOME did not come back")?;
        }
        Ok(())
    }

    /// Puts the screens where the viewer has them, with its scale.
    async fn arrange(&self, want: &[ScreenMode]) -> Result<()> {
        for _ in 0..100 {
            let (display, serial, monitors, places) = state(&self.bus).await?;
            let modes: Vec<_> = monitors
                .iter()
                .zip(want)
                .filter_map(|(m, w)| m.1.iter().find(|o| (o.1 as u32, o.2 as u32) == (w.width, w.height)))
                .collect();
            // The sizes change with the next picture.
            if monitors.len() != want.len() || modes.len() != want.len() {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
            let scales: Vec<_> = modes.iter().zip(want).map(|(m, w)| nearest_scale(w.scale, &m.5, m.4)).collect();
            let at = scaled_places(want, &scales);
            // Real screens are not in the arrangement, which turns them off for as long as ours are there.
            let same = places.len() == want.len() && monitors.iter().enumerate().all(|(i, m)| {
                places.iter().any(|p| (p.0, p.1) == at[i] && (p.2 - scales[i]).abs() < 0.01 && p.4 == (i == 0) && p.5.first() == Some(&m.0))
            });
            if same {
                return Ok(());
            }
            let config: Vec<_> = (0..want.len())
                .map(|i| {
                    let monitor = vec![(monitors[i].0 .0.as_str(), modes[i].0.as_str(), Options::new())];
                    (at[i].0, at[i].1, scales[i], 0u32, i == 0, monitor)
                })
                .collect();
            const FOR_NOW: u32 = 1;
            // A size may have changed since, which GNOME refuses. The next round will know.
            let logical = Options::from([("layout-mode", Variant::from(1u32))]);
            match display.call::<_, _, ()>("ApplyMonitorsConfig", &(serial, FOR_NOW, config, logical)).await {
                Ok(()) => return Ok(()),
                Err(e) if e.to_string().contains("stale") => {}
                Err(e) => return Err(e).context("GNOME refused to arrange the screens"),
            }
        }
        anyhow::bail!("GNOME did not take the sizes")
    }
}

/// The clipboard through the remote control session: whoever pastes our text asks for it when it is needed.
async fn clipboard(session: Proxy<'static>, mut incoming: slip_clipboard::Incoming, changed: slip_clipboard::Changed) -> Result<()> {
    const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
    let mut owner = session.receive_signal("SelectionOwnerChanged").await?;
    let mut wanted = session.receive_signal("SelectionTransfer").await?;
    session.call::<_, _, ()>("EnableClipboard", &(Options::new(),)).await.context("GNOME does not share its clipboard")?;
    let mut text = String::new();
    // GNOME starts by telling what is there already.
    let start = tokio::time::Instant::now();
    loop {
        tokio::select! {
            new = incoming.recv() => {
                let Some(new) = new else { return Ok(()) };
                text = new;
                let options = Options::from([("mime-types", Variant::from(&TEXT[..]))]);
                session.call::<_, _, ()>("SetSelection", &(options,)).await?;
            }
            msg = owner.next() => {
                let msg = msg.context("GNOME closed the session")?;
                let info: HashMap<String, OwnedVariant> = msg.body().deserialize()?;
                let ours = info.get("session-is-owner").is_some_and(|v| bool::try_from(v).unwrap_or(false));
                // A list, which some versions wrap in a structure.
                let kinds = info.get("mime-types").map(|v| v.to_string()).unwrap_or_default();
                let Some(kind) = TEXT.iter().find(|t| kinds.contains(&format!("\"{t}\""))) else { continue };
                if ours || start.elapsed() < Duration::from_millis(500) {
                    continue;
                }
                let fd: wire::OwnedFd = match session.call("SelectionRead", &(*kind,)).await {
                    Ok(fd) => fd,
                    Err(e) => {
                        eprintln!("clipboard: {e}");
                        continue;
                    }
                };
                let changed = changed.clone();
                std::thread::spawn(move || {
                    if let Some(t) = slip_clipboard::read_text(slip_clipboard::waiting_file(OwnedFd::from(fd))) {
                        changed(t);
                    }
                });
            }
            msg = wanted.next() => {
                let (_, serial): (String, u32) = msg.context("GNOME closed the session")?.body().deserialize()?;
                let fd: wire::OwnedFd = session.call("SelectionWrite", &(serial,)).await?;
                let text = text.clone();
                let done = tokio::task::spawn_blocking(move || {
                    use std::io::Write;
                    slip_clipboard::waiting_file(OwnedFd::from(fd)).write_all(text.as_bytes()).is_ok()
                });
                let ok = done.await?;
                session.call::<_, _, ()>("SelectionWriteDone", &(serial, ok)).await?;
            }
        }
    }
}
