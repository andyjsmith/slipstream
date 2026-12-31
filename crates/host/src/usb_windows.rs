//! USB devices on Windows, by way of usbip-win2, whose driver plugs in what a USB/IP server offers. This is such a server,
//! for one device at a time and only for this computer. Behind it is the viewer's device, or our own microphone
//! or camera.

use anyhow::{bail, ensure, Context, Result};
use slip_net::quinn::{RecvStream, SendStream};
use crate::usb_camera::{self, Camera};
use slip_proto::{CameraMode, UsbDevice};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

const VERSION: u16 = 0x0111;
const TAKE: u16 = 0x8003;

fn tool() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("ProgramFiles")?).join("USBip").join("usbip.exe");
    p.exists().then_some(p)
}

/// Whether the driver is installed.
pub fn possible() -> bool {
    tool().is_some()
}

/// Plays the viewer's camera until it is no longer shared.
pub fn camera(c: &Camera, modes: &[CameraMode]) -> Result<()> {
    let driver = attach(&usb_camera::DEVICE)?;
    let done = driver.try_clone().map_err(anyhow::Error::from).and_then(|from| usb_camera::run(from, &driver, c, modes));
    // The driver then removes the device.
    let _ = driver.shutdown(Shutdown::Both);
    done
}

/// Attaches a viewer's device and carries its traffic until one side ends it.
pub async fn serve(device: UsbDevice, mut tx: SendStream, mut rx: RecvStream) -> Result<()> {
    let attached = tokio::task::spawn_blocking(move || attach(&device)).await?;
    slip_net::write_msg(&mut tx, &attached.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))).await?;
    let driver = attached?;
    driver.set_nonblocking(true)?;
    let (mut from, mut to) = tokio::net::TcpStream::from_std(driver)?.into_split();
    // Whichever ends first takes the other along, and the driver then removes the device.
    tokio::select! {
        r = tokio::io::copy(&mut from, &mut tx) => r?,
        r = tokio::io::copy(&mut rx, &mut to) => r?,
    };
    Ok(())
}

/// Has the driver plug in a device. The connection to the driver, which carries the device's traffic from now on.
pub fn attach(d: &UsbDevice) -> Result<TcpStream> {
    let tool = tool().context("USB devices need the driver usbip-win2, which is not installed on the host")?;
    let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    door.set_nonblocking(true)?;
    // Other programs here could knock first. Only the driver knows this name.
    let mut secret = [0u8; 15];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut secret).ok().context("no random numbers")?;
    let name: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    let mut child = Command::new(tool)
        .args(["-t", &door.local_addr()?.port().to_string(), "attach", "-r", "127.0.0.1", "-b", &name, "--once"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
        .spawn()
        .context("cannot start usbip.exe")?;
    let start = Instant::now();
    let mut taken = None;
    let done = loop {
        if taken.is_none() {
            match door.accept() {
                Ok((s, _)) => taken = welcome(s, &name, d).ok(),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => break Err(e.into()),
            }
        }
        // It ends once Windows has the device, or with the reason why not.
        if let Some(status) = child.try_wait()? {
            let mut why = String::new();
            let _ = child.stderr.take().map(|mut e| e.read_to_string(&mut why));
            break if status.success() { Ok(()) } else { Err(anyhow::anyhow!("the driver refused the device: {}", why.trim())) };
        }
        if start.elapsed() > Duration::from_secs(20) {
            break Err(anyhow::anyhow!("the driver does not answer"));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if done.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    done?;
    let Some(s) = taken else { bail!("the driver did not fetch the device") };
    Ok(s)
}

/// Answers the driver's question for the device.
fn welcome(mut s: TcpStream, name: &str, d: &UsbDevice) -> Result<TcpStream> {
    s.set_nonblocking(false)?;
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut ask = [0u8; 40];
    s.read_exact(&mut ask)?;
    let wanted = ask[8..].split(|c| *c == 0).next().unwrap_or_default();
    ensure!(ask[2..4] == TAKE.to_be_bytes() && wanted == name.as_bytes(), "not the driver");
    s.write_all(&description(name, d))?;
    s.set_read_timeout(None)?;
    Ok(s)
}

/// The driver asks the device itself for everything but its speed and address.
fn description(name: &str, d: &UsbDevice) -> Vec<u8> {
    let mut b = [VERSION.to_be_bytes(), (TAKE & 0x7fff).to_be_bytes(), [0; 2], [0; 2]].concat();
    b.resize(8 + 312, 0);
    b[8..19].copy_from_slice(b"/slipstream");
    b[264..264 + name.len()].copy_from_slice(name.as_bytes());
    for (i, n) in [d.id >> 16, d.id & 0xffff, d.speed].into_iter().enumerate() {
        b[296 + i * 4..300 + i * 4].copy_from_slice(&n.to_be_bytes());
    }
    b
}
