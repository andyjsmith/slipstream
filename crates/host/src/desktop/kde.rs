//! KDE Plasma on Wayland, through the standard portal. Sizes are changed with KDE's own `kscreen-doctor`.

use super::{
    kde_cast::{Cast, Extra},
    one_screen, scaled_places, Desktop, Mapping, Rate, ScreenMode, TOP_HZ,
};
use crate::{
    codec::{CaptureSink, Captured},
    native::{self, CaptureControl, Source},
    Sink, Sinks,
};
use anyhow::{ensure, Context, Result};
use ashpd::{
    desktop::{
        remote_desktop::{ConnectToEISOptions, DeviceType, RemoteDesktop, SelectDevicesOptions, StartOptions},
        screencast::{CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType},
    },
    AppID,
};
use slip_proto::CursorImage;
use std::{
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

const NO_INPUT: &str = "KDE on Wayland gives input access from Plasma 6 on. Log in to Plasma on X11 instead";
/// Must match the installed .desktop file; the portal remembers permission under this name.
pub const APP_ID: &str = "io.github.slipstream.Host";

/// The start of the names of screens added here.
const EXTRA: &str = "slipstream-";

/// What the screen should be.
#[derive(Debug, Clone, Copy)]
struct Mode {
    width: u32,
    height: u32,
    fps: u32,
}

/// Before this version, KWin's virtual screen started the wait for the next frame only once the last
/// one was drawn, so a 60 Hz screen really gave about 40 FPS. A faster screen makes up for it.
const STEADY_SINCE: (u32, u32) = (6, 8);

/// How often the screen should show a picture for this viewer.
fn hz(rate: Rate, steady: bool) -> u32 {
    if steady || rate.low_cpu { rate.turns() } else { (rate.fps * 5 / 2).min(240) }
}

pub async fn open(fps: u32) -> Result<Desktop> {
    // KWin fixes a stream's top rate when it starts, so the screen must be at its fastest by then.
    let steady = kwin_version().is_none_or(|v| v >= STEADY_SINCE);
    if let Err(e) = raise_rate(if steady { hz(Rate { fps, low_cpu: false }, true) } else { fps }) {
        eprintln!("the desktop stays at its own refresh rate: {e:#}");
    }
    // Older portals have no registry. They can still work, but will ask the user.
    if let Err(e) = ashpd::register_host_app(AppID::try_from(APP_ID)?).await {
        eprintln!("could not register {APP_ID} with the portal: {e}");
    }
    let remote = RemoteDesktop::new().await.context("no remote desktop portal")?;
    ensure!(remote.version() >= 2, NO_INPUT);
    let cast = Screencast::new().await.context("no screen cast portal")?;
    let session = remote.create_session(Default::default()).await?;
    remote
        .select_devices(&session, SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER | DeviceType::TOUCHSCREEN))
        .await?
        .response()?;
    cast.select_sources(
        &session,
        SelectSourcesOptions::default().set_sources(SourceType::MONITOR).set_cursor_mode(CursorMode::METADATA),
    )
    .await?
    .response()?;
    let granted = remote.start(&session, None, StartOptions::default()).await?.response().context("access was not granted")?;
    let stream = granted.streams().first().context("the portal shared no screen")?;
    let (w, h) = stream.size().context("the portal gave no screen size")?;
    let source = Source {
        fd: Some(cast.open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default()).await?),
        node: stream.pipe_wire_node_id(),
        serial: stream.pipewire_serial(),
        // The screen's own rate is the limit; Screen paces what is sent.
        max_fps: TOP_HZ,
        size: None,
    };
    let mapping = Arc::new(Mutex::new(vec![(stream.mapping_id().map(Into::into), (0, 0))]));
    let eis = remote.connect_to_eis(&session, ConnectToEISOptions::default()).await.context(NO_INPUT)?;
    let first = Shown { control: CaptureControl::default(), size: Default::default() };
    let sinks = Arc::new(OnceLock::new());
    let cast = Cast::open().map_err(|e| eprintln!("only one screen: {e:#}")).ok();
    let max_screens = if cast.is_some() { slip_proto::MAX_SCREENS } else { 1 };
    let mut screens = Screens { cast, shown: vec![first.clone()], extra: vec![], borrowed: false, mapping: mapping.clone(), sinks: sinks.clone(), steady, most: TOP_HZ };
    Ok(Desktop {
        name: "KDE Plasma (Wayland)".into(),
        screens: one_screen(u32::try_from(w)?, u32::try_from(h)?),
        max_screens,
        capture: Box::new(move |s| first.watch(source, sinks.get_or_init(|| s).on(0))),
        input: Box::new(move |rx| super::run_ei(eis, mapping, rx)),
        clipboard: Box::new(|rx, changed| slip_clipboard::wayland::run(rx, changed, slip_clipboard::Look::always())),
        own: Box::new(Vec::new),
        set_mode: Box::new(move |want, r| screens.set(want, r)),
        alone: false,
        keep: Box::new((remote, session)),
    })
}

