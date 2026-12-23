//! USB devices of the viewer's computer, by way of the Linux kernel's own USB/IP driver. The kernel talks to a socket
//! that it gets from the system service, as that takes root's rights. The user's host connects its other end to the viewer.

use crate::service::{peer, receive_with_fd, send_with_fd};
use anyhow::{bail, ensure, Context, Result};
use slip_net::quinn::{RecvStream, SendStream};
use slip_proto::UsbDevice;
use std::{
    fs,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::{fs::{MetadataExt, PermissionsExt}, net::{UnixListener, UnixStream}}},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// Everyone may knock here. The service checks who it is.
const DOOR: &str = "/run/slipstream/usb";
const DRIVER: &str = "/sys/devices/platform/vhci_hcd.0";

/// Whether the service takes devices.
pub fn possible() -> bool {
    Path::new(DOOR).exists()
}

/// The user's side: attaches a device and carries its traffic until one side ends it.
pub async fn serve(mut tx: SendStream, mut rx: RecvStream) -> Result<()> {
    let device: UsbDevice = slip_net::read_msg(&mut rx).await?.context("no device was named")?;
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
    ensure!(peer(&s) == Some(0), "the system service does not answer");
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
                let uid = peer(&s).filter(|u| may(*u)).context("only a user with a Slipstream session may use this")?;
                let mut raw = [0u8; 8];
                let fd = receive_with_fd(&s, &mut raw)?;
                let word = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().expect("four bytes"));
                let (speed, id) = (word(0), word(4));
                // One at a time, so nobody else takes the port meanwhile.
                let port = free_port(&fs::read_to_string(format!("{DRIVER}/status"))?, speed >= 5).context("too many USB devices")?;
                fs::write(format!("{DRIVER}/attach"), format!("{port} {} {id} {speed}", fd.as_raw_fd())).context("the kernel refused the device")?;
                eprintln!("a USB device of the viewer is on port {port} for user {uid}");
                std::thread::spawn(move || hand_over(port, uid));
                anyhow::Ok(())
            })();
            let _ = s.write_all(done.map_or_else(|e| format!("{e:#}"), |()| "+".into()).as_bytes());
        }
    })?;
    Ok(())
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
