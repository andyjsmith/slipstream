//! A virtual machine's screen, keyboard, mouse and sound, straight from QEMU. Nothing runs inside the machine, and it
//! needs no network. This works from the moment it is switched on, through its firmware, its boot menu and any crash.
//!
//! QEMU must be started with a display and a control socket for this, for example with these options:
//!   -display dbus,p2p=yes,audiodev=slipaudio -chardev socket,id=slip,path=/run/vm.slip,server=on,wait=off -mon chardev=slip,mode=control
//! Sound needs these as well, and a sound card with audiodev=slipaudio. Without it, leave out the audiodev above.
//!   -audiodev dbus,id=slipaudio,out.frequency=48000

use super::{agent::{greeting, Agent, AGENT}, gl::{Job, Reader, Scanout}, one_screen, Desktop, ScreenMode};
use crate::{
    codec::{CaptureSink, Captured, Rect},
    native::monotonic_us,
    Sinks,
};
use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use slip_clipboard::Copied;
use serde_json::json;
use slip_net::quinn::{RecvStream, SendStream};
use slip_proto::{ClientMsg, CursorImage, MouseButton};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::{net::UnixStream, process::CommandExt}},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedReceiver;
use zbus::{connection::Builder, message::Type, proxy::CacheProperties, wire::{self, Variant}, Connection, Message, MessageStream, Proxy};

const ROOT: &str = "/org/qemu/Display1";
/// Without a message bus in between, names lead nowhere, but the library wants one.
const NAME: &str = "org.qemu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Pixels as 32-bit numbers without and with transparency, and 16-bit ones, as QEMU names them.
const XRGB: u32 = 0x2002_0888;
const ARGB: u32 = 0x2002_8888;
const RGB565: u32 = 0x1002_0565;

