//! KDE Plasma on Wayland, through the standard portal. Sizes are changed with KDE's own `kscreen-doctor`.

use super::{one_screen, Desktop};
use crate::{
    codec::{CaptureSink, Captured},
    native::{self, CaptureControl, Source},
    Sink,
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
    sync::{Arc, Mutex},
    time::Duration,
};

/// Must match the installed .desktop file; the portal remembers permission under this name.
pub const APP_ID: &str = "io.github.slipstream.Host";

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

pub async fn open(fps: u32) -> Result<Desktop> {
    // KWin fixes a stream's top rate when it starts, so the screen must be at its fastest by then.
    let steady = kwin_version().is_none_or(|v| v >= STEADY_SINCE);
    if let Err(e) = raise_rate(fps) {
        eprintln!("the desktop stays at its own refresh rate: {e:#}");
    }
    // Older portals have no registry. They can still work, but will ask the user.
    if let Err(e) = ashpd::register_host_app(AppID::try_from(APP_ID)?).await {
        eprintln!("could not register {APP_ID} with the portal: {e}");
    }
    let remote = RemoteDesktop::new().await.context("no remote desktop portal")?;
    let cast = Screencast::new().await.context("no screen cast portal")?;
    let session = remote.create_session(Default::default()).await?;
    remote
        .select_devices(&session, SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER))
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
        max_fps: fps.max(240),
        size: None,
    };
    let mapping = Arc::new(Mutex::new(vec![stream.mapping_id().map(Into::into)]));
    let eis = remote.connect_to_eis(&session, ConnectToEISOptions::default()).await.context("no input access")?;
    let control = CaptureControl::default();
    let c = control.clone();
    let stream_size = Arc::new(Mutex::new((0, 0)));
    let seen = stream_size.clone();
    Ok(Desktop {
        name: "KDE Plasma (Wayland)",
        screens: one_screen(u32::try_from(w)?, u32::try_from(h)?),
        max_screens: 1,
        capture: Box::new(move |sinks| native::capture(source, &c, &mut Watch { sink: sinks.on(0), size: seen })),
        input: Box::new(move |rx| super::run_ei(eis, mapping, rx)),
        clipboard: Box::new(slip_clipboard::wayland::run),
        set_mode: Box::new(move |screens, fps| {
            let s = screens[0];
            let size = set_mode(Mode { width: s.width, height: s.height, fps }, steady)?;
            // Older versions move a running stream to the new size by themselves, and end it if asked to.
            // KWin 6.8 leaves it at the old size until asked.
            for _ in 0..15 {
                if *stream_size.lock().unwrap_or_else(|e| e.into_inner()) == size {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            control.request(size, fps.max(240));
            Ok(())
        }),
        keep: Box::new((remote, session)),
    })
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
}

/// Reads the first screen from `kscreen-doctor -o`.
fn parse(text: &str) -> Option<Output> {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            plain.push(c);
        }
    }
    let mut lines = plain.lines();
    let name = lines.find_map(|l| l.strip_prefix("Output:"))?.split_whitespace().nth(1)?.to_string();
    let rest: Vec<&str> = lines.take_while(|l| !l.starts_with("Output:")).map(str::trim).collect();
    let line = rest.iter().find_map(|l| l.strip_prefix("Modes:"))?;
    let id = |m: &str| m.split(':').next()?.parse().ok();
    let current = line.split_whitespace().find(|m| m.contains('*')).and_then(id)?;
    let modes = line.split_whitespace().filter_map(|m| {
        let (id, m) = m.split_once(':')?;
        let (size, hz) = m.split_once('@')?;
        let (w, h) = size.split_once('x')?;
        Some((id.parse().ok()?, w.parse().ok()?, h.parse().ok()?, hz.trim_end_matches(['*', '!']).parse().ok()?))
    });
    let modes = modes.collect::<Vec<_>>();
    // Every mode but the built-in one is ours.
    Some(Output { name, current, custom: modes.len().saturating_sub(1), modes })
}

fn find(o: &Output, m: Mode) -> Option<u32> {
    // KWin rounds widths to 8 pixels and rates to what display timings allow.
    let near = o.modes.iter().filter(|(_, w, h, hz)| {
        w.abs_diff(m.width) < 8 && *h == m.height && (hz - m.fps as f32).abs() <= 1.0 + m.fps as f32 * 0.01
    });
    near.min_by(|a, b| (a.3 - m.fps as f32).abs().total_cmp(&(b.3 - m.fps as f32).abs())).map(|m| m.0)
}

fn raise_rate(fps: u32) -> Result<()> {
    let o = parse(&kscreen(&["-o".into()])?).context("cannot read the screen list")?;
    let &(_, width, height, _) = o.modes.iter().find(|m| m.0 == o.current).context("no current mode")?;
    set_mode(Mode { width, height, fps }, true).map(drop)
}

/// Returns the size the screen really got.
fn set_mode(mut m: Mode, steady: bool) -> Result<(u32, u32)> {
    if !steady {
        m.fps = (m.fps * 5 / 2).min(240);
    }
    let read = || parse(&kscreen(&["-o".into()])?).context("cannot read the screen list");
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
    fn reads_kscreen_output() {
        let text = "\x1b[01;32mOutput: \x1b[0;0m1 Virtual-0 bc68\n\tenabled\n\t\x1b[01;34mModes: \x1b[0;0m 1:\x1b[01;32m1920x1080@60.00*\x1b[0;0m!  2:1920x1080@143.88 \n\tCustom modes:\n";
        let o = parse(text).unwrap();
        assert_eq!((o.name.as_str(), o.custom, o.current), ("Virtual-0", 1, 1));
        assert_eq!(o.modes, [(1, 1920, 1080, 60.0), (2, 1920, 1080, 143.88)]);
        let mode = |width, height, fps| Mode { width, height, fps };
        assert_eq!(find(&o, mode(1920, 1080, 144)), Some(2));
        assert_eq!(find(&o, mode(1916, 1080, 60)), Some(1));
        assert_eq!(find(&o, mode(1280, 1080, 60)), None);
        assert_eq!(parse("nothing"), None);
    }
}
