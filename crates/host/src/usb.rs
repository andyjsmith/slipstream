//! USB devices of the viewer's computer, by way of the Linux kernel's own USB/IP driver. The kernel talks to a socket
//! that it gets from the system service, as that takes root's rights. The user's host connects its other end to the viewer.

use crate::{service::{is_service, peer, receive_with_fd, send_with_fd}, usb_camera::{self, Camera, Event}};
use anyhow::{bail, ensure, Context, Result};
use slip_net::quinn::{RecvStream, SendStream};
use slip_proto::{CameraMode, UsbDevice, MAX_CAMERA_MODES, MAX_CAMERA_PICTURE};
use std::{
    fs,
    io::{Read, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::{fs::{MetadataExt, PermissionsExt}, net::{UnixListener, UnixStream}}},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Everyone may knock here. The service checks who it is.
const DOOR: &str = "/run/slipstream/usb";
const CAMERA_DOOR: &str = "/run/slipstream/camera";
const STRANGER: &str = "only a user with a Slipstream session may use this";
const DRIVER: &str = "/sys/devices/platform/vhci_hcd.0";

/// Whether the service takes devices.
pub fn possible() -> bool {
    Path::new(DOOR).exists()
}

/// The user's side: attaches a device and carries its traffic until one side ends it.
pub async fn serve(device: UsbDevice, mut tx: SendStream, mut rx: RecvStream) -> Result<()> {
    let attached = tokio::task::spawn_blocking(move || attach(&device)).await?;
    slip_net::write_msg(&mut tx, &attached.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))).await?;
    let ours = attached?;
    ours.set_nonblocking(true)?;
    let (mut from, mut to) = tokio::net::UnixStream::from_std(ours)?.into_split();
    // Whichever ends first takes the other along, and the kernel then removes the device.
    tokio::select! {
        r = tokio::io::copy(&mut from, &mut tx) => r?,
        r = tokio::io::copy(&mut rx, &mut to) => r?,
    };
    Ok(())
}

fn attach(d: &UsbDevice) -> Result<UnixStream> {
    let mut s = UnixStream::connect(DOOR).context("this host does not take USB devices; the option --usb of its service allows them")?;
    ensure!(is_service(&s), "the system service does not answer");
    let (ours, kernels) = UnixStream::pair()?;
    send_with_fd(&s, &[d.speed.to_le_bytes(), d.id.to_le_bytes()].concat(), kernels.as_raw_fd())?;
    drop(kernels);
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut answer = String::new();
    s.read_to_string(&mut answer)?;
    if answer != "+" {
        bail!("{}", if answer.is_empty() { "the system service gave up" } else { &answer });
    }
    Ok(ours)
}

/// The service's side. `may` tells whether a user has a session of ours.
pub fn listen(may: impl Fn(u32) -> bool + Send + 'static) -> Result<()> {
    // The driver comes with the kernel, on some systems in a package of its own.
    let _ = Command::new("modprobe").arg("vhci-hcd").status();
    ensure!(Path::new(DRIVER).exists(), "USB devices need the kernel module vhci-hcd, which is not there");
    let _ = fs::remove_file(DOOR);
    let listener = UnixListener::bind(DOOR)?;
    fs::set_permissions(DOOR, fs::Permissions::from_mode(0o666))?;
    std::thread::Builder::new().name("usb".into()).spawn(move || {
        for mut s in listener.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let done = (|| {
                let uid = peer(&s).filter(|u| may(*u)).context(STRANGER)?;
                let mut raw = [0u8; 8];
                let fd = receive_with_fd(&s, &mut raw)?;
                let word = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().expect("four bytes"));
                plug_in(&fd, &UsbDevice { speed: word(0), id: word(4) }, uid)
            })();
            let _ = s.write_all(done.map_or_else(|e| format!("{e:#}"), |()| "+".into()).as_bytes());
        }
    })?;
    Ok(())
}

/// Has the kernel attach the device at the other end of this socket, for this user.
fn plug_in(end: &impl AsRawFd, d: &UsbDevice, uid: u32) -> Result<()> {
    // One at a time, so nobody else takes the port meanwhile.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let port = free_port(&fs::read_to_string(format!("{DRIVER}/status"))?, d.speed >= 5).context("too many USB devices")?;
    fs::write(format!("{DRIVER}/attach"), format!("{port} {} {} {}", end.as_raw_fd(), d.id, d.speed)).context("the kernel refused the device")?;
    eprintln!("a USB device of the viewer is on port {port} for user {uid}");
    std::thread::spawn(move || hand_over(port, uid));
    Ok(())
}

