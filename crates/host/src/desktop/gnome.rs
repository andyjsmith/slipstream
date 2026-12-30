//! GNOME on Wayland, through Mutter's own interfaces, which GNOME's built-in remote desktop uses too.
//! They offer a virtual screen that takes the size the capture asks for.

use super::{
    gnome_input::{Input, Place, Places},
    nearest_scale, one_screen, scaled_places, Desktop, Mapping, Rate, ScreenMode,
};
use crate::{
    codec::{CaptureSink, Captured, Rect},
    native::{self, CaptureControl, Source},
    Sinks,
};
use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use slip_clipboard::Copied;
use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use zbus::{
    wire::{self, OwnedObjectPath, OwnedVariant, Variant},
    proxy::SignalStream,
    Connection, Proxy,
};

const REMOTE: &str = "org.gnome.Mutter.RemoteDesktop";
const CAST: &str = "org.gnome.Mutter.ScreenCast";
const DISPLAY: &str = "org.gnome.Mutter.DisplayConfig";
/// Pointer shape and position arrive beside the picture instead of in it.
const CURSOR_METADATA: u32 = 2;

type Options<'a> = HashMap<&'a str, Variant<'a>>;

/// Keeps the computer's monitors off with GNOME's power saving, until the desktop is on screens of ours. GNOME would
/// otherwise turn them on when it is unlocked.
pub struct Dark {
    display: Proxy<'static>,
    again: tokio::task::AbortHandle,
}

impl Dark {
    pub async fn new() -> Result<Self> {
        let bus = Connection::session().await.context("no session bus")?;
        let display = Proxy::new_owned(bus, DISPLAY, "/org/gnome/Mutter/DisplayConfig", DISPLAY).await?;
        let properties = Proxy::new_owned(display.connection().clone(), DISPLAY, "/org/gnome/Mutter/DisplayConfig", "org.freedesktop.DBus.Properties").await?;
        let mut changes = properties.receive_signal("PropertiesChanged").await?;
        display.set_property("PowerSaveMode", 3i32).await.context("GNOME kept the monitors on")?;
        let d = display.clone();
        let again = tokio::spawn(async move {
            let watch = async {
                while changes.next().await.is_some() {
                    if d.get_property::<i32>("PowerSaveMode").await.is_ok_and(|m| m != 3) {
                        let _ = d.set_property("PowerSaveMode", 3i32).await;
                    }
                }
            };
            // Should something go wrong, they come back.
            let _ = tokio::time::timeout(Duration::from_secs(10), watch).await;
            let _ = d.set_property("PowerSaveMode", 0i32).await;
        }).abort_handle();
        Ok(Self { display, again })
    }

    async fn end(self) -> Result<()> {
        self.again.abort();
        self.display.set_property("PowerSaveMode", 0i32).await.context("GNOME did not come back")
    }
}

