//! USB devices of this computer, for the remote one. A separate program takes them over from the system and speaks
//! USB/IP: usbipd, which is part of Linux, or usbipd-win. This connects it to the host.

use anyhow::{bail, ensure, Context, Result};
use slip_net::quinn::Connection;
use slip_proto::{Opening, UsbDevice};
use std::time::Duration;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, sync::oneshot};

/// Where that program listens.
const LOCAL: (&str, u16) = ("127.0.0.1", 3240);
const VERSION: u16 = 0x0111;
const LIST: u16 = 0x8005;
const TAKE: u16 = 0x8003;
/// How a device is described: a path, a name, and numbers.
const DESCRIPTION: usize = 312;

/// A device that can be attached to the remote computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    /// By bus and port, such as "1-4.2". It stays the same while the device stays plugged in there.
    pub bus: String,
    pub name: String,
}

struct Described {
    bus: String,
    speed: u32,
    id: u32,
    vendor: u16,
    product: u16,
    interfaces: u8,
}

fn describe(b: &[u8; DESCRIPTION]) -> Described {
    let text = |b: &[u8]| String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or_default()).into_owned();
    let word = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("four bytes"));
    let half = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
    Described { bus: text(&b[256..288]), speed: word(296), id: word(288) << 16 | (word(292) & 0xffff), vendor: half(300), product: half(302), interfaces: b[311] }
}

async fn ask(code: u16, more: &[u8]) -> Result<TcpStream> {
    let ask = async {
        let mut s = TcpStream::connect(LOCAL).await.context(if cfg!(windows) {
            "usbipd-win is not installed or not running"
        } else {
            "usbipd is not running"
        })?;
        s.set_nodelay(true)?;
        let mut request = [VERSION.to_be_bytes(), code.to_be_bytes(), [0; 2], [0; 2]].concat();
        request.extend_from_slice(more);
        s.write_all(&request).await?;
        let mut head = [0u8; 8];
        s.read_exact(&mut head).await?;
        ensure!(u16::from_be_bytes([head[2], head[3]]) == code & 0x7fff, "it speaks another version of USB/IP");
        match u32::from_be_bytes([head[4], head[5], head[6], head[7]]) {
            0 => Ok(s),
            2 => bail!("the device is in use elsewhere"),
            _ => bail!("the device is not shared by usbipd, or is no longer there"),
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ask).await.context("usbipd does not answer")?
}

/// The devices that usbipd shares.
pub async fn list() -> Result<Vec<Local>> {
    let mut s = ask(LIST, &[]).await?;
    let mut all = vec![];
    for _ in 0..s.read_u32().await?.min(200) {
        let mut b = [0u8; DESCRIPTION];
        s.read_exact(&mut b).await?;
        let d = describe(&b);
        let mut interfaces = vec![0; usize::from(d.interfaces) * 4];
        s.read_exact(&mut interfaces).await?;
        all.push(Local { name: name(&d), bus: d.bus });
    }
    Ok(all)
}

fn name(d: &Described) -> String {
    let own = |what: &str| {
        // The name comes from elsewhere, so it must not lead out of the folder.
        let plain = d.bus.chars().all(|c| c.is_ascii_digit() || "-.".contains(c));
        let text = std::fs::read_to_string(format!("/sys/bus/usb/devices/{}/{what}", d.bus)).ok().filter(|_| cfg!(target_os = "linux") && plain)?;
        Some(text.trim().to_string()).filter(|t| !t.is_empty())
    };
    own("product").unwrap_or_else(|| format!("USB device {:04x}:{:04x}", d.vendor, d.product))
}

/// Attaches a device to the remote computer until `stop` is dropped. An error says why it ended otherwise.
pub async fn share(conn: &Connection, bus: &str, mut stop: oneshot::Receiver<()>) -> Result<()> {
    ensure!(bus.len() < 32, "no such device");
    let mut wanted = [0u8; 32];
    wanted[..bus.len()].copy_from_slice(bus.as_bytes());
    let run = async {
        let mut local = ask(TAKE, &wanted).await?;
        let mut b = [0u8; DESCRIPTION];
        local.read_exact(&mut b).await?;
        let d = describe(&b);
        let (mut tx, mut rx) = conn.open_bi().await?;
        slip_net::write_msg(&mut tx, &Opening::Usb(UsbDevice { speed: d.speed, id: d.id })).await?;
        let answer = slip_net::read_msg::<Result<(), String>>(&mut rx).await?.context("the host does not take USB devices")?;
        answer.map_err(anyhow::Error::msg)?;
        let (mut from, mut to) = local.split();
        tokio::select! {
            r = tokio::io::copy(&mut from, &mut tx) => r?,
            r = tokio::io::copy(&mut rx, &mut to) => r?,
        };
        bail!("the device was unplugged, or the remote computer let go of it")
    };
    tokio::select! {
        r = run => r,
        _ = &mut stop => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_descriptions() {
        let mut b = [0u8; DESCRIPTION];
        b[256..261].copy_from_slice(b"3-1.2");
        b[288..304].copy_from_slice(&[0, 0, 0, 3, 0, 0, 0, 7, 0, 0, 0, 3, 0x04, 0x6d, 0xc5, 0x2b]);
        b[311] = 2;
        let d = describe(&b);
        assert_eq!((d.bus.as_str(), d.id, d.speed, d.vendor, d.product, d.interfaces), ("3-1.2", 0x30007, 3, 0x46d, 0xc52b, 2));
    }
}
