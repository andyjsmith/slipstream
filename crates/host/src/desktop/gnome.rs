//! GNOME on Wayland, through Mutter's own interfaces, which GNOME's built-in remote desktop uses too.
//! They offer a virtual screen that takes the size the capture asks for.

use super::{one_screen, Desktop};
use crate::native::{self, CaptureControl, Source};
use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use std::{collections::HashMap, os::fd::OwnedFd, time::Duration};
use zbus::{
    wire::{self, OwnedObjectPath, OwnedVariant, Variant},
    Connection, Proxy,
};

const REMOTE: &str = "org.gnome.Mutter.RemoteDesktop";
const CAST: &str = "org.gnome.Mutter.ScreenCast";
/// Pointer shape and position arrive beside the picture instead of in it.
const CURSOR_METADATA: u32 = 2;

type Options<'a> = HashMap<&'a str, Variant<'a>>;

pub async fn open(fps: u32) -> Result<Desktop> {
    let bus = Connection::session().await.context("no session bus")?;
    let remote = Proxy::new(&bus, REMOTE, "/org/gnome/Mutter/RemoteDesktop", REMOTE).await?;
    let path: OwnedObjectPath = remote.call("CreateSession", &()).await.context("GNOME refused remote control")?;
    let session = Proxy::new(&bus, REMOTE, path, "org.gnome.Mutter.RemoteDesktop.Session").await?;
    let id: String = session.get_property("SessionId").await?;

    let cast = Proxy::new(&bus, CAST, "/org/gnome/Mutter/ScreenCast", CAST).await?;
    let options = Options::from([("remote-desktop-session-id", Variant::from(id.as_str()))]);
    let path: OwnedObjectPath = cast.call("CreateSession", &(options,)).await.context("GNOME refused screen sharing")?;
    let casting = Proxy::new(&bus, CAST, path, "org.gnome.Mutter.ScreenCast.Session").await?;
    let options =
        Options::from([("cursor-mode", Variant::from(CURSOR_METADATA)), ("is-platform", Variant::from(true))]);
    let path: OwnedObjectPath = casting.call("RecordVirtual", &(options,)).await.context("no virtual screen")?;
    let stream = Proxy::new(&bus, CAST, path, "org.gnome.Mutter.ScreenCast.Stream").await?;
    let params: HashMap<String, OwnedVariant> = stream.get_property("Parameters").await.unwrap_or_default();
    let mapping_id = params.get("mapping-id").and_then(|v| String::try_from(v.clone()).ok());

    let mut added = stream.receive_signal("PipeWireStreamAdded").await?;
    session.call::<_, _, ()>("Start", &()).await.context("GNOME did not start sharing")?;
    let msg = tokio::time::timeout(Duration::from_secs(10), added.next()).await.context("GNOME shared no screen")?;
    let node: u32 = msg.context("GNOME closed the session")?.body().deserialize()?;
    let eis: wire::OwnedFd = session.call("ConnectToEIS", &(Options::new(),)).await.context("no input access")?;
    let eis = OwnedFd::from(eis);

    let (clip, rt) = (session.clone(), tokio::runtime::Handle::current());
    let size = (1920, 1080);
    let control = CaptureControl::default();
    let source = Source { fd: None, node, serial: None, max_fps: fps, size: Some(size) };
    let c = control.clone();
    Ok(Desktop {
        name: "GNOME (Wayland)",
        screens: one_screen(size.0, size.1),
        max_screens: 1,
        capture: Box::new(move |sinks| native::capture(source, &c, &mut sinks.on(0))),
        input: Box::new(move |rx| super::run_ei(eis, mapping_id, rx)),
        clipboard: Box::new(move |rx, changed| rt.block_on(clipboard(clip, rx, changed))),
        set_mode: Box::new(move |screens, fps| {
            let s = screens[0];
            ensure!(control.request((s.width, s.height), fps), "the capture is not running yet");
            Ok(())
        }),
        keep: Box::new((bus, session, casting, stream)),
    })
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