/// Opens the machine's screen. With `wait`, only once it runs.
/// With `agent`, also takes over the machine's SPICE agent, and shares the clipboard if `clipboard` says so.
pub async fn open(control: &Path, wait: bool, agent: bool, clipboard: bool) -> Result<Desktop> {
    let mut waiting = false;
    let bus = loop {
        match connect(control).await {
            Ok(bus) => break bus,
            Err(e) if !wait => return Err(e),
            Err(e) if !waiting => {
                eprintln!("waiting for the virtual machine: {e:#}");
                waiting = true;
            }
            Err(_) => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let vm = proxy(&bus, "VM", "VM").await?;
    let name: String = vm.get_property("Name").await.unwrap_or_default();
    let mut found = None;
    for id in vm.get_property::<Vec<u32>>("ConsoleIDs").await.context("QEMU shows no screens")? {
        let console = proxy(&bus, &format!("Console_{id}"), "Console").await?;
        if console.get_property::<String>("Type").await? == "Graphic" {
            found = Some((id, console));
            break;
        }
    }
    let (id, console) = found.context("the virtual machine has no graphics card")?;
    let size: (u32, u32) = (console.get_property("Width").await?, console.get_property("Height").await?);

    let canvas = Arc::new(Canvas::default());
    let (on, end) = (canvas.clone(), canvas.clone());
    let mut reader = None;
    let draw = move |m: &Message| {
        if let Some(job) = drawn(m)? {
            // Few machines have such a graphics card.
            if reader.is_none() && matches!(job, Job::Show(_)) {
                reader = Some(Reader::start(on.clone())?);
            }
            if let Some(r) = &reader {
                r.run(job);
            }
            return Ok(None);
        }
        let r = on.lock().message(m);
        on.wake.notify_all();
        r.map(|()| None)
    };
    let ended = move |e| {
        end.lock().ended = Some(e);
        end.wake.notify_all();
    };
    listen(&console, "RegisterListener", draw, ended).await?;
    if let Err(e) = sound(&bus).await {
        eprintln!("no sound from the virtual machine: {e:#}");
    } else if let Err(e) = microphone(&bus).await {
        eprintln!("no microphone for the virtual machine: {e:#}");
    } else {
        RECORDS.store(true, Relaxed);
    }

    let keyboard = proxy(&bus, &format!("Console_{id}"), "Keyboard").await?;
    let mouse = proxy(&bus, &format!("Console_{id}"), "Mouse").await?;
    let monitor = proxy(&bus, &format!("Console_{id}"), "UIInfo").await?;
    let mut rated = monitor.get_property::<bool>("Supported").await.unwrap_or(false);
    let fps = Arc::new(AtomicU32::new(60));
    // Now, while this may still have root's rights.
    if let Err(e) = Usb::start(control).map(|u| USB.set(u)) {
        eprintln!("no USB devices for the virtual machine: {e:#}");
    }
    let mut helper = Helper::start(control).inspect_err(|e| eprintln!("no mouse for games: {e:#}")).ok();
    if let Some((h, port)) = helper.as_mut().filter(|_| agent).and_then(|h| h.port.take().map(|p| (h, p))) {
        if h.ask("agent").unwrap_or(false) {
            let _ = AGENT.set(Agent::new(port)?);
        }
    }
    let (rate, for_input, rt) = (fps.clone(), canvas.clone(), tokio::runtime::Handle::current());
    let (input_rt, clip_rt, clip_bus) = (rt.clone(), rt.clone(), bus.clone());
    let mut fixed = false;
    Ok(Desktop {
        name: if name.is_empty() { "Virtual machine".into() } else { format!("Virtual machine {name}").into() },
        screens: one_screen(size.0.max(1), size.1.max(1)),
        max_screens: 1,
        capture: Box::new(move |sinks| capture(&sinks, &canvas, &rate)),
        input: Box::new(move |rx| input_rt.block_on(input(rx, &keyboard, &mouse, &for_input, helper))),
        clipboard: Box::new(move |incoming, changed| match AGENT.get() {
            Some(a) => clip_rt.block_on(a.run(incoming, changed, clipboard)),
            None => clip_rt.block_on(text_only(&clip_bus, incoming, changed)),
        }),
        own: Box::new(Vec::new),
        set_mode: Box::new(move |screens, r| {
            fps.store(r.fps, Relaxed);
            let Some(s) = screens.first() else { return Ok(()) };
            if rated {
                match rt.block_on(monitor_info(&monitor, s, r.hz())) {
                    Err(e) => eprintln!("the monitor keeps its refresh rate: {e:#}"),
                    ok => return ok,
                }
                rated = false;
            }
            match rt.block_on(resize(&console, s)) {
                // Standard VGA. Asking again would not help, and the viewer scales the picture.
                Err(e) if format!("{e:#}").contains("Error.Unsupported") => {
                    if !std::mem::replace(&mut fixed, true) {
                        eprintln!("this graphics card does not follow the viewer's window: the virtio one does");
                    }
                    Ok(())
                }
                r => r,
            }
        }),
        alone: false,
        keep: Box::new(bus),
    })
}

async fn proxy(bus: &Connection, object: &str, interface: &str) -> Result<Proxy<'static>> {
    let p = zbus::proxy::Builder::new(bus)
        .destination(NAME)
        .path(format!("{ROOT}/{object}"))
        .interface(format!("org.qemu.Display1.{interface}"))
        .cache_properties(CacheProperties::No);
    Ok(p.build().await?)
}

/// As on a screen with 96 pixels per inch.
fn millimeters(pixels: u32) -> u16 {
    (pixels * 254 / 960).min(u16::MAX.into()) as u16
}

/// Tells the machine how large its monitor is. Whether it follows is up to its system.
async fn resize(console: &Proxy<'static>, s: &ScreenMode) -> Result<()> {
    let info = (millimeters(s.width), millimeters(s.height), 0i32, 0i32, s.width, s.height);
    console.call::<_, _, ()>("SetUIInfo", &info).await.context("set the size of the screen")
}

/// The same, and how often its monitor shows a picture, which is how often Linux draws one. QEMU can do that since 11.2.
async fn monitor_info(monitor: &Proxy<'static>, s: &ScreenMode, hz: u32) -> Result<()> {
    let info = HashMap::from([
        ("width_mm", Variant::from(millimeters(s.width))),
        ("height_mm", Variant::from(millimeters(s.height))),
        ("width", Variant::from(s.width)),
        ("height", Variant::from(s.height)),
        ("refresh_rate", Variant::from(rate_for(s, hz) * 1000)),
    ]);
    monitor.call::<_, _, ()>("Apply", &(info,)).await.context("set the size and rate of the screen")
}

/// The highest rate up to `hz` that a monitor's description has room for in its plain form, which every system can read.
/// Large screens need the other form at any rate.
fn rate_for(s: &ScreenMode, hz: u32) -> u32 {
    // QEMU's timings have so many pixels that are never seen.
    let pixels = u64::from(s.width) * 135 / 100 * (u64::from(s.height) * 1035 / 1000);
    let room = (655_350_000 / pixels.max(1)) as u32;
    if room < 60 { hz } else { hz.min(room) }
}

/// Asks QEMU through its control socket to take one end of a new connection to its display.
async fn connect(control: &Path) -> Result<Connection> {
    let path = control.to_owned();
    let ours = tokio::task::spawn_blocking(move || -> Result<UnixStream> {
        let mut qmp = Qmp::open(&path)?;
        let (ours, theirs) = UnixStream::pair()?;
        qmp.command(r#"{"execute":"getfd","arguments":{"fdname":"slipstream"}}"#, Some(&theirs))?;
        let r = qmp.command(r#"{"execute":"add_client","arguments":{"protocol":"@dbus-display","fdname":"slipstream"}}"#, None);
        r.context("this virtual machine was started without -display dbus,p2p=yes; on Proxmox, \"slip-proxmox on\" sets that")?;
        Ok(ours)
    });
    let ours = tokio::time::timeout(Duration::from_secs(10), ours).await.context("the control socket does not answer; is something else using it?")???;
    let bus = Builder::unix_stream(ours).p2p().build();
    Ok(tokio::time::timeout(Duration::from_secs(10), bus).await.context("QEMU's display does not answer")??)
}

/// QEMU's control protocol: one line of JSON for each command, answer and event.
struct Qmp(BufReader<UnixStream>);

impl Qmp {
    fn open(path: &Path) -> Result<Self> {
        let s = UnixStream::connect(path).with_context(|| format!("{}", path.display()))?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut q = Self(BufReader::new(s));
        let mut hello = String::new();
        q.0.read_line(&mut hello)?;
        ensure!(hello.starts_with(r#"{"QMP""#), "this is not a QEMU control socket");
        q.command(r#"{"execute":"qmp_capabilities"}"#, None)?;
        Ok(q)
    }

    /// Returns the answer as it came.
    fn command(&mut self, line: &str, pass: Option<&UnixStream>) -> Result<String> {
        let s = self.0.get_mut();
        match pass {
            Some(fd) => send_with(s, line.as_bytes(), fd.as_raw_fd())?,
            None => s.write_all(line.as_bytes())?,
        }
        s.write_all(b"\n")?;
        loop {
            let mut answer = String::new();
            ensure!(self.0.read_line(&mut answer)? > 0, "QEMU closed the control socket");
            if answer.starts_with(r#"{"return""#) {
                return Ok(answer);
            }
            ensure!(!answer.starts_with(r#"{"error""#), "QEMU refused: {}", answer.trim());
        }
    }
}

/// A machine with a tablet hears of places only, but games want movements. So it gets a USB mouse while one runs. Its PS/2
/// mouse is the second choice, as Linux ignores that one while it knows VMware's kind of mouse, which QEMU also has.
struct GameMouse {
    control: PathBuf,
    /// The tablet, which gets its place back afterward.
    tablet: Option<u64>,
    plugged: bool,
    gave_tablet: bool,
}

impl GameMouse {
    fn mice(qmp: &mut Qmp) -> Result<serde_json::Value> {
        Ok(serde_json::from_str::<serde_json::Value>(&qmp.command(r#"{"execute":"query-mice"}"#, None)?)?["return"].take())
    }

    /// Proxmox gives machines with a SPICE display no tablet. Their PS/2 mouse knows no places, so the pointer would drift.
    fn tablet(&mut self) -> Result<()> {
        let mut qmp = Qmp::open(&self.control)?;
        if mouse(&Self::mice(&mut qmp)?, |m| m["name"] == USB_TABLET).is_none() {
            qmp.command(r#"{"execute":"device_add","arguments":{"driver":"usb-tablet","id":"slipstream-tablet"}}"#, None)?;
            self.gave_tablet = true;
        } else {
            // One that was left behind goes at the end as well.
            self.gave_tablet = qmp.command(r#"{"execute":"qom-list","arguments":{"path":"/machine/peripheral"}}"#, None)?.contains("slipstream-tablet");
        }
        Ok(())
    }

    fn choose(qmp: &mut Qmp, n: u64) -> Result<()> {
        let line = format!(r#"{{"execute":"human-monitor-command","arguments":{{"command-line":"mouse_set {n}"}}}}"#);
        qmp.command(&line, None).map(drop)
    }

    fn start(&mut self) -> Result<()> {
        let mut qmp = Qmp::open(&self.control)?;
        let mut mice = Self::mice(&mut qmp)?;
        self.tablet = mouse(&mice, |m| m["current"] == true);
        if !self.plugged {
            let r = qmp.command(r#"{"execute":"device_add","arguments":{"driver":"usb-mouse","id":"slipstream-mouse"}}"#, None);
            // One that was left behind counts as well.
            self.plugged = r.is_ok() || mouse(&mice, |m| m["name"] == USB_MOUSE).is_some();
            mice = Self::mice(&mut qmp)?;
        }
        let usb = mouse(&mice, |m| m["name"] == USB_MOUSE);
        Self::choose(&mut qmp, usb.or_else(|| mouse(&mice, |m| m["absolute"] == false)).context("there is no mouse for games")?)
    }

    /// The pointer goes by places again. The mouse stays, since a game may want it again in a moment.
    fn pause(&mut self) -> Result<()> {
        let Some(n) = self.tablet.take() else { return Ok(()) };
        Self::choose(&mut Qmp::open(&self.control)?, n)
    }

    /// Leaves the machine as it was: with another device in it, it could not move to another computer.
    fn end(&mut self) -> Result<()> {
        let paused = self.pause();
        if std::mem::take(&mut self.plugged) {
            Qmp::open(&self.control)?.command(r#"{"execute":"device_del","arguments":{"id":"slipstream-mouse"}}"#, None)?;
        }
        if std::mem::take(&mut self.gave_tablet) {
            Qmp::open(&self.control)?.command(r#"{"execute":"device_del","arguments":{"id":"slipstream-tablet"}}"#, None)?;
        }
        paused
    }
}

impl Drop for GameMouse {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

const USB_MOUSE: &str = "QEMU HID Mouse";
const USB_TABLET: &str = "QEMU HID Tablet";

fn mouse(mice: &serde_json::Value, wanted: impl Fn(&serde_json::Value) -> bool) -> Option<u64> {
    mice.as_array()?.iter().find(|m| wanted(m))?["index"].as_u64()
}

/// Lets us talk to the SPICE agent in the machine. QEMU connects it to SPICE viewers or to its own clipboard, but can change
/// that while the machine runs. Afterward, it goes back to where it was.
struct Port {
    control: PathBuf,
    /// Our end of the connection, and QEMU's.
    ends: [UnixStream; 2],
    /// The name of the port, and what it was connected to.
    was: Option<(String, serde_json::Value)>,
}

impl Port {
    fn change(qmp: &mut Qmp, id: &str, to: &serde_json::Value) -> Result<()> {
        let c = serde_json::json!({"execute": "chardev-change", "arguments": {"id": id, "backend": to}});
        qmp.command(&c.to_string(), None).map(drop)
    }

    fn connect(&self, qmp: &mut Qmp, id: &str) -> Result<()> {
        qmp.command(r#"{"execute":"getfd","arguments":{"fdname":"slipagent"}}"#, Some(&self.ends[1]))?;
        Self::change(qmp, id, &serde_json::json!({"type": "socket", "data": {"addr": {"type": "fd", "data": {"str": "slipagent"}}, "server": false}}))
    }

    fn take(&mut self) -> Result<()> {
        let mut qmp = Qmp::open(&self.control)?;
        let all: serde_json::Value = serde_json::from_str(&qmp.command(r#"{"execute":"query-chardev"}"#, None)?)?;
        let text = |c: &serde_json::Value, k: &str| c[k].as_str().unwrap_or_default().to_owned();
        let mut ports = all["return"].as_array().context("no answer")?.iter().map(|c| (text(c, "label"), text(c, "filename")));
        // Under this name on Proxmox. Then it also counts if it was left behind.
        let (id, kind) = ports.find(|(id, kind)| id == "vdagent" || kind == "qemu-vdagent").context("the machine has no port for an agent")?;
        let was = match kind.as_str() {
            // The mouse stays with the tablet, see scripts/proxmox.sh.
            "qemu-vdagent" => serde_json::json!({"type": "qemu-vdagent", "data": {"mouse": false, "clipboard": true}}),
            _ => serde_json::json!({"type": "spicevmc", "data": {"type": "vdagent"}}),
        };
        self.connect(&mut qmp, &id)?;
        self.was = Some((id, was));
        Ok(())
    }

    /// Sends the agent something, and waits until QEMU has passed it on. Without an agent, it never does.
    fn say(&self, what: &[u8]) {
        let _ = (&self.ends[0]).write_all(what);
        let start = Instant::now();
        let mut left = 1;
        while left > 0 && start.elapsed() < Duration::from_millis(200) {
            std::thread::sleep(Duration::from_micros(100));
            // SAFETY: asks how much of what was sent has not been read yet.
            if unsafe { libc::ioctl(self.ends[0].as_raw_fd(), libc::TIOCOUTQ, &mut left) } != 0 {
                break;
            }
        }
    }

    /// The agent for Windows does not notice that its port was closed for a moment, and SPICE then waits for it forever. But
    /// it starts again when it cannot write, as it cannot if the port is closed while it answers many questions. It gives
    /// up only when it hears something once more.
    fn give_back(&self, id: &str, was: &serde_json::Value) -> Result<()> {
        let mut qmp = Qmp::open(&self.control)?;
        self.ends[0].set_nonblocking(false)?;
        // What it says must not pile up. QEMU holds back the rest until there is room at this end, and if this end goes away
        // meanwhile, it does so forever.
        let mut answers = self.ends[0].try_clone()?;
        std::thread::spawn(move || std::io::copy(&mut answers, &mut std::io::sink()));
        std::thread::sleep(Duration::from_millis(50));
        self.say(&greeting(true).repeat(500));
        Self::change(&mut qmp, id, was)?;
        std::thread::sleep(Duration::from_millis(300));
        self.connect(&mut qmp, id)?;
        self.say(&greeting(false));
        std::thread::sleep(Duration::from_millis(20));
        Self::change(&mut qmp, id, was)
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        if let Some((id, was)) = self.was.take() {
            // Fails if the machine was switched off.
            let _ = self.give_back(&id, &was);
        }
    }
}

/// The part that changes the mouse and the agent's port, as a process of its own. On Proxmox that takes root, while the one
/// that listens to viewers has given up root's rights by then. It does what the words it knows say, and tidies up at the
/// end. `ends` are the two ends of a connection for the agent.
pub fn helper(control: &Path, ends: &[i32], usb: Option<i32>) -> Result<()> {
    // It ends with its input, after which there is something left to do.
    // SAFETY: plain system calls.
    unsafe { let _ = [libc::SIGTERM, libc::SIGINT].map(|n| libc::signal(n, libc::SIG_IGN)); };
    let mut mouse = GameMouse { control: control.to_owned(), tablet: None, plugged: false, gave_tablet: false };
    // SAFETY: whoever started this opened them for it, and nothing else here knows them.
    let ends: Vec<UnixStream> = ends.iter().map(|fd| unsafe { UnixStream::from_raw_fd(*fd) }).collect();
    let mut port = ends.try_into().ok().map(|ends| Port { control: control.to_owned(), ends, was: None });
    // SAFETY: as above.
    let mut plugs = Plugs { control: control.to_owned(), used: BTreeSet::new(), controller: false, hand: usb.map(|fd| unsafe { UnixStream::from_raw_fd(fd) }) };
    for word in std::io::stdin().lines() {
        let word = word?;
        let done = match word.as_str() {
            "usb?" => plugs.possible(),
            w if w.starts_with("plug ") => w[5..].split_once(' ').and_then(|(n, s)| Some((n.parse().ok()?, s.parse().ok()?))).context("no numbers").and_then(|(n, s)| plugs.plug(n, s)),
            w if w.starts_with("unplug ") => w[7..].parse().context("no number").and_then(|n| plugs.unplug(n)),
            "tablet" => mouse.tablet(),
            "start" => mouse.start(),
            "pause" => mouse.pause(),
            "end" => mouse.end(),
            "agent" => port.as_mut().context("no connection for it").and_then(Port::take),
            _ => anyhow::bail!("not a word this knows"),
        };
        println!("{}", if done.is_ok() { "yes" } else { "no" });
        if let Err(e) = done {
            eprintln!("the virtual machine's mouse, agent, or USB devices: {e:#}");
        }
    }
    Ok(())
}

/// USB devices in the machine that stand for those of a viewer.
struct Plugs {
    control: PathBuf,
    used: BTreeSet<u32>,
    /// Whether the machine got a USB controller for them.
    controller: bool,
    /// Takes our ends of the connections to QEMU.
    hand: Option<UnixStream>,
}

/// More than anyone needs, but a viewer must not fill the machine with them.
const PLUGS: u32 = 8;

impl Plugs {
    fn possible(&self) -> Result<()> {
        ensure!(self.hand.is_some(), "no connection for it");
        Qmp::open(&self.control)?.command(r#"{"execute":"device-list-properties","arguments":{"typename":"usb-redir"}}"#, None).context("this QEMU has no usb-redir").map(drop)
    }

    /// `speed` is as in [`slip_proto::UsbDevice`].
    fn plug(&mut self, n: u32, speed: u32) -> Result<()> {
        ensure!(n < PLUGS, "too many USB devices");
        let hand = self.hand.as_ref().context("no connection for it")?;
        let mut qmp = Qmp::open(&self.control)?;
        let id = format!("slipstream-usb{n}");
        // One that was left behind.
        let _ = qmp.command(&json!({"execute": "device_del", "arguments": {"id": id}}).to_string(), None);
        let _ = qmp.command(&json!({"execute": "chardev-remove", "arguments": {"id": id}}).to_string(), None);
        let (ours, qemus) = UnixStream::pair()?;
        qmp.command(r#"{"execute":"getfd","arguments":{"fdname":"slipusb"}}"#, Some(&qemus))?;
        let backend = json!({"type": "socket", "data": {"addr": {"type": "fd", "data": {"str": "slipusb"}}, "server": false}});
        qmp.command(&json!({"execute": "chardev-add", "arguments": {"id": id, "backend": backend}}).to_string(), None)?;
        // Fast devices need a fast controller. Proxmox calls its own "xhci", which only some machines have.
        let add = |qmp: &mut Qmp, bus: Option<&str>| {
            let mut a = json!({"driver": "usb-redir", "id": id, "chardev": id});
            if let Some(b) = bus {
                a["bus"] = b.into();
            }
            qmp.command(&json!({"execute": "device_add", "arguments": a}).to_string(), None).map(drop)
        };
        let mut done = add(&mut qmp, Some("xhci.0")).or_else(|_| add(&mut qmp, Some("slipstream-xhci.0")));
        if done.is_err() {
            // Left to itself, QEMU takes a place that the machine cannot see. Machines of the kind q35 have ports made for
            // this, of which Proxmox uses the first ones for passed-through devices. For the others, it is where Proxmox
            // would put its own controller: older q35 machines are not told about what appears there.
            let ports = (1..=4).rev().map(|n| json!({"bus": format!("ich9-pcie-port-{n}")}));
            let places = ports.chain([json!({"bus": "pci.1", "addr": "0x1b"}), json!({"bus": "pci.1"}), json!({})]);
            self.controller |= { places }.any(|mut a| {
                (a["driver"], a["id"]) = ("qemu-xhci".into(), "slipstream-xhci".into());
                qmp.command(&json!({"execute": "device_add", "arguments": a}).to_string(), None).is_ok()
            });
            done = add(&mut qmp, Some("slipstream-xhci.0"));
            // Others work at any controller, though more slowly.
            if done.is_err() && speed < 5 {
                done = add(&mut qmp, None);
            }
        }
        if let Err(e) = done {
            let _ = qmp.command(&json!({"execute": "chardev-remove", "arguments": {"id": id}}).to_string(), None);
            return Err(e.context("the virtual machine has no place for USB devices"));
        }
        self.used.insert(n);
        send_with(hand, b"+", ours.as_raw_fd())
    }

    fn unplug(&mut self, n: u32) -> Result<()> {
        if self.used.remove(&n) {
            // This takes its connection along.
            let take = json!({"execute": "device_del", "arguments": {"id": format!("slipstream-usb{n}")}});
            Qmp::open(&self.control)?.command(&take.to_string(), None)?;
            if self.used.is_empty() && self.controller {
                self.take_out()?;
                self.controller = false;
            }
        }
        Ok(())
    }

    /// Without this, the machine could not move to another computer. The system in it has to agree, which takes a moment.
    /// It takes longer if a driver is still waiting for the device, usually up to 5 seconds.
    fn take_out(&self) -> Result<()> {
        Qmp::open(&self.control)?.command(r#"{"execute":"device_del","arguments":{"id":"slipstream-xhci"}}"#, None)?;
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(10) {
            // QEMU listens to one at a time, and Proxmox may want to say something.
            std::thread::sleep(Duration::from_millis(150));
            if !Qmp::open(&self.control)?.command(r#"{"execute":"qom-list","arguments":{"path":"/machine/peripheral"}}"#, None)?.contains("slipstream-xhci") {
                return Ok(());
            }
        }
        anyhow::bail!("the machine did not let go of the USB controller")
    }
}

impl Drop for Plugs {
    fn drop(&mut self) {
        for n in self.used.clone() {
            let _ = self.unplug(n);
        }
    }
}

/// Plugs USB devices into the machine, through a helper of its own.
pub struct Usb {
    helper: Mutex<Helper>,
    used: Mutex<BTreeSet<u32>>,
}
/// There if the machine takes USB devices.
pub static USB: OnceLock<Usb> = OnceLock::new();

/// Takes the device out again when this is dropped.
struct Plugged(u32);
impl Drop for Plugged {
    fn drop(&mut self) {
        let n = self.0;
        std::thread::spawn(move || {
            let Some(u) = USB.get() else { return };
            let _ = lock(&u.helper).ask(&format!("unplug {n}"));
            lock(&u.used).remove(&n);
        });
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Usb {
    fn start(control: &Path) -> Result<Self> {
        let mut helper = Helper::start(control)?;
        ensure!(helper.ask("usb?")?, "this QEMU cannot do that");
        Ok(Self { helper: Mutex::new(helper), used: Mutex::default() })
    }

    /// Returns a connection to QEMU's side of a new device.
    fn plug(&self, speed: u32) -> Result<(Plugged, UnixStream)> {
        let n = {
            let mut used = lock(&self.used);
            let n = (0..PLUGS).find(|n| !used.contains(n)).context("there are too many USB devices")?;
            used.insert(n);
            n
        };
        let plugged = Plugged(n);
        let mut helper = lock(&self.helper);
        ensure!(helper.ask(&format!("plug {n} {speed}"))?, "the virtual machine has no place for it");
        let from = helper.hand.as_ref().context("no connection for it")?;
        let s = crate::service::receive_with_fd(from, &mut [0])?;
        Ok((plugged, s.into()))
    }
}

/// Attaches a device of the viewer to the machine, and carries its traffic until one side ends it.
pub async fn usb(d: slip_proto::UsbDevice, mut tx: SendStream, rx: RecvStream) -> Result<()> {
    let plugged = tokio::task::spawn_blocking(move || USB.get().context("this virtual machine takes no USB devices")?.plug(d.speed)).await?;
    slip_net::write_msg(&mut tx, &plugged.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))).await?;
    let (_plugged, machine) = plugged?;
    machine.set_nonblocking(true)?;
    crate::usbredir::serve(d.speed, d.id, tokio::net::UnixStream::from_std(machine)?, rx, tx).await
}

/// Plugs the viewer's camera into the machine until it is no longer shared.
pub async fn camera(c: &crate::usb_camera::Camera, modes: &[slip_proto::CameraMode]) -> Result<()> {
    let d = crate::usb_camera::DEVICE;
    let (_plugged, machine) = USB.get().context("this virtual machine takes no USB devices")?.plug(d.speed)?;
    machine.set_nonblocking(true)?;
    let (ours, wire) = UnixStream::pair()?;
    wire.set_nonblocking(true)?;
    let (from, to) = tokio::net::UnixStream::from_std(wire)?.into_split();
    let traffic = tokio::spawn(crate::usbredir::serve(d.speed, d.id, tokio::net::UnixStream::from_std(machine)?, from, to));
    let done = tokio::task::block_in_place(|| crate::usb_camera::run(ours.try_clone()?, &ours, c, modes));
    let _ = ours.shutdown(std::net::Shutdown::Both);
    // Its own reason is the better one.
    match (done, traffic.await) {
        (Err(_), Ok(Err(e))) => Err(e),
        (done, _) => done,
    }
}

/// The process above, seen from the other side.
struct Helper {
    process: Child,
    answers: BufReader<ChildStdout>,
    /// Leads to the machine's agent once the helper has connected it.
    port: Option<UnixStream>,
    /// Gives us connections to USB devices.
    hand: Option<UnixStream>,
}

impl Helper {
    fn start(control: &Path) -> Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        let (hand, giver) = UnixStream::pair()?;
        let ends = [ours.as_raw_fd(), theirs.as_raw_fd(), giver.as_raw_fd()];
        let mut c = Command::new(std::env::current_exe()?);
        c.arg("--helper").arg(control).arg("--port-ends").arg(format!("{},{}", ends[0], ends[1])).arg(format!("--usb-end={}", ends[2])).stdin(Stdio::piped()).stdout(Stdio::piped());
        // SAFETY: only system calls, on files that stay open until the process runs.
        unsafe {
            c.pre_exec(move || match ends.iter().all(|fd| libc::fcntl(*fd, libc::F_SETFD, 0) == 0) {
                true => Ok(()),
                false => Err(std::io::Error::last_os_error()),
            });
        }
        let mut process = c.spawn()?;
        let answers = BufReader::new(process.stdout.take().context("no way to hear it")?);
        Ok(Self { process, answers, port: Some(ours), hand: Some(hand) })
    }

    fn ask(&mut self, word: &str) -> Result<bool> {
        writeln!(self.process.stdin.as_mut().context("no way to tell it")?, "{word}")?;
        let mut answer = String::new();
        self.answers.read_line(&mut answer)?;
        Ok(answer == "yes\n")
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // This closes its input as well.
        let _ = self.process.wait();
    }
}

/// Changes the mouse, on a thread that may wait. True if that worked.
async fn change(helper: &Arc<Mutex<Option<Helper>>>, word: &'static str) -> bool {
    let helper = helper.clone();
    let ask = move || helper.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_some_and(|h| h.ask(word).unwrap_or(false));
    tokio::task::spawn_blocking(ask).await.unwrap_or(false)
}

/// Sends data together with an open file.
fn send_with(to: &UnixStream, data: &[u8], fd: i32) -> Result<()> {
    let mut iov = libc::iovec { iov_base: data.as_ptr() as *mut _, iov_len: data.len() };
    // Room for one file, aligned as the kernel wants it.
    let mut room = [0u64; 4];
    // SAFETY: the message points to the buffers above, which are as long as stated and outlive the call.
    let sent = unsafe {
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen) = (&mut iov, 1);
        (m.msg_control, m.msg_controllen) = (room.as_mut_ptr().cast(), libc::CMSG_SPACE(4) as _);
        let c = libc::CMSG_FIRSTHDR(&m);
        ((*c).cmsg_level, (*c).cmsg_type, (*c).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(4) as _);
        libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        libc::sendmsg(to.as_raw_fd(), &m, libc::MSG_NOSIGNAL)
    };
    ensure!(sent == data.len() as isize, "cannot talk to QEMU: {}", std::io::Error::last_os_error());
    Ok(())
}

/// Gives QEMU a connection of its own and handles what it sends there. The whole machine stands still until QEMU has got
/// the greeting and its first answers on it, so that starts before the call. `ended` learns why nothing more comes.
async fn listen(
    object: &Proxy<'static>, method: &'static str, mut on: impl FnMut(&Message) -> Result<Option<Vec<u8>>> + Send + 'static,
    ended: impl FnOnce(anyhow::Error) + Send + 'static,
) -> Result<()> {
    let (ours, theirs) = UnixStream::pair()?;
    let greeting = Builder::unix_stream(ours).p2p();
    let listening = tokio::spawn(async move {
        let serve = async {
            let mut messages = greeting.build_message_stream().await?;
            let bus = Connection::from(&messages);
            while let Some(m) = messages.next().await {
                let m = m?;
                if m.message_type() != Type::MethodCall {
                    continue;
                }
                let h = m.header();
                let (interface, member) = (h.interface().map(|i| i.as_str()), h.member().map(|m| m.as_str()));
                if interface == Some(PROPERTIES) {
                    // The only question there is: what else this side understands.
                    let more = vec!["org.qemu.Display1.Listener.Unix.Map", "org.qemu.Display1.Listener.Unix.ScanoutDMABUF2"];
                    match member {
                        Some("GetAll") => bus.reply(&h, &(HashMap::from([("Interfaces", Variant::from(more))]),)).await?,
                        _ => bus.reply(&h, &(Variant::from(more),)).await?,
                    };
                } else {
                    match on(&m) {
                        Err(e) => bus.reply_error(&h, "org.freedesktop.DBus.Error.Failed", &(format!("{e:#}"),)).await?,
                        Ok(None) => bus.reply(&h, &()).await?,
                        Ok(Some(data)) => bus.reply(&h, &(data,)).await?,
                    }
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        // QEMU hangs up without a word when it ends.
        match serve.await.map_err(|e| (e.downcast_ref::<zbus::Error>().is_some(), e)) {
            Err((false, e)) => ended(e),
            _ => ended(anyhow::anyhow!("the virtual machine was switched off")),
        }
    });
    let theirs = (wire::OwnedFd::from(OwnedFd::from(theirs)),);
    let called = tokio::time::timeout(Duration::from_secs(10), object.call::<_, _, ()>(method, &theirs)).await;
    if let Err(e) = called.context("QEMU does not answer").and_then(|r| r.with_context(|| format!("QEMU refused {method}"))) {
        listening.abort();
        return Err(e);
    }
    Ok(())
}

/// What a message says about pictures on the graphics card. QEMU sends either only those or none.
fn drawn(m: &Message) -> Result<Option<Job>> {
    let (h, body) = (m.header(), m.body());
    Ok(Some(match h.member().map_or("", |m| m.as_str()) {
        "ScanoutDMABUF" => {
            let (fd, w, h, stride, fourcc, modifier, y0_top): (wire::OwnedFd, u32, u32, u32, u32, u64, bool) = body.deserialize()?;
            Job::Show(Scanout { planes: vec![(fd.into(), 0, stride)], fourcc, modifier, backing: (w, h), at: (0, 0), size: (w, h), y0_top })
        }
        "ScanoutDMABUF2" => {
            type Parts = (Vec<wire::OwnedFd>, u32, u32, u32, u32, Vec<u32>, Vec<u32>, u32, u32, u32, u32, u64, bool);
            let (fds, x, y, w, h, offsets, strides, planes, fourcc, bw, bh, modifier, y0_top): Parts = body.deserialize()?;
            ensure!([fds.len(), offsets.len(), strides.len()].iter().all(|n| *n == planes as usize), "bad number of planes");
            let planes = fds.into_iter().zip(offsets).zip(strides).map(|((fd, offset), stride)| (fd.into(), offset, stride)).collect();
            Job::Show(Scanout { planes, fourcc, modifier, backing: (bw, bh), at: (x, y), size: (w, h), y0_top })
        }
        "UpdateDMABUF" => {
            let (x, y, w, h) = body.deserialize()?;
            Job::Update(x, y, w, h)
        }
        "Disable" => Job::Forget,
        _ => return Ok(None),
    }))
}

/// The picture as far as it is known, and what changed since it was last passed on.
#[derive(Default)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub bgra: Vec<u8>,
    /// Pictures QEMU shares instead of sending them.
    shared: Option<Shared>,
    changed: Vec<Rect>,
    /// When the first of the changes arrived.
    since_us: u64,
    cursor: Option<CursorImage>,
    hidden: bool,
    cursor_changed: bool,
    ended: Option<anyhow::Error>,
}

#[derive(Default)]
pub struct Canvas {
    picture: Mutex<Picture>,
    pub wake: Condvar,
}

/// Memory of QEMU's that holds a whole picture.
struct Shared {
    at: *mut libc::c_void,
    len: usize,
    offset: usize,
    stride: usize,
    format: u32,
}
// SAFETY: the memory belongs to the process, not to a thread.
unsafe impl Send for Shared {}

impl Shared {
    fn new(fd: OwnedFd, offset: u32, stride: u32, height: u32, format: u32) -> Result<Self> {
        let (offset, stride) = (offset as usize, stride as usize);
        let len = stride.checked_mul(height as usize).and_then(|n| n.checked_add(offset)).context("bad size")?;
        ensure!(len > 0 && std::fs::File::from(fd.try_clone()?).metadata()?.len() >= len as u64, "QEMU shared too little memory");
        // SAFETY: a new mapping of a file that is long enough.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        ensure!(at != libc::MAP_FAILED, "cannot map QEMU's picture: {}", std::io::Error::last_os_error());
        Ok(Self { at, len, offset, stride, format })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: mapped for as long as this exists. QEMU may write meanwhile, which at worst mixes two pictures.
        unsafe { std::slice::from_raw_parts(self.at.cast::<u8>().add(self.offset), self.len - self.offset) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `new`.
        unsafe { libc::munmap(self.at, self.len) };
    }
}

/// Copies `rows` rows of `width` pixels, turning them into 32-bit ones.
fn copy(from: &[u8], from_stride: usize, format: u32, to: &mut [u8], to_stride: usize, width: usize, rows: usize) -> Result<()> {
    if width == 0 || rows == 0 {
        return Ok(());
    }
    let bytes = if format == RGB565 { 2 } else { 4 };
    ensure!(matches!(format, XRGB | ARGB | RGB565), "pixels of kind {format:#x} are not supported");
    ensure!(from_stride >= width * bytes && from.len() >= from_stride * (rows - 1) + width * bytes, "QEMU sent too few pixels");
    for (f, t) in from.chunks(from_stride).zip(to.chunks_mut(to_stride)).take(rows) {
        if format == RGB565 {
            for (f, t) in f[..width * 2].chunks_exact(2).zip(t.chunks_exact_mut(4)) {
                let v = u32::from(u16::from_le_bytes([f[0], f[1]]));
                let (r, g, b) = (v >> 11, v >> 5 & 63, v & 31);
                t.copy_from_slice(&[(b << 3 | b >> 2) as u8, (g << 2 | g >> 4) as u8, (r << 3 | r >> 2) as u8, 255]);
            }
        } else {
            t[..width * 4].copy_from_slice(&f[..width * 4]);
        }
    }
    Ok(())
}

impl Picture {
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        ensure!((1..=16384).contains(&width) && (1..=16384).contains(&height), "bad size");
        let (w, h) = (width as usize, height as usize);
        if (self.width, self.height) != (w, h) {
            (self.width, self.height, self.bgra) = (w, h, vec![0; w * h * 4]);
        }
        self.changed.clear();
        Ok(())
    }

    pub fn changed(&mut self, r: Rect) {
        if self.changed.is_empty() {
            self.since_us = monotonic_us();
        }
        // So many small ones are handled faster as one.
        if self.changed.len() >= 64 {
            let (x0, y0) = (self.changed.iter().map(|c| c.x).min().unwrap_or(0), self.changed.iter().map(|c| c.y).min().unwrap_or(0));
            let x1 = self.changed.iter().map(|c| c.x + c.w).max().unwrap_or(0);
            let y1 = self.changed.iter().map(|c| c.y + c.h).max().unwrap_or(0);
            self.changed = vec![Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }];
        }
        self.changed.push(r);
    }

    /// The part of an area that is on the screen.
    pub fn clip(&self, x: i32, y: i32, w: i32, h: i32) -> Option<Rect> {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = (x.saturating_add(w).min(self.width as i32), y.saturating_add(h).min(self.height as i32));
        (x0 < x1 && y0 < y1).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }

    /// Copies an area from the shared picture.
    fn fetch(&mut self, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        let Some(r) = self.clip(x, y, w, h) else { return Ok(()) };
        let s = self.shared.as_ref().context("there is no shared picture")?;
        let bytes = if s.format == RGB565 { 2 } else { 4 };
        let from = s.bytes().get(r.y as usize * s.stride + r.x as usize * bytes..).context("outside the picture")?;
        let stride = self.width * 4;
        let to = &mut self.bgra[r.y as usize * stride + r.x as usize * 4..];
        copy(from, s.stride, s.format, to, stride, r.w as usize, r.h as usize)?;
        self.changed(r);
        Ok(())
    }

    fn message(&mut self, m: &Message) -> Result<()> {
        let (h, body) = (m.header(), m.body());
        match h.member().map_or("", |m| m.as_str()) {
            "Scanout" => {
                let (w, h, stride, format, data): (u32, u32, u32, u32, &[u8]) = body.deserialize()?;
                self.shared = None;
                self.resize(w, h)?;
                let to = self.width * 4;
                copy(data, stride as usize, format, &mut self.bgra, to, self.width, self.height)?;
                self.changed(Rect { x: 0, y: 0, w: w as i32, h: h as i32 });
            }
            "Update" => {
                let (x, y, w, h, stride, format, data): (i32, i32, i32, i32, u32, u32, &[u8]) = body.deserialize()?;
                let Some(r) = self.clip(x, y, w, h) else { return Ok(()) };
                ensure!((r.x, r.y) == (x, y), "bad place");
                let to = self.width * 4;
                let at = r.y as usize * to + r.x as usize * 4;
                copy(data, stride as usize, format, &mut self.bgra[at..], to, r.w as usize, r.h as usize)?;
                self.changed(r);
            }
            "ScanoutMap" => {
                let (fd, offset, w, h, stride, format): (wire::OwnedFd, u32, u32, u32, u32, u32) = body.deserialize()?;
                self.shared = Some(Shared::new(fd.into(), offset, stride, h, format)?);
                self.resize(w, h)?;
                self.fetch(0, 0, w as i32, h as i32)?;
            }
            "UpdateMap" => {
                let (x, y, w, h): (i32, i32, i32, i32) = body.deserialize()?;
                self.fetch(x, y, w, h)?;
            }
            "MouseSet" => {
                let (_, _, on): (i32, i32, i32) = body.deserialize()?;
                // Without a pointer of its own the machine paints it into the picture, as VirtIO's Windows driver does. That
                // it is hidden then says nothing, and least of all that a game wants the mouse for itself.
                self.cursor_changed |= self.hidden != (on == 0) && self.cursor.is_some();
                self.hidden = on == 0;
            }
            "CursorDefine" => {
                let (w, h, hot_x, hot_y, data): (i32, i32, i32, i32, &[u8]) = body.deserialize()?;
                ensure!((1..=512).contains(&w) && (1..=512).contains(&h) && data.len() == (w * h * 4) as usize, "bad pointer");
                let hot = |v: i32, len: i32| v.clamp(0, len - 1) as u32;
                let bgra = data.to_vec();
                self.cursor = Some(CursorImage { width: w as u32, height: h as u32, hot_x: hot(hot_x, w), hot_y: hot(hot_y, h), bgra });
                self.cursor_changed = true;
            }
            _ => {}
        }
        Ok(())
    }
}

impl Canvas {
    pub fn lock(&self) -> MutexGuard<'_, Picture> {
        self.picture.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Passes changes on, at most as often as the viewer wants. Changes that arrive meanwhile go together.
fn capture(sinks: &Sinks, canvas: &Canvas, fps: &AtomicU32) -> Result<()> {
    let mut sink = sinks.on(0);
    let mut next = Instant::now();
    let mut p = canvas.lock();
    loop {
        if let Some(e) = p.ended.take() {
            return Err(e);
        }
        if std::mem::take(&mut p.cursor_changed) {
            sink.cursor(p.cursor.clone().filter(|c| !p.hidden && c.bgra.chunks_exact(4).any(|c| c[3] != 0)));
        }
        if p.changed.is_empty() {
            p = canvas.wake.wait(p).unwrap_or_else(|e| e.into_inner());
            continue;
        }
        let now = Instant::now();
        if now < next {
            p = canvas.wake.wait_timeout(p, next - now).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        let interval = Duration::from_secs(1) / fps.load(Relaxed).max(1);
        next = if next + interval < now { now } else { next } + interval;
        let rects = std::mem::take(&mut p.changed);
        sink.frame(Captured {
            bgra: &p.bgra,
            stride: p.width * 4,
            width: p.width,
            height: p.height,
            first_row: 0,
            rects: &rects,
            pts_us: p.since_us,
        });
    }
}

/// QEMU numbers keys as the first PCs did, with 128 added to those that came later. Linux numbers the old ones alike.
fn key_number(code: u16) -> Option<u32> {
    Some(match code {
        1..=83 | 86..=88 => code.into(),
        85 => 0x76,
        89 => 0x73,
        90 => 0x78,
        91 => 0x77,
        92 => 0x79,
        93 => 0x70,
        94 => 0x7b,
        95 => 0x5c,
        96 => 0x9c,
        97 => 0x9d,
        98 => 0xb5,
        99 => 0x54,
        100 => 0xb8,
        102 => 0xc7,
        103 => 0xc8,
        104 => 0xc9,
        105 => 0xcb,
        106 => 0xcd,
        107 => 0xcf,
        108 => 0xd0,
        109 => 0xd1,
        110 => 0xd2,
        111 => 0xd3,
        113 => 0xa0,
        114 => 0xae,
        115 => 0xb0,
        117 => 0x59,
        119 => 0xc6,
        121 => 0x7e,
        122 => 0xf2,
        123 => 0xf1,
        124 => 0x7d,
        125 => 0xdb,
        126 => 0xdc,
        127 => 0xdd,
        163 => 0x99,
        164 => 0xa2,
        165 => 0x90,
        166 => 0xa4,
        _ => return None,
    })
}

async fn input(
    rx: UnboundedReceiver<ClientMsg>, keyboard: &Proxy<'static>, mouse: &Proxy<'static>, canvas: &Canvas, helper: Option<Helper>,
) -> Result<()> {
    // Few machines have a touchscreen.
    let mut rx = super::touch::AsMouse::new(rx);
    let (mut keys, mut buttons) = (BTreeSet::new(), BTreeSet::new());
    let mut wheel = (0, 0);
    let mut last: Option<(i32, i32)> = None;
    let (mut absolute, mut asked) = (true, None::<Instant>);
    let helper = Arc::new(Mutex::new(helper));
    let (mut game, mut tried) = (false, None::<Instant>);
    change(&helper, "tablet").await;
    while let Some(msg) = rx.recv().await {
        match msg {
            ClientMsg::MouseMotion { dx, dy } => {
                if !game && tried.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                    (absolute, tried) = (mouse.get_property("IsAbsolute").await.unwrap_or(absolute), Some(Instant::now()));
                    if absolute && change(&helper, "start").await {
                        (absolute, game) = (false, true);
                    }
                }
                if !absolute {
                    mouse.call_noreply("RelMotion", &(dx, dy)).await?;
                }
                last = None;
            }
            ClientMsg::MouseMove { x, y, .. } => {
                if std::mem::take(&mut game) {
                    change(&helper, "pause").await;
                    (asked, tried) = (None, None);
                }
                // The machine's system decides which kind of mouse it listens to, and may change its mind.
                if asked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                    (absolute, asked) = (mouse.get_property("IsAbsolute").await.unwrap_or(absolute), Some(Instant::now()));
                }
                let (w, h) = { let p = canvas.lock(); (p.width, p.height) };
                let at = |v: u16, len: usize| (u64::from(v) * len.saturating_sub(1) as u64 / 65535) as i32;
                let (x, y) = (at(x, w), at(y, h));
                if absolute {
                    mouse.call_noreply("SetAbsPosition", &(x as u32, y as u32)).await?;
                } else if let Some((lx, ly)) = last.filter(|l| *l != (x, y)) {
                    mouse.call_noreply("RelMotion", &(x - lx, y - ly)).await?;
                }
                last = Some((x, y));
            }
            ClientMsg::MouseButton { button, pressed } => {
                let n: u32 = match button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    MouseButton::Back => 5,
                    MouseButton::Forward => 6,
                };
                if if pressed { buttons.insert(n) } else { buttons.remove(&n) } {
                    mouse.call_noreply(if pressed { "Press" } else { "Release" }, &(n,)).await?;
                }
            }
            ClientMsg::Wheel { dy, .. } => {
                // QEMU knows no sideways wheel here.
                wheel.1 += dy;
                while i32::abs(wheel.1) >= 120 {
                    let n: u32 = if wheel.1 < 0 { 3 } else { 4 };
                    wheel.1 -= wheel.1.signum() * 120;
                    mouse.call_noreply("Press", &(n,)).await?;
                    mouse.call_noreply("Release", &(n,)).await?;
                }
            }
            ClientMsg::Key { code, pressed } => {
                if let Some(n) = key_number(code) {
                    if if pressed { keys.insert(n) } else { keys.remove(&n) } {
                        keyboard.call_noreply(if pressed { "Press" } else { "Release" }, &(n,)).await?;
                    }
                }
            }
            ClientMsg::ReleaseAll => {
                for n in std::mem::take(&mut keys) {
                    keyboard.call_noreply("Release", &(n,)).await?;
                }
                for n in std::mem::take(&mut buttons) {
                    mouse.call_noreply("Release", &(n,)).await?;
                }
                // The viewer left, or went to another window.
                if std::mem::take(&mut game) {
                    (asked, tried) = (None, None);
                    change(&helper, "end").await;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

const TEXT: &str = "text/plain;charset=utf-8";
/// QEMU's number for what Ctrl+C fills, rather than what is merely selected.
const COPIED: u32 = 0;

/// Text the machine may ask for.
#[derive(Default)]
struct Offer {
    text: Option<String>,
    /// Both sides count what is copied. The agent ignores whoever is behind, so this is the number of the next one.
    next: u32,
}

enum News {
    /// Something was copied in the machine.
    Copied,
    /// Its agent has just started, for example at a login, and knows nothing.
    Agent,
}

/// Shares text through QEMU, for machines whose agent it keeps to itself.
async fn text_only(bus: &Connection, mut incoming: slip_clipboard::Incoming, changed: slip_clipboard::Changed) -> Result<()> {
    let qemu = proxy(bus, "Clipboard", "Clipboard").await?;
    let offer = Arc::new(Mutex::new(Offer::default()));
    let (news_tx, mut news) = tokio::sync::mpsc::unbounded_channel();
    let (mut calls, answers, state) = (MessageStream::from(bus), bus.clone(), offer.clone());
    // The machine stands still until QEMU has its answers, so they never wait for anything.
    let answering = tokio::spawn(async move {
        while let Some(Ok(m)) = calls.next().await {
            if m.message_type() == Type::MethodCall {
                answer(&answers, &m, &state, &news_tx).await?;
            }
        }
        Ok::<_, anyhow::Error>(())
    });
    let grab = || async {
        let serial = {
            let mut o = offer.lock().unwrap_or_else(|e| e.into_inner());
            o.next = o.next.wrapping_add(1);
            o.next.wrapping_sub(1)
        };
        qemu.call::<_, _, ()>("Grab", &(COPIED, serial, vec![TEXT])).await
    };
    qemu.call::<_, _, ()>("Register", &()).await?;
    let mut again = None;
    loop {
        let wait = async {
            match again {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            text = incoming.recv() => {
                // QEMU passes on nothing but text.
                let Some(text) = text else { break };
                let Copied::Text(text) = text else { continue };
                offer.lock().unwrap_or_else(|e| e.into_inner()).text = Some(text);
                grab().await?;
            }
            _ = wait => {
                again = None;
                if offer.lock().unwrap_or_else(|e| e.into_inner()).text.is_some() {
                    grab().await?;
                }
            }
            some = news.recv() => match some {
                // It connects a few times in a row.
                Some(News::Agent) => again = Some(tokio::time::Instant::now() + Duration::from_millis(500)),
                Some(News::Copied) => {
                    // Fails if it was replaced in the meantime, which is announced as well.
                    if let Ok((_, data)) = qemu.call::<_, _, (String, Vec<u8>)>("Request", &(COPIED, vec![TEXT])).await {
                        if let Some(c) = slip_clipboard::understand(TEXT, &data[..]) {
                            changed(c);
                        }
                    }
                }
                None => break,
            }
        }
    }
    let _ = qemu.call::<_, _, ()>("Unregister", &()).await;
    answering.abort();
    Ok(())
}

/// Answers QEMU's questions about the viewer's clipboard.
async fn answer(bus: &Connection, m: &Message, offer: &Mutex<Offer>, news: &tokio::sync::mpsc::UnboundedSender<News>) -> Result<()> {
    let (h, body) = (m.header(), m.body());
    let state = || offer.lock().unwrap_or_else(|e| e.into_inner());
    match (h.interface().map_or("", |i| i.as_str()), h.member().map_or("", |m| m.as_str())) {
        (PROPERTIES, "GetAll") => bus.reply(&h, &(HashMap::<&str, Variant>::new(),)).await?,
        (_, "Request") => {
            let text = state().text.clone().unwrap_or_default();
            bus.reply(&h, &(TEXT, text.as_bytes())).await?;
        }
        (_, "Register") => {
            state().next = 0;
            let _ = news.send(News::Agent);
            bus.reply(&h, &()).await?;
        }
        (_, "Grab") => {
            bus.reply(&h, &()).await?;
            let (which, serial, kinds): (u32, u32, Vec<String>) = body.deserialize()?;
            if which == COPIED {
                let mut o = state();
                (o.next, o.text) = (serial.wrapping_add(1), None);
                if kinds.iter().any(|k| k == TEXT) {
                    let _ = news.send(News::Copied);
                }
            }
        }
        _ => bus.reply(&h, &()).await?,
    };
    Ok(())
}

/// Sound on its way from the machine, in the form the viewer gets it.
static SOUND: Mutex<Option<mpsc::Sender<Vec<i16>>>> = Mutex::new(None);

/// Passes on the sound of whichever machine is connected. Does not return.
pub fn audio(mut on_samples: impl FnMut(&[i16])) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    *SOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    while let Ok(samples) = rx.recv() {
        on_samples(&samples);
    }
    Ok(())
}

/// One sound the machine plays. It may play several at once, but its card mixes them, so there is just one.
#[derive(Clone, Copy)]
struct Track {
    rate: u32,
    channels: usize,
    /// Where the next sample is taken, in input frames.
    at: f64,
    last: [f32; 2],
}

impl Track {
    /// Turns 16-bit samples of any rate into stereo at the viewer's rate.
    fn convert(&mut self, data: &[u8]) -> Vec<i16> {
        let step = f64::from(self.rate) / f64::from(slip_proto::audio::RATE);
        let mut out = Vec::with_capacity(data.len());
        for f in data.chunks_exact(2 * self.channels) {
            let s = |c: usize| f32::from(i16::from_le_bytes([f[c * 2], f[c * 2 + 1]]));
            let now = [s(0), s(1.min(self.channels - 1))];
            while self.at < 1.0 {
                let mix = |c: usize| self.last[c] + (now[c] - self.last[c]) * self.at as f32;
                out.extend([mix(0) as i16, mix(1) as i16]);
                self.at += step;
            }
            (self.at, self.last) = (self.at - 1.0, now);
        }
        out
    }
}

async fn sound(bus: &Connection) -> Result<()> {
    let audio = proxy(bus, "Audio", "Audio").await?;
    let mut tracks = HashMap::<u64, Track>::new();
    let on = move |m: &Message| -> Result<Option<Vec<u8>>> {
        let (h, body) = (m.header(), m.body());
        match h.member().map_or("", |m| m.as_str()) {
            "Init" => {
                type Format = (u64, u8, bool, bool, u32, u8, u32, u32, bool);
                let (id, bits, signed, float, rate, channels, _, _, big): Format = body.deserialize()?;
                ensure!((bits, signed, float, big) == (16, true, false, false) && channels > 0 && rate > 0, "only 16-bit sound is supported");
                tracks.insert(id, Track { rate, channels: channels.into(), at: 0.0, last: [0.0; 2] });
            }
            "Fini" => drop(tracks.remove(&body.deserialize::<(u64,)>()?.0)),
            "Write" => {
                let (id, data): (u64, &[u8]) = body.deserialize()?;
                if let (Some(t), Some(to)) = (tracks.get_mut(&id), SOUND.lock().unwrap_or_else(|e| e.into_inner()).as_ref()) {
                    let _ = to.send(t.convert(data));
                }
            }
            _ => {}
        }
        Ok(None)
    };
    listen(&audio, "RegisterOutListener", on, |_| ()).await
}

/// The viewer's microphone, for whichever machine is connected.
pub static MICROPHONE: OnceLock<Arc<crate::devices::Microphone>> = OnceLock::new();
/// Whether the machine has a sound card that can record.
pub static RECORDS: AtomicBool = AtomicBool::new(false);

/// What the machine's sound card records, in the form it wants.
struct Recorder {
    rate: u32,
    channels: usize,
    /// Where the next sample is taken, in the viewer's frames.
    at: f64,
    last: [f32; 2],
    now: [f32; 2],
    /// Since when it records without a pause, and how many frames it got since then.
    since: Option<(Instant, u64)>,
}

/// No more than this at once, in bytes. QEMU asks about every 10 ms.
const MOST_RECORDED: u64 = 1 << 20;

impl Recorder {
    /// How many bytes of those asked for are due by now. QEMU asks for more than plays in the time, and leaves it to this
    /// side to keep the pace. With all it wants, the viewer's sound would run out about twice a second.
    fn due(&mut self, now: Instant, asked: usize) -> usize {
        let (since, given) = self.since.get_or_insert((now, 0));
        let played = (now.duration_since(*since).as_secs_f64() * f64::from(self.rate)) as u64;
        let due = played.saturating_sub(*given);
        // After a pause, it goes on from here.
        if due > u64::from(self.rate) / 10 {
            self.since = Some((now, 0));
            return 0;
        }
        let frames = due.min((asked / (2 * self.channels)) as u64);
        *given += frames;
        frames as usize * 2 * self.channels
    }

    /// Takes as much of the viewer's sound as it takes to fill so many bytes.
    fn fill(&mut self, bytes: usize, pull: impl FnOnce(&mut [i16])) -> Vec<u8> {
        let frames = bytes / (2 * self.channels);
        let step = f64::from(slip_proto::audio::RATE) / f64::from(self.rate);
        let mut input = vec![0i16; (self.at + step * frames as f64) as usize * 2];
        pull(&mut input);
        let mut input = input.as_chunks::<2>().0.iter();
        let mut out = Vec::with_capacity(bytes);
        for _ in 0..frames {
            self.at += step;
            while self.at >= 1.0 {
                let Some(f) = input.next() else { break };
                (self.last, self.now) = (self.now, f.map(f32::from));
                self.at -= 1.0;
            }
            let v: [f32; 2] = std::array::from_fn(|c| self.last[c] + (self.now[c] - self.last[c]) * self.at.min(1.0) as f32);
            match self.channels {
                1 => out.extend((((v[0] + v[1]) / 2.0) as i16).to_le_bytes()),
                n => (0..n).for_each(|c| out.extend((v.get(c).map_or(0, |v| *v as i16)).to_le_bytes())),
            }
        }
        out
    }
}

/// Offers the viewer's microphone to the machine's sound card, for as long as something in the machine records.
async fn microphone(bus: &Connection) -> Result<()> {
    let audio = proxy(bus, "Audio", "Audio").await?;
    let mut recorders = HashMap::<u64, Recorder>::new();
    let mut on_now = HashSet::new();
    let on = move |m: &Message| -> Result<Option<Vec<u8>>> {
        let (h, body) = (m.header(), m.body());
        let mut data = None;
        match h.member().map_or("", |m| m.as_str()) {
            "Init" => {
                type Format = (u64, u8, bool, bool, u32, u8, u32, u32, bool);
                let (id, bits, signed, float, rate, channels, _, _, big): Format = body.deserialize()?;
                ensure!((bits, signed, float, big) == (16, true, false, false) && channels > 0 && rate > 0, "only 16-bit sound is supported");
                recorders.insert(id, Recorder { rate, channels: channels.into(), at: 0.0, last: [0.0; 2], now: [0.0; 2], since: None });
            }
            "Fini" => {
                let (id,) = body.deserialize::<(u64,)>()?;
                recorders.remove(&id);
                on_now.remove(&id);
            }
            "SetEnabled" => match body.deserialize::<(u64, bool)>()? {
                (id, true) => drop(on_now.insert(id)),
                (id, false) => drop(on_now.remove(&id)),
            },
            // QEMU stands still until it has the answer.
            "Read" => {
                let (id, size): (u64, u64) = body.deserialize()?;
                let r = recorders.get_mut(&id).context("there is no such recording")?;
                // It may have begun before anybody listened.
                on_now.insert(id);
                let size = r.due(Instant::now(), size.min(MOST_RECORDED) as usize);
                data = Some(r.fill(size, |s| {
                    if let Some(m) = MICROPHONE.get() {
                        m.pull(s);
                    }
                }));
            }
            _ => {}
        }
        if let Some(m) = MICROPHONE.get() {
            m.set_recording(!on_now.is_empty());
        }
        Ok(data)
    };
    listen(&audio, "RegisterInListener", on, |_| ()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_fit_a_monitors_description() {
        let s = |width, height| ScreenMode { width, height, ..Default::default() };
        assert_eq!([60, 144, 240].map(|hz| rate_for(&s(1920, 1080), hz)), [60, 144, 226]);
        assert_eq!([30, 240].map(|hz| rate_for(&s(3840, 2160), hz)), [30, 240]);
    }

    #[test]
    fn keys_of_later_keyboards_are_marked() {
        // Escape, A, the right Ctrl, and Delete between the letters and the numbers.
        assert_eq!([1, 30, 97, 111].map(key_number), [Some(1), Some(30), Some(0x9d), Some(0xd3)]);
        assert_eq!(key_number(500), None);
    }

    #[test]
    fn finds_the_other_mouse() {
        let all = serde_json::json!([
            {"name": "QEMU HID Tablet", "index": 3, "current": true, "absolute": true},
            {"name": "QEMU PS/2 Mouse", "index": 2, "current": false, "absolute": false},
        ]);
        assert_eq!([mouse(&all, |m| m["absolute"] == false), mouse(&all, |m| m["current"] == true)], [Some(2), Some(3)]);
        assert_eq!(mouse(&serde_json::json!([]), |_| true), None);
    }

    #[test]
    fn sound_gets_the_right_length() {
        let mut t = Track { rate: 44_100, channels: 1, at: 0.0, last: [0.0; 2] };
        let second = [0x10u8, 0x20].repeat(44_100);
        let n: usize = second.chunks(882).map(|c| t.convert(c).len()).sum();
        assert!((95_990..=96_010).contains(&n), "{n}");
    }

    #[test]
    fn recordings_get_what_was_asked_for() {
        for (rate, channels) in [(44_100, 2), (48_000, 2), (16_000, 1), (96_000, 2)] {
            let mut r = Recorder { rate, channels, at: 0.0, last: [0.0; 2], now: [0.0; 2], since: None };
            let (mut taken, mut heard) = (0, vec![]);
            // A tone, in uneven parts of altogether one second.
            let frames = [441, 100, 1, 899].into_iter().cycle();
            let mut left = rate as usize;
            for n in frames {
                let n = n.min(left);
                let part = r.fill(n * 2 * channels, |s| {
                    for f in s.chunks_exact_mut(2) {
                        f.fill(((f64::from(taken) * 440.0 * std::f64::consts::TAU / 48_000.0).sin() * 10_000.0) as i16);
                        taken += 1;
                    }
                });
                assert_eq!(part.len(), n * 2 * channels);
                heard.extend(part.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).step_by(channels));
                left -= n;
                if left == 0 {
                    break;
                }
            }
            assert!((47_999..=48_001).contains(&taken), "{taken} at {rate}");
            // Still the same tone, without clicks between the parts.
            let crossed = heard.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
            assert!((438..=441).contains(&crossed), "{crossed} at {rate}");
            let most = 10_000.0 * std::f32::consts::TAU * 440.0 / rate as f32 + 3.0;
            assert!(heard.windows(2).all(|w| f32::from(w[1]) - f32::from(w[0]) <= most), "clicks at {rate}");
        }
    }

    #[test]
    fn recordings_keep_the_pace() {
        let mut r = Recorder { rate: 44_100, channels: 2, at: 0.0, last: [0.0; 2], now: [0.0; 2], since: None };
        let start = Instant::now();
        // 480 frames every 10.48 ms are 4% too many.
        let mut ask = |from: f64| (0..477).map(|i| r.due(start + Duration::from_secs_f64(from + f64::from(i) * 0.01048), 1920)).sum::<usize>() as f64 / 4.0;
        let second = 476.0 * 0.01048 * 44_100.0;
        assert!((ask(0.0) - second).abs() < 2.0);
        // What was missed during a pause is not made up for.
        assert!((ask(60.0) - second).abs() < 2.0);
    }

    #[test]
    fn sixteen_bit_colors_reach_the_ends() {
        let mut out = [0; 12];
        copy(&[0xff, 0xff, 0, 0, 0x1f, 0], 6, RGB565, &mut out, 12, 3, 1).unwrap();
        assert_eq!(out, [255, 255, 255, 255, 0, 0, 0, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn a_short_picture_is_refused() {
        assert!(copy(&[0; 10], 8, XRGB, &mut [0; 16], 8, 2, 2).is_err());
    }
}
