//! GNOME on Wayland, through Mutter's own interfaces, which GNOME's built-in remote desktop uses too.
//! They offer a virtual screen that takes the size the capture asks for.

use super::{Desktop, Mode};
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

    let size = (1920, 1080);
    let control = CaptureControl::default();
    let source = Source { fd: None, node, serial: None, max_fps: fps, size: Some(size) };
    let c = control.clone();
    Ok(Desktop {
        name: "GNOME (Wayland)",
        size,
        capture: Box::new(move |mut sink| native::capture(source, &c, &mut sink)),
        input: Box::new(move |rx| super::run_ei(eis, mapping_id, rx)),
        set_mode: Box::new(move |m: Mode| {
            ensure!(control.request((m.width, m.height), m.fps), "the capture is not running yet");
            Ok(())
        }),
        keep: Box::new((bus, session, casting, stream)),
    })
}