/// `borrowed`: the desktop is on real screens, which stay off as long as ours are there.
pub async fn open(fps: u32, borrowed: bool, dark: Option<Dark>) -> Result<Desktop> {
    let bus = Connection::session().await.context("no session bus")?;
    let own = if borrowed && !super::x11::is_virtual_card() { main_monitor(&bus).await.unwrap_or_default() } else { vec![] };
    let remote = Proxy::new(&bus, REMOTE, "/org/gnome/Mutter/RemoteDesktop", REMOTE).await?;
    let path: OwnedObjectPath = remote.call("CreateSession", &()).await.context("GNOME refused remote control")?;
    let session = Proxy::new(&bus, REMOTE, path, "org.gnome.Mutter.RemoteDesktop.Session").await?;
    let id: String = session.get_property("SessionId").await?;

    let cast = Proxy::new(&bus, CAST, "/org/gnome/Mutter/ScreenCast", CAST).await?;
    let options = Options::from([("remote-desktop-session-id", Variant::from(id.as_str()))]);
    let casting = new_session(&bus, &cast, options).await?;
    let mut first = Stream::record(&bus, &casting).await?;
    let mut added = first.proxy.receive_signal("PipeWireStreamAdded").await?;
    session.call::<_, _, ()>("Start", &()).await.context("GNOME did not start sharing")?;
    let node = node(&mut added).await?;
    let eis = match session.call::<_, _, wire::OwnedFd>("ConnectToEIS", &(Options::new(),)).await {
        Ok(fd) => Some(OwnedFd::from(fd)),
        // Before GNOME 45, every movement and key is a call.
        Err(e) if matches!(zbus::fdo::Error::from(e.clone()), zbus::fdo::Error::UnknownMethod(_)) => None,
        Err(e) => return Err(e).context("no input access"),
    };

    let (clip, rt) = (session.clone(), tokio::runtime::Handle::current());
    let size = (1920, 1080);
    let turns = Rate { fps, low_cpu: false }.turns();
    first.mode = Some((size, turns));
    let source = Source { fd: None, node, serial: None, max_fps: turns, size: Some(size) };
    let mapping = Mapping::new(Mutex::new(vec![(first.mapping_id.clone(), (0, 0))]));
    let (c, map) = (first.control.clone(), mapping.clone());
    let places = Places::default();
    let by_calls = Input::new(session.clone(), first.proxy.path().to_string(), places.clone());
    let sinks = Arc::new(OnceLock::new());
    let (for_more, for_first) = (sinks.clone(), places.clone());
    let mut screens = Screens { bus: bus.clone(), casting: casting.clone(), streams: vec![first], mapping, old: eis.is_none(), places, sinks: for_more, borrowed, dark, opened: Instant::now() };
    let (clip_rt, input_rt, input_bus) = (rt.clone(), rt.clone(), bus.clone());
    Ok(Desktop {
        name: "GNOME (Wayland)".into(),
        screens: one_screen(size.0, size.1),
        max_screens: slip_proto::MAX_SCREENS,
        capture: Box::new(move |s| native::capture(source, &c, &mut Lower { sink: sinks.get_or_init(|| s).on(0), screen: 0, places: for_first })),
        input: Box::new(move |rx| {
            // GNOME 46 crashes if input asks where a screen is that is not there yet.
            let _ = input_rt.block_on(arrival(&input_bus, 1));
            match eis {
                Some(eis) => super::run_ei(eis, map, rx),
                None => input_rt.block_on(by_calls.run(rx)),
            }
        }),
        clipboard: Box::new(move |rx, changed| clip_rt.block_on(clipboard(clip, rx, changed))),
        own: Box::new(move || own.clone()),
        set_mode: Box::new(move |want, r| rt.block_on(screens.set(want, r.turns()))),
        alone: borrowed,
        keep: Box::new((bus, session, casting)),
    })
}

async fn new_session(bus: &Connection, cast: &Proxy<'_>, options: Options<'_>) -> Result<Proxy<'static>> {
    let path: OwnedObjectPath = cast.call("CreateSession", &(options,)).await.context("GNOME refused screen sharing")?;
    Ok(Proxy::new(bus, CAST, path, "org.gnome.Mutter.ScreenCast.Session").await?)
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
    /// The size and rate that were asked for last.
    mode: Option<((u32, u32), u32)>,
    /// Before GNOME 45, only whole sessions can be stopped, so every further screen gets one.
    own_session: Option<Proxy<'static>>,
}

impl Stream {
    async fn record(bus: &Connection, casting: &Proxy<'static>) -> Result<Self> {
        let options =
            Options::from([("cursor-mode", Variant::from(CURSOR_METADATA)), ("is-platform", Variant::from(true))]);
        let path: OwnedObjectPath = casting.call("RecordVirtual", &(options,)).await.context("no virtual screen")?;
        let proxy = Proxy::new(bus, CAST, path, "org.gnome.Mutter.ScreenCast.Stream").await?;
        let params: HashMap<String, OwnedVariant> = proxy.get_property("Parameters").await.unwrap_or_default();
        let mapping_id = params.get("mapping-id").and_then(|v| String::try_from(v.clone()).ok());
        Ok(Self { proxy, mapping_id, control: CaptureControl::default(), mode: None, own_session: None })
    }
}

/// From 49.4 to 50.2, GNOME tells the wrong places of changes on screens that begin lower than the highest one: it takes
/// their width for their height. So this adds the right places, which does no harm in other versions.
struct Lower<S> {
    sink: S,
    screen: usize,
    places: Places,
}

impl<S: CaptureSink> CaptureSink for Lower<S> {
    fn frame(&mut self, f: Captured<'_>) {
        let off = off_by(&self.places.lock().unwrap_or_else(|e| e.into_inner()), self.screen, f.height);
        if off == 0 || f.rects.is_empty() {
            return self.sink.frame(f);
        }
        let rects = with_right_places(f.rects, off, f.width as i32, f.height as i32);
        self.sink.frame(Captured { rects: &rects, ..f });
    }
    fn cursor(&mut self, c: Option<slip_proto::CursorImage>) {
        self.sink.cursor(c);
    }
    fn until_taken(&mut self) {
        self.sink.until_taken();
    }
}