/// Whether the service offers cameras.
pub fn camera_possible() -> bool {
    Path::new(CAMERA_DOOR).exists()
}

/// The user's side of a camera: passes on pictures, and learns when they are wanted. The service plays the device itself,
/// so that this way leads to a camera only, and not to any other kind of device.
pub fn camera(c: &Camera, modes: &[CameraMode]) -> Result<()> {
    let mut s = UnixStream::connect(CAMERA_DOOR).context("the system service offers no camera")?;
    ensure!(is_service(&s), "the system service does not answer");
    let (_, events) = c.listen();
    let words = modes.iter().flat_map(|m| [m.width, m.height, m.fps]).flat_map(u32::to_le_bytes);
    s.write_all(&[modes.len() as u8].into_iter().chain(words).collect::<Vec<_>>())?;
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut answer = [0u8; 2];
    s.read_exact(&mut answer).context("the system service gave up")?;
    if answer[0] != b'+' {
        let mut why = String::from_utf8_lossy(&answer).into_owned();
        let _ = s.read_to_string(&mut why);
        bail!("{why}");
    }
    s.set_read_timeout(None)?;
    let wishes = s.try_clone()?;
    std::thread::scope(|scope| {
        let listening = scope.spawn(move || {
            // The number of the size in which somebody films, or 0
            for which in wishes.bytes().map_while(Result::ok) {
                c.set_filming(usize::from(which).checked_sub(1).and_then(|i| modes.get(i)).copied());
            }
        });
        let done = loop {
            if c.offered() != modes {
                break Ok(());
            }
            if listening.is_finished() {
                break Err(anyhow::anyhow!("the system service let go of it"));
            }
            if let Ok(Event::Picture(m, p)) = events.recv_timeout(Duration::from_millis(250)) {
                let which = modes.iter().position(|x| *x == m).unwrap_or(0) as u8;
                if let Err(e) = s.write_all(&(p.len() as u32).to_le_bytes()).and_then(|()| s.write_all(&[which])).and_then(|()| s.write_all(&p)) {
                    break Err(e.into());
                }
            }
        };
        let _ = s.shutdown(Shutdown::Both);
        done
    })
}

/// The service's side of cameras.
pub fn listen_for_cameras(may: impl Fn(u32) -> bool + Send + Sync + 'static) -> Result<()> {
    // The driver is loaded only once somebody shares a camera.
    let there = || Command::new("modprobe").args(["--dry-run", "--quiet", "vhci-hcd"]).status().is_ok_and(|s| s.success());
    let _ = fs::remove_file(CAMERA_DOOR);
    ensure!(Path::new(DRIVER).exists() || there(), "they need the kernel module vhci-hcd, which is not there");
    let listener = UnixListener::bind(CAMERA_DOOR)?;
    fs::set_permissions(CAMERA_DOOR, fs::Permissions::from_mode(0o666))?;
    std::thread::Builder::new().name("cameras".into()).spawn(move || {
        let may = Arc::new(may);
        for s in listener.incoming().flatten() {
            let may = may.clone();
            let _ = std::thread::Builder::new().name("camera".into()).spawn(move || {
                if let Err(e) = play_camera(&s, &*may) {
                    // Nobody reads this once the camera is there.
                    let _ = (&s).write_all(format!("{e:#}").as_bytes());
                }
                let _ = s.shutdown(Shutdown::Both);
            });
        }
    })?;
    Ok(())
}