/// Shares a desktop that is on a real screen. It moves to screens of ours, and the real ones stay off as long as those exist.
/// It is unlocked only after that, so that nobody at the computer sees it.
pub async fn borrow(fps: u32, unlock: impl std::future::Future<Output = ()>) -> Result<Desktop> {
    let steady = kwin_version().is_none_or(|v| v >= STEADY_SINCE);
    let own: Vec<_> = outputs().unwrap_or_default().iter().filter(|o| o.priority.is_some()).min_by_key(|o| o.priority).and_then(Output::screen).filter(|_| !super::x11::is_virtual_card()).into_iter().collect();
    let mut cast = Cast::open()?;
    let size = (1920, 1080);
    let mut screen = cast.add(&format!("{EXTRA}0"), size)?;
    let off = outputs().and_then(|all| kscreen(&all.iter().filter(|o| !o.name.contains(EXTRA)).map(|o| format!("output.{}.disable", o.name)).collect::<Vec<_>>()));
    if let Err(e) = off {
        eprintln!("the monitors stay on for a moment: {e:#}");
    }
    unlock.await;
    // Whoever logged in with this account's password has agreed, so nobody has to click a dialog.
    let bus = zbus::Connection::session().await.context("no session bus")?;
    const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
    let store = zbus::Proxy::new(&bus, STORE, "/org/freedesktop/impl/portal/PermissionStore", STORE).await?;
    if let Err(e) = store.call::<_, _, ()>("SetPermission", &("kde-authorized", true, "remote-desktop", APP_ID, vec!["yes"])).await {
        eprintln!("KDE may ask whether the desktop may be shared: {e}");
    }
    if let Err(e) = ashpd::register_host_app(AppID::try_from(APP_ID)?).await {
        eprintln!("could not register {APP_ID} with the portal: {e}");
    }
    let remote = RemoteDesktop::new().await.context("no remote desktop portal")?;
    ensure!(remote.version() >= 2, NO_INPUT);
    let session = remote.create_session(Default::default()).await?;
    remote
        .select_devices(&session, SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER | DeviceType::TOUCHSCREEN))
        .await?
        .response()?;
    remote.start(&session, None, StartOptions::default()).await?.response().context("access was not granted")?;
    let eis = remote.connect_to_eis(&session, ConnectToEISOptions::default()).await.context(NO_INPUT)?;

    if let Err(e) = set_mode(&screen.name, Mode { width: size.0, height: size.1, fps: hz(Rate { fps, low_cpu: false }, steady) }) {
        eprintln!("the screen stays at its own refresh rate: {e:#}");
    }
    let source = Source { fd: None, node: cast.picture(&mut screen)?, serial: None, max_fps: TOP_HZ, size: None };
    let mapping = Arc::new(Mutex::new(vec![(None, (0, 0))]));
    let first = Shown { control: CaptureControl::default(), size: Default::default() };
    let sinks = Arc::new(OnceLock::new());
    let mut screens =
        Screens { cast: Some(cast), shown: vec![first.clone()], extra: vec![screen], borrowed: true, mapping: mapping.clone(), sinks: sinks.clone(), steady, most: TOP_HZ };
    Ok(Desktop {
        name: "KDE Plasma (Wayland)".into(),
        screens: one_screen(size.0, size.1),
        max_screens: slip_proto::MAX_SCREENS,
        capture: Box::new(move |s| first.watch(source, sinks.get_or_init(|| s).on(0))),
        input: Box::new(move |rx| super::run_ei(eis, mapping, rx)),
        clipboard: Box::new(|rx, changed| slip_clipboard::wayland::run(rx, changed, slip_clipboard::Look::always())),
        own: Box::new(move || own.clone()),
        set_mode: Box::new(move |want, r| screens.set(want, r)),
        alone: true,
        keep: Box::new((remote, session)),
    })
}