/// How many rows too low GNOME says changes on this screen are.
fn off_by(places: &[Place], screen: usize, rows: usize) -> i32 {
    let Some(p) = places.get(screen) else { return 0 };
    let y = p.y - places.iter().map(|p| p.y).fold(f64::MAX, f64::min);
    let taken = |by: f64| (y * rows as f64 / by).round() as i32;
    taken(p.height) - taken(p.width)
}

/// These areas, the same ones where they really are, and the rows whose changes got lost over the edge.
fn with_right_places(rects: &[Rect], off: i32, w: i32, h: i32) -> Vec<Rect> {
    // One more row on both sides, as GNOME rounds.
    let right = rects.iter().map(|r| Rect { y: r.y - off - 1, h: r.h + 2, ..*r });
    let lost = Rect { x: 0, y: if off > 0 { h - off - 1 } else { 0 }, w, h: off.abs() + 1 };
    rects.iter().copied().chain(right).chain([lost]).collect()
}

/// Adds, removes and arranges virtual screens.
struct Screens {
    bus: Connection,
    casting: Proxy<'static>,
    streams: Vec<Stream>,
    mapping: Mapping,
    /// GNOME before version 45, and where the pointer finds the screens in it.
    old: bool,
    places: Places,
    sinks: Arc<OnceLock<Sinks>>,
    /// GNOME never changes the rate that a screen starts with.
    borrowed: bool,
    /// Until the first arrangement.
    dark: Option<Dark>,
    opened: Instant,
}

/// Name, width, height, rate, preferred scale, possible scales and more.
type MonitorMode = (String, i32, i32, f64, f64, Vec<f64>, HashMap<String, OwnedVariant>);
type Named = (String, String, String, String);
type Monitor = (Named, Vec<MonitorMode>, HashMap<String, OwnedVariant>);
type Logical = (i32, i32, f64, u32, bool, Vec<Named>, HashMap<String, OwnedVariant>);

struct State {
    display: Proxy<'static>,
    serial: u32,
    /// Ours, in the order in which they came.
    monitors: Vec<Monitor>,
    places: Vec<Logical>,
    /// Older versions place screens by their pixels whatever the scale is, and do not let anyone change that.
    in_pixels: bool,
}

async fn state(bus: &Connection) -> Result<State> {
    let p = Proxy::new(bus, DISPLAY, "/org/gnome/Mutter/DisplayConfig", DISPLAY).await?;
    let (serial, mut monitors, places, more): (u32, Vec<Monitor>, Vec<Logical>, HashMap<String, OwnedVariant>) =
        p.call("GetCurrentState", &()).await?;
    monitors.retain(|m| m.0 .1 == "MetaVendor");
    monitors.sort_by(|a, b| a.0 .3.cmp(&b.0 .3));
    let changeable = more.get("supports-changing-layout-mode").is_some_and(|v| bool::try_from(v).unwrap_or(false));
    let in_pixels = !changeable && more.get("layout-mode").is_some_and(|v| u32::try_from(v) == Ok(2));
    Ok(State { display: p, serial, monitors, places, in_pixels })
}

/// The main one of the computer's monitors, if it has any.
async fn main_monitor(bus: &Connection) -> Result<Vec<ScreenMode>> {
    let p = Proxy::new(bus, DISPLAY, "/org/gnome/Mutter/DisplayConfig", DISPLAY).await?;
    let (_, monitors, places, _): (u32, Vec<Monitor>, Vec<Logical>, HashMap<String, OwnedVariant>) = p.call("GetCurrentState", &()).await?;
    let found = places.iter().find(|l| l.4).and_then(|l| {
        let (_, modes, _) = monitors.iter().find(|m| l.5.first() == Some(&m.0))?;
        let mode = modes.iter().find(|m| m.6.get("is-current").is_some_and(|v| bool::try_from(v).unwrap_or(false)))?;
        // Turned by a quarter, as odd numbers say, it is as wide as the mode is high.
        let (width, height) = if l.3 % 2 == 1 { (mode.2, mode.1) } else { (mode.1, mode.2) };
        Some(ScreenMode { x: 0, y: 0, width: width as u32, height: height as u32, scale: (l.2 * 100.0).round() as u32 })
    });
    Ok(found.into_iter().collect())
}