fn play_camera(mut s: &UnixStream, may: &dyn Fn(u32) -> bool) -> Result<()> {
    let uid = peer(s).filter(|u| may(*u)).context(STRANGER)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut count = [0u8; 1];
    s.read_exact(&mut count)?;
    ensure!((1..=MAX_CAMERA_MODES).contains(&count[0].into()), "a camera without sizes");
    let mut raw = vec![0; usize::from(count[0]) * 12];
    s.read_exact(&mut raw)?;
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("four bytes"));
    let modes: Vec<_> = raw.chunks(12).map(|m| CameraMode { width: word(&m[..4]), height: word(&m[4..8]), fps: word(&m[8..]) }).collect();
    let c = Camera::new();
    c.offer(modes.clone());
    ensure!(c.offered() == modes, "a camera with strange sizes");
    let _ = Command::new("modprobe").arg("vhci-hcd").status();
    let (ours, kernels) = UnixStream::pair()?;
    plug_in(&kernels, &usb_camera::DEVICE, uid)?;
    drop(kernels);
    s.write_all(b"++")?;
    s.set_read_timeout(None)?;
    let mut filming = c.filming.subscribe();
    std::thread::scope(|scope| {
        let pictures = scope.spawn(|| {
            let next = || -> Result<()> {
                let mut head = [0u8; 5];
                (&*s).read_exact(&mut head)?;
                let length = word(&head[..4]) as usize;
                ensure!(length <= MAX_CAMERA_PICTURE, "the picture is too large");
                let mut p = vec![0; length];
                (&*s).read_exact(&mut p)?;
                c.show(*modes.get(usize::from(head[4])).context("no such size")?, p);
                Ok(())
            };
            while next().is_ok() {}
            c.offer(vec![]);
        });
        let wishes = scope.spawn(|| loop {
            let mode = *filming.borrow_and_update();
            let which = mode.and_then(|m| modes.iter().position(|x| *x == m)).map_or(0, |i| i as u8 + 1);
            if (&*s).write_all(&[which]).is_err() {
                break;
            }
            // The runtime is not needed for this.
            while !filming.has_changed().unwrap_or(false) {
                if c.offered().is_empty() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let done = ours.try_clone().map_err(anyhow::Error::from).and_then(|from| usb_camera::run(from, &ours, &c, &modes));
        // The kernel then removes the device, and the threads above end.
        let _ = ours.shutdown(Shutdown::Both);
        let _ = s.shutdown(Shutdown::Both);
        c.offer(vec![]);
        let _ = (pictures.join(), wishes.join());
        done
    })
}

/// The first port without a device. The driver has separate ones for USB 3.
fn free_port(status: &str, fast: bool) -> Option<u32> {
    status.lines().find_map(|l| {
        let mut words = l.split_whitespace();
        let (hub, port, state) = (words.next()?, words.next()?, words.next()?);
        // 4 is "nothing connected".
        (hub == if fast { "ss" } else { "hs" } && state.parse() == Ok(4)).then(|| port.parse().ok())?
    })
}

/// The device that the driver has on a port, by the name the kernel gives it.
fn on_port(status: &str, port: u32) -> Option<String> {
    status.lines().find_map(|l| {
        let words: Vec<_> = l.split_whitespace().collect();
        (words.len() >= 7 && words[1].parse() == Ok(port)).then(|| words[6].to_string()).filter(|n| n != "0-0")
    })
}

/// Lets the user use the device. Systems give that right to whoever sits at the computer, which nobody does here.
fn hand_over(port: u32, uid: u32) {
    let begun = Instant::now();
    let mut done = vec![];
    // Drivers take their time, and some devices change what they are.
    while begun.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(200));
        let Some(name) = fs::read_to_string(format!("{DRIVER}/status")).ok().and_then(|s| on_port(&s, port)) else { continue };
        for node in nodes(&Path::new("/sys/bus/usb/devices").join(name), 0) {
            // Disks stay with root: programs reach them through the system, which checks file systems and rights.
            let characters = fs::metadata(&node).is_ok_and(|m| m.mode() & 0o170000 == 0o020000);
            if characters && !done.contains(&node) && std::os::unix::fs::chown(&node, Some(uid), None).is_ok() {
                done.push(node);
            }
        }
    }
}

/// The files in /dev that belong to a device and its parts.
fn nodes(device: &Path, depth: usize) -> Vec<PathBuf> {
    let mut all = vec![];
    if let Ok(e) = fs::read_to_string(device.join("uevent")) {
        all.extend(e.lines().find_map(|l| l.strip_prefix("DEVNAME=")).filter(|n| !n.contains("..")).map(|n| Path::new("/dev").join(n)));
    }
    if depth < 8 {
        for d in fs::read_dir(device).into_iter().flatten().flatten() {
            // Links lead elsewhere, for example back to the hub.
            if d.file_type().is_ok_and(|t| t.is_dir()) {
                all.extend(nodes(&d.path(), depth + 1));
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_drivers_ports() {
        let status = "hub port sta spd dev      sockfd local_busid\n\
                      hs  0000 006 003 00010002 000003 1-1\n\
                      hs  0001 004 000 00000000 000000 0-0\n\
                      ss  0008 004 000 00000000 000000 0-0\n";
        assert_eq!((free_port(status, false), free_port(status, true)), (Some(1), Some(8)));
        assert_eq!((on_port(status, 0), on_port(status, 1)), (Some("1-1".into()), None));
        assert_eq!(free_port("hs  0000 006 003 00010002 000003 1-1\n", false), None);
    }
}