/// A screen whose pictures are being taken.
#[derive(Clone)]
struct Shown {
    control: CaptureControl,
    /// The size of the latest one.
    size: Arc<Mutex<(u32, u32)>>,
}

impl Shown {
    fn watch(&self, source: Source, sink: Sink) -> Result<()> {
        native::capture(source, &self.control, &mut Watch { sink, size: self.size.clone() })
    }
}

/// Adds, removes and arranges screens. The first is there from the start.
struct Screens {
    cast: Option<Cast>,
    shown: Vec<Shown>,
    extra: Vec<Extra>,
    /// The first screen is one of ours as well, and all others are kept off.
    borrowed: bool,
    mapping: Mapping,
    sinks: Arc<OnceLock<Sinks>>,
    steady: bool,
    /// How often the streams take a picture at most.
    most: u32,
}

impl Screens {
    fn set(&mut self, want: &[ScreenMode], rate: Rate) -> Result<()> {
        let sinks = self.sinks.get().context("the capture is not running yet")?.clone();
        let want = &want[..if self.cast.is_some() { want.len() } else { 1 }];
        // How many screens are not in `extra`.
        let given = usize::from(!self.borrowed);
        self.extra.truncate(want.len() - given);
        self.shown.truncate(want.len());
        let mut others: Vec<_> = outputs()?.into_iter().map(|o| o.name).filter(|n| !n.contains(EXTRA)).collect();
        others.truncate(if self.borrowed { others.len() } else { 1 });
        if let Some(cast) = &mut self.cast {
            for (i, m) in want.iter().enumerate().skip(given + self.extra.len()) {
                self.extra.push(cast.add(&format!("{EXTRA}{i}"), (m.width, m.height))?);
            }
        }
        ensure!(self.borrowed || !others.is_empty(), "no screen");
        let names: Vec<String> = others.iter().take(given).cloned().chain(self.extra.iter().map(|e| e.name.clone())).collect();
        let mut sizes = vec![];
        for (name, m) in names.iter().zip(want) {
            sizes.push(set_mode(name, Mode { width: m.width, height: m.height, fps: hz(rate, self.steady) })?);
        }
        // Where the desktop keeps its own scale, that is the one which says how much room a screen takes.
        let now = if want.len() > 1 && want.iter().any(|m| m.scale == 0) { outputs()? } else { vec![] };
        let kept = |name: &String| now.iter().find(|o| o.name == *name).map_or(1.0, |o| o.scale);
        let scales: Vec<f64> = names.iter().zip(want).map(|(n, m)| if m.scale == 0 { kept(n) } else { f64::from(m.scale) / 100.0 }).collect();
        // KWin rounds widths, and the screens still have to touch.
        let rounded: Vec<f64> = (0..want.len()).map(|i| scales[i] * f64::from(want[i].width) / f64::from(sizes[i].0)).collect();
        let places = scaled_places(want, &rounded);
        let mut args = vec![];
        for (i, name) in names.iter().enumerate() {
            let (x, y) = places[i];
            args.push(format!("output.{name}.position.{x},{y}"));
            args.push(format!("output.{name}.priority.{}", i + 1));
            if want[i].scale != 0 {
                args.push(format!("output.{name}.scale.{}", scales[i]));
            }
        }
        if self.borrowed {
            args.extend(others.iter().map(|name| format!("output.{name}.disable")));
        }
        if names.len() > 1 || want[0].scale != 0 || self.borrowed {
            kscreen(&args)?;
        }
        {
            let mut mapping = self.mapping.lock().unwrap_or_else(|e| e.into_inner());
            mapping.truncate(1);
            mapping[0].1 = places[0];
            mapping.extend(places[1..].iter().map(|p| (None, *p)));
        }
        // Only now, as KWin keeps a stream at the rate that the screen has when it starts.
        for i in self.shown.len()..want.len() {
            let cast = self.cast.as_mut().context("only one screen")?;
            let node = cast.picture(&mut self.extra[i - given])?;
            let source = Source { fd: None, node, serial: None, max_fps: TOP_HZ, size: None };
            let new = Shown { control: CaptureControl::default(), size: Default::default() };
            let (it, sink) = (new.clone(), sinks.on(i));
            // Ends with the screen. The first one's end is the desktop's.
            std::thread::Builder::new().name(format!("capture {i}")).spawn(move || drop(it.watch(source, sink)))?;
            self.shown.push(new);
        }
        // KWin draws for a stream as often as that allows, whatever the rate of the screen is.
        let most = rate.turns();
        // Older versions move a running stream to the new size by themselves, and end it if asked to.
        // KWin 6.8 leaves it at the old size until asked.
        if self.steady {
            for (s, size) in self.shown.iter().zip(&sizes) {
                if self.most != most || *size != *s.size.lock().unwrap_or_else(|e| e.into_inner()) {
                    s.control.request(*size, most);
                }
            }
            self.most = most;
            return Ok(());
        }
        let late = |s: &Shown, size| *s.size.lock().unwrap_or_else(|e| e.into_inner()) != size;
        for _ in 0..15 {
            if !self.shown.iter().zip(&sizes).any(|(s, size)| late(s, *size)) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        for (s, size) in self.shown.iter().zip(sizes).filter(|(s, size)| late(s, *size)) {
            s.control.request(size, TOP_HZ);
        }
        Ok(())
    }
}

/// Notes the size of the pictures on their way through.
struct Watch {
    sink: Sink,
    size: Arc<Mutex<(u32, u32)>>,
}

impl CaptureSink for Watch {
    fn frame(&mut self, f: Captured<'_>) {
        *self.size.lock().unwrap_or_else(|e| e.into_inner()) = (f.width as u32, f.height as u32);
        self.sink.frame(f);
    }
    fn cursor(&mut self, c: Option<CursorImage>) {
        self.sink.cursor(c);
    }
}

fn kwin_version() -> Option<(u32, u32)> {
    let out = Command::new("kwin_wayland").arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut parts = text.split_whitespace().last()?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn kscreen(args: &[String]) -> Result<String> {
    let out = Command::new("kscreen-doctor").args(args).env("QT_QPA_PLATFORM", "wayland").output();
    let out = out.context("kscreen-doctor is needed to change the screen size")?;
    ensure!(out.status.success(), "kscreen-doctor failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[derive(Debug, PartialEq)]
struct Output {
    name: String,
    /// Mode number, width, height, refresh rate.
    modes: Vec<(u32, u32, u32, f32)>,
    custom: usize,
    current: u32,
    scale: f64,
    /// The lowest is the main one. None if it is not in use.
    priority: Option<u32>,
    /// By a quarter, so that it is as wide as its modes are high.
    turned: bool,
}

impl Output {
    fn screen(&self) -> Option<ScreenMode> {
        let &(_, width, height, _) = self.modes.iter().find(|m| m.0 == self.current)?;
        let (width, height) = if self.turned { (height, width) } else { (width, height) };
        Some(ScreenMode { x: 0, y: 0, width, height, scale: (self.scale * 100.0).round() as u32 })
    }
}

/// Reads the screens from `kscreen-doctor -o`.
fn parse(text: &str) -> Vec<Output> {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            plain.push(c);
        }
    }
    plain.split("Output:").skip(1).filter_map(parse_one).collect()
}

fn parse_one(text: &str) -> Option<Output> {
    // Older versions say "primary".
    let words: Vec<_> = text.split_whitespace().collect();
    let after = |name: &str| words.iter().position(|w| *w == name).and_then(|i| words.get(i + 1)?.parse::<u32>().ok());
    let place = after("priority").unwrap_or(if words.contains(&"primary") { 0 } else { u32::MAX });
    let priority = words.contains(&"enabled").then_some(place);
    let turned = matches!(after("Rotation:"), Some(2 | 8));
    let mut lines = text.lines();
    let name = lines.next()?.split_whitespace().nth(1)?.to_string();
    let line = lines.find_map(|l| l.trim().strip_prefix("Modes:"))?;
    let id = |m: &str| m.split(':').next()?.parse().ok();
    let current = line.split_whitespace().find(|m| m.contains('*')).and_then(id)?;
    let modes = line.split_whitespace().filter_map(|m| {
        let (id, m) = m.split_once(':')?;
        let (size, hz) = m.split_once('@')?;
        let (w, h) = size.split_once('x')?;
        Some((id.parse().ok()?, w.parse().ok()?, h.parse().ok()?, hz.trim_end_matches(['*', '!']).parse().ok()?))
    });
    let modes = modes.collect::<Vec<_>>();
    let scale = lines.find_map(|l| l.trim().strip_prefix("Scale:")?.trim().parse().ok()).filter(|s| *s > 0.0).unwrap_or(1.0);
    // Every mode but the built-in one is ours.
    Some(Output { name, current, scale, custom: modes.len().saturating_sub(1), modes, priority, turned })
}

fn outputs() -> Result<Vec<Output>> {
    Ok(parse(&kscreen(&["-o".into()])?))
}

fn find(o: &Output, m: Mode) -> Option<u32> {
    // KWin rounds widths to 8 pixels and rates to what display timings allow.
    let near = o.modes.iter().filter(|(_, w, h, hz)| {
        w.abs_diff(m.width) < 8 && *h == m.height && (hz - m.fps as f32).abs() <= 1.0 + m.fps as f32 * 0.01
    });
    near.min_by(|a, b| (a.3 - m.fps as f32).abs().total_cmp(&(b.3 - m.fps as f32).abs())).map(|m| m.0)
}

fn raise_rate(fps: u32) -> Result<()> {
    let o = outputs()?.into_iter().next().context("cannot read the screen list")?;
    let &(_, width, height, _) = o.modes.iter().find(|m| m.0 == o.current).context("no current mode")?;
    set_mode(&o.name, Mode { width, height, fps }).map(drop)
}

/// Returns the size the screen really got.
fn set_mode(name: &str, m: Mode) -> Result<(u32, u32)> {
    let read = || outputs()?.into_iter().find(|o| o.name == name).with_context(|| format!("the screen {name} is gone"));
    let mut o = read()?;
    if find(&o, m).is_none() {
        // Old sizes would pile up in KDE's settings with every resize.
        if o.custom >= 6 {
            kscreen(&[format!("output.{}.removeCustomMode.0", o.name)])?;
        }
        kscreen(&[format!("output.{}.addCustomMode.{}.{}.{}.full", o.name, m.width, m.height, m.fps * 1000)])?;
        for _ in 0..20 {
            o = read()?;
            if find(&o, m).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let id = find(&o, m).with_context(|| format!("KWin did not accept {m:?}"))?;
    kscreen(&[format!("output.{}.mode.{id}", o.name)])?;
    o.modes.iter().find(|x| x.0 == id).map(|x| (x.1, x.2)).context("the mode is gone")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_are_faster_than_the_viewer() {
        let hz = |fps, low_cpu, steady| super::hz(Rate { fps, low_cpu }, steady);
        assert_eq!([30, 60, 144, 240].map(|fps| hz(fps, false, true)), [30, 80, 288, 480]);
        assert_eq!([30, 60, 240].map(|fps| hz(fps, false, false)), [75, 150, 240]);
        assert_eq!([30, 60].map(|fps| hz(fps, true, false)), [30, 60]);
    }

    #[test]
    fn reads_kscreen_output() {
        let text = "\x1b[01;32mOutput: \x1b[0;0m1 Virtual-0 bc68\n\tenabled\n\t\x1b[01;34mModes: \x1b[0;0m 1:\x1b[01;32m1920x1080@60.00*\x1b[0;0m!  2:1920x1080@143.88 \n\tCustom modes:\nOutput: 2 Virtual-b\n\tModes: 1:800x600@60.00*\n\tScale: 1.5\n";
        let all = parse(text);
        assert_eq!((all.len(), all[1].name.as_str(), all[1].modes.len()), (2, "Virtual-b", 1));
        assert_eq!((all[0].scale, all[1].scale), (1.0, 1.5));
        let o = &all[0];
        assert_eq!((o.name.as_str(), o.custom, o.current), ("Virtual-0", 1, 1));
        assert_eq!(o.modes, [(1, 1920, 1080, 60.0), (2, 1920, 1080, 143.88)]);
        let mode = |width, height, fps| Mode { width, height, fps };
        assert_eq!(find(o, mode(1920, 1080, 144)), Some(2));
        assert_eq!(find(o, mode(1916, 1080, 60)), Some(1));
        assert_eq!(find(o, mode(1280, 1080, 60)), None);
        assert_eq!(parse("nothing"), []);
        let real = "Output: 1 DP-1 a\n\tenabled\n\tpriority 2\n\tModes: 1:1920x1080@60.00*!\n\tScale: 1\n\tRotation: 8\nOutput: 2 DP-2 b\n\tdisabled\n\tpriority 0\n\tModes: 1:800x600@60.00*\n";
        let all = parse(real);
        assert_eq!((all[0].priority, all[1].priority), (Some(2), None));
        assert_eq!(all[0].screen(), Some(ScreenMode { x: 0, y: 0, width: 1080, height: 1920, scale: 100 }));
    }
}