/// Waits until GNOME has this many of our screens. They come with their first picture.
async fn arrival(bus: &Connection, count: usize) -> Result<()> {
    for _ in 0..500 {
        if state(bus).await?.monitors.len() == count {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!("GNOME did not set up all screens")
}

impl Screens {
    async fn set(&mut self, want: &[ScreenMode], fps: u32) -> Result<()> {
        let sinks = self.sinks.get().context("the capture is not running yet")?.clone();
        if self.old && !self.borrowed {
            self.greeted().await;
        }
        while self.streams.len() > want.len().max(1) {
            if let Some(old) = self.streams.pop() {
                old.own_session.as_ref().unwrap_or(&old.proxy).call::<_, _, ()>("Stop", &()).await.context("GNOME kept a screen")?;
            }
        }
        // GNOME only looks at the rate when the size changes too.
        let rate_alone = |s: &Stream, m: &ScreenMode| s.mode.is_some_and(|(size, was)| size == (m.width, m.height) && was != fps);
        if self.streams.iter().zip(want).any(|(s, m)| rate_alone(s, m)) {
            for (s, m) in self.streams.iter().zip(want).filter(|(s, m)| rate_alone(s, m)) {
                s.control.request((m.width, m.height + 2), fps);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        for (s, m) in self.streams.iter_mut().zip(want) {
            ensure!(s.control.request((m.width, m.height), fps), "the capture is not running yet");
            s.mode = Some(((m.width, m.height), fps));
        }
        // One after another, as GNOME numbers them in this order.
        for (i, m) in want.iter().enumerate().skip(self.streams.len()) {
            arrival(&self.bus, i).await?;
            let own_session = if self.old {
                let cast = Proxy::new(&self.bus, CAST, "/org/gnome/Mutter/ScreenCast", CAST).await?;
                Some(new_session(&self.bus, &cast, Options::new()).await?)
            } else {
                None
            };
            let mut s = Stream::record(&self.bus, own_session.as_ref().unwrap_or(&self.casting)).await?;
            let mut added = s.proxy.receive_signal("PipeWireStreamAdded").await?;
            own_session.as_ref().unwrap_or(&s.proxy).call::<_, _, ()>("Start", &()).await.context("GNOME did not share another screen")?;
            s.own_session = own_session;
            let source = Source { fd: None, node: node(&mut added).await?, serial: None, max_fps: fps, size: Some((m.width, m.height)) };
            s.mode = Some(((m.width, m.height), fps));
            let (control, mut sink) = (s.control.clone(), Lower { sink: sinks.on(i), screen: i, places: self.places.clone() });
            std::thread::Builder::new().name(format!("capture {i}")).spawn(move || {
                // Ends when GNOME stops the stream. The first screen's end is the desktop's.
                let _ = native::capture(source, &control, &mut sink);
            })?;
            self.streams.push(s);
        }
        *self.mapping.lock().unwrap_or_else(|e| e.into_inner()) = self.streams.iter().map(|s| (s.mapping_id.clone(), (0, 0))).collect();
        self.arrange(want).await?;
        if self.old {
            // It arranges the screens by itself a moment after their sizes changed, without our scale.
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                self.arrange(want).await?;
            }
        }
        if let Some(d) = self.dark.take() {
            return d.end().await;
        }
        // With only virtual screens left, GNOME 50 forgets to tell the hardware, and the last picture stays on the monitor.
        // Saving power switches everything off, and what is not in use stays off afterward.
        if self.borrowed && crate::seat::screens_on() {
            let display = state(&self.bus).await?.display;
            display.set_property("PowerSaveMode", 3i32).await.context("GNOME kept the screen on")?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            display.set_property("PowerSaveMode", 0i32).await.context("GNOME did not come back")?;
        }
        Ok(())
    }

    /// Waits for the end of the animation that old versions start with. If a screen comes or changes
    /// its size in the middle of it, it never ends, and GNOME ignores the mouse until then. Only its log tells.
    async fn greeted(&self) {
        let Some(log) = std::env::var_os("SLIP_DIR").map(|d| std::path::Path::new(&d).join("logs/gnome-shell")) else { return };
        let ended = || std::fs::read(&log).map_or(true, |l| String::from_utf8_lossy(&l).contains("GNOME Shell started at"));
        while self.opened.elapsed() < Duration::from_secs(15) && !ended() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Puts the screens where the viewer has them, with its scale.
    async fn arrange(&self, want: &[ScreenMode]) -> Result<()> {
        for _ in 0..100 {
            let State { display, serial, monitors, places, in_pixels } = state(&self.bus).await?;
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
            let units = if in_pixels { vec![1.0; scales.len()] } else { scales.clone() };
            let at = scaled_places(want, &units);
            *self.places.lock().unwrap_or_else(|e| e.into_inner()) = (0..want.len())
                .map(|i| Place {
                    x: f64::from(at[i].0 - at[0].0),
                    y: f64::from(at[i].1 - at[0].1),
                    width: f64::from(want[i].width) / units[i],
                    height: f64::from(want[i].height) / units[i],
                })
                .collect();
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
            let logical = if in_pixels { Options::new() } else { Options::from([("layout-mode", Variant::from(1u32))]) };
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
    let mut owner = session.receive_signal("SelectionOwnerChanged").await?;
    let mut wanted = session.receive_signal("SelectionTransfer").await?;
    session.call::<_, _, ()>("EnableClipboard", &(Options::new(),)).await.context("GNOME does not share its clipboard")?;
    let mut mine: Option<Arc<Copied>> = None;
    // GNOME starts by telling what is there already.
    let start = tokio::time::Instant::now();
    loop {
        tokio::select! {
            new = incoming.recv() => {
                let Some(new) = new else { return Ok(()) };
                let options = Options::from([("mime-types", Variant::from(slip_clipboard::kinds_for(&new)))]);
                mine = Some(Arc::new(new));
                session.call::<_, _, ()>("SetSelection", &(options,)).await?;
            }
            msg = owner.next() => {
                let msg = msg.context("GNOME closed the session")?;
                let info: HashMap<String, OwnedVariant> = msg.body().deserialize()?;
                let ours = info.get("session-is-owner").is_some_and(|v| bool::try_from(v).unwrap_or(false));
                // A list, which some versions wrap in a structure.
                let kinds = info.get("mime-types").map(|v| v.to_string()).unwrap_or_default();
                let mut kinds: Vec<_> = kinds.split('"').skip(1).step_by(2).collect();
                // GNOME does not get to the end of large things from programs for X11, and then reads nothing else for good.
                if kinds.contains(&"TARGETS") {
                    kinds.retain(|k| !k.starts_with("image/"));
                }
                let kinds = slip_clipboard::wanted(&kinds);
                if ours || start.elapsed() < Duration::from_millis(500) {
                    continue;
                }
                let (session, changed, mine) = (session.clone(), changed.clone(), mine.clone());
                tokio::spawn(async move {
                    for kind in kinds {
                        let fd: wire::OwnedFd = match session.call("SelectionRead", &(kind,)).await {
                            Ok(fd) => fd,
                            Err(e) => return eprintln!("clipboard: {e}"),
                        };
                        // The owner may take its time.
                        let read = move || slip_clipboard::understand(kind, slip_clipboard::waiting_file(OwnedFd::from(fd)));
                        if let Ok(Some(c)) = tokio::task::spawn_blocking(read).await {
                            if mine.as_deref() != Some(&c) {
                                changed(c);
                            }
                            return;
                        }
                    }
                });
            }
            msg = wanted.next() => {
                let (kind, serial): (String, u32) = msg.context("GNOME closed the session")?.body().deserialize()?;
                let fd: wire::OwnedFd = session.call("SelectionWrite", &(serial,)).await?;
                let (session, mine) = (session.clone(), mine.clone());
                tokio::spawn(async move {
                    let write = move || {
                        use std::io::Write;
                        let data = mine.map(|c| slip_clipboard::data(&c, &kind)).unwrap_or_default();
                        slip_clipboard::waiting_file(OwnedFd::from(fd)).write_all(&data).is_ok()
                    };
                    let ok = tokio::task::spawn_blocking(write).await.unwrap_or(false);
                    let _ = session.call::<_, _, ()>("SelectionWriteDone", &(serial, ok)).await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_found_on_lower_screens() {
        let place = |x, y, width, height| Place { x, y, width, height };
        // As measured with GNOME 50.1. The second screen may also begin above the first.
        let two = [place(0.0, 0.0, 1920.0, 1080.0), place(1920.0, 300.0, 1920.0, 1200.0)];
        assert_eq!([off_by(&two, 0, 1080), off_by(&two, 1, 1200), off_by(&two, 2, 1200)], [0, 112, 0]);
        let two = [place(0.0, 0.0, 1920.0, 1080.0), place(1920.0, -200.0, 2560.0, 1440.0)];
        assert_eq!([off_by(&two, 0, 1080) > 0, off_by(&two, 1, 1440) == 0], [true, true]);

        let r = |y, h| Rect { x: 5, y, w: 10, h };
        let covered = |rects: &[Rect], y| rects.iter().any(|r| r.y <= y && y < r.y + r.h);
        // Everything changed, but the first rows are missing and the last ones were cut off.
        let all = with_right_places(&[r(112, 1088)], 112, 1920, 1200);
        assert!((0..1200).all(|y| covered(&all, y)));
        // On a turned screen they are too high.
        let all = with_right_places(&[r(0, 1808)], -112, 1080, 1920);
        assert!((0..1920).all(|y| covered(&all, y)));
        assert!(covered(&with_right_places(&[r(300, 20)], 112, 1920, 1200), 188));
    }
}
