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
    /// Usbipd shares it already. Otherwise Windows asks an administrator the first time that it is attached.
    pub shared: bool,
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

/// The devices that can be attached. On Linux, these are the ones that usbipd shares.
pub async fn list() -> Result<Vec<Local>> {
    #[cfg(windows)]
    if let Some(all) = tokio::task::spawn_blocking(sharing::state).await? {
        // The program may be there without its service.
        ask(LIST, &[]).await?;
        return Ok(all);
    }
    let mut s = ask(LIST, &[]).await?;
    let mut all = vec![];
    for _ in 0..s.read_u32().await?.min(200) {
        let mut b = [0u8; DESCRIPTION];
        s.read_exact(&mut b).await?;
        let d = describe(&b);
        let mut interfaces = vec![0; usize::from(d.interfaces) * 4];
        s.read_exact(&mut interfaces).await?;
        all.push(Local { name: name(&d), bus: d.bus, shared: true });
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
        #[cfg(windows)]
        {
            let bus = bus.to_string();
            tokio::task::spawn_blocking(move || sharing::allow(&bus)).await??;
        }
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

/// Which devices usbipd-win shares. Only an administrator may change that, so this has its own program do it, which
/// Windows asks about. The viewer itself never gets those rights.
#[cfg(windows)]
mod sharing {
    use super::{state_of, Local};
    use anyhow::{bail, ensure, Context, Result};
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};
    use windows::{
        core::{w, HSTRING, PCWSTR},
        Win32::{
            Foundation::{CloseHandle, ERROR_CANCELLED, HWND},
            System::Threading::{GetExitCodeProcess, WaitForSingleObject, GetCurrentProcessId, CREATE_NO_WINDOW},
            UI::{Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW}, WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, SW_HIDE}},
        },
    };

    /// Where its installer puts it. Only administrators can change files there.
    fn program() -> Option<PathBuf> {
        let folder = std::env::var_os("ProgramFiles")?;
        Some(PathBuf::from(folder).join("usbipd-win").join("usbipd.exe")).filter(|p| p.exists())
    }

    /// Every device that is plugged in. None if the program is not there or says something else.
    pub fn state() -> Option<Vec<Local>> {
        let out = Command::new(program()?).arg("state").creation_flags(CREATE_NO_WINDOW.0).output().ok()?;
        state_of(&String::from_utf8_lossy(&out.stdout))
    }

    /// The window of this program that the user looks at. Without it, Windows only shows its question in the taskbar.
    fn window() -> HWND {
        let mut owner = 0;
        // SAFETY: no preconditions, and `owner` outlives the call.
        unsafe {
            let w = GetForegroundWindow();
            GetWindowThreadProcessId(w, Some(&mut owner));
            if owner == GetCurrentProcessId() { w } else { HWND::default() }
        }
    }

    /// Has the device shared if it is not yet. That lasts, also after a restart.
    pub fn allow(bus: &str) -> Result<()> {
        // It becomes part of a command for an administrator.
        ensure!(!bus.is_empty() && bus.chars().all(|c| c.is_ascii_digit() || c == '-'), "no such device");
        let Some(all) = state() else { return Ok(()) };
        if all.iter().any(|d| d.bus == bus && d.shared) {
            return Ok(());
        }
        ensure!(all.iter().any(|d| d.bus == bus), "the device is no longer there");
        let program = HSTRING::from(program().context("usbipd-win is not installed")?.as_os_str());
        let what = HSTRING::from(format!("bind --busid {bus}"));
        let mut i = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            hwnd: window(),
            lpVerb: w!("runas"),
            lpFile: PCWSTR(program.as_ptr()),
            lpParameters: PCWSTR(what.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        // SAFETY: the structure states its size, its strings live until the end, and the process is closed once.
        unsafe {
            match ShellExecuteExW(&mut i) {
                Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => bail!("an administrator has to allow this once for each device"),
                r => r.context("cannot share the device")?,
            }
            let mut code = 1;
            WaitForSingleObject(i.hProcess, 60_000);
            let r = GetExitCodeProcess(i.hProcess, &mut code);
            let _ = CloseHandle(i.hProcess);
            r?;
            ensure!(code == 0, "usbipd-win cannot share this device (code {code})");
        }
        Ok(())
    }
}

/// Reads what `usbipd state` prints. Just enough JSON for a list of flat objects with texts in them.
#[cfg(any(windows, test))]
fn state_of(json: &str) -> Option<Vec<Local>> {
    let list = json.split_once("\"Devices\"")?.1;
    let mut all = vec![];
    let (mut texts, mut text, mut chars) = (vec![], None::<String>, list.chars());
    // Texts, and None for a null: names and values in turn.
    while let Some(c) = chars.next() {
        match (&mut text, c) {
            (Some(t), '\\') => t.push(match chars.next()? {
                'n' | 'r' | 't' | 'b' | 'f' => ' ',
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('?')
                }
                c => c,
            }),
            (Some(_), '"') => texts.push(text.take()),
            (Some(t), c) => t.push(c),
            (None, '"') => text = Some(String::new()),
            (None, 'n') => texts.push(None),
            // The values of the others do not matter, but have to be counted.
            (None, 't' | 'f') => {
                texts.push(None);
                chars.by_ref().find(|c| *c == 'e')?;
            }
            (None, '{') => texts.clear(),
            (None, '}') => {
                let get = |name: &str| texts.chunks(2).find(|p| p[0].as_deref() == Some(name)).and_then(|p| p.get(1)?.clone());
                // Without a place, it is one that was shared once and is not plugged in.
                if let Some(bus) = get("BusId") {
                    all.push(Local { name: get("Description").unwrap_or_else(|| "USB device".into()), bus, shared: get("PersistedGuid").is_some() });
                }
                texts.clear();
            }
            (None, ']') => return Some(all),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_state_of_usbipd_win() {
        let json = r#"{"Devices":[{"BusId":"1-5","ClientIPAddress":null,"Description":"Bob\u0027s \"Stick\", USB","InstanceId":"USB\\VID_0627\\3","IsForced":false,"PersistedGuid":null,"StubInstanceId":null},
            {"BusId":null,"ClientIPAddress":null,"Description":"Gone","InstanceId":"x","IsForced":true,"PersistedGuid":"a-b","StubInstanceId":null},
            {"BusId":"2-1","ClientIPAddress":null,"Description":"Camera","InstanceId":"y","IsForced":false,"PersistedGuid":"c-d","StubInstanceId":null}]}"#;
        let local = |bus: &str, name: &str, shared| Local { bus: bus.into(), name: name.into(), shared };
        assert_eq!(state_of(json), Some(vec![local("1-5", "Bob's \"Stick\", USB", false), local("2-1", "Camera", true)]));
        assert_eq!(state_of(r#"{"Devices":[]}"#), Some(vec![]));
        assert_eq!((state_of(""), state_of("{\"Devices\":[{")), (None, None));
    }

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
