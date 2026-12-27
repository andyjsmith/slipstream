//! Virtual machines on this computer that viewers may open by name, such as slip://node/101.
//!
//! On a Proxmox node it is Proxmox that decides who may: accounts, API tokens and tickets all work, and need the right
//! VM.Console for the machine. Elsewhere it takes root, or a member of the group libvirt, who could do as they like with
//! virtual machines anyway.

use crate::login::{check_with, Login};
use anyhow::{bail, ensure, Context, Result};
use slip_proto::Warning;
use std::{
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

/// Where Proxmox keeps the control sockets of running machines, and the settings of all in the cluster.
const PROXMOX: &str = "/run/qemu-server";
const CLUSTER: &str = "/etc/pve/nodes";
/// Where others can put theirs, as NAME.qmp.
const OTHERS: &str = "/etc/slip-host/machines";
/// The part of Proxmox that answers requests on this node. It is not reachable from outside, so it speaks plain HTTP.
const API: &str = "127.0.0.1:85";

fn is_proxmox() -> bool {
    std::path::Path::new(CLUSTER).is_dir()
}

/// The certificate and key that Proxmox's web interface uses on this node: one put there on purpose, or its own.
pub fn certificate() -> Option<(Vec<u8>, Vec<u8>)> {
    let local = std::path::Path::new("/etc/pve/local");
    ["pveproxy-ssl", "pve-ssl"].iter().find_map(|n| {
        let read = |end: &str| std::fs::read(local.join(format!("{n}.{end}"))).ok();
        Some((read("pem")?, read("key")?))
    })
}

/// The machine's control socket. The error is meant for the person who asks.
fn find(name: &str) -> Result<PathBuf, String> {
    let fine = !name.starts_with('.') && name.len() < 100 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !fine || name.is_empty() {
        return Err("There is no such virtual machine.".into());
    }
    if !is_proxmox() {
        let p = PathBuf::from(OTHERS).join(format!("{name}.qmp"));
        return if p.exists() { Ok(p) } else { Err(format!("There is no running virtual machine {name} here.")) };
    }
    let running = PathBuf::from(PROXMOX).join(format!("{name}.qmp"));
    // The socket's file stays behind when a machine is switched off.
    let pid = std::fs::read_to_string(running.with_extension("pid")).unwrap_or_default();
    if running.exists() && !pid.trim().is_empty() && PathBuf::from("/proc").join(pid.trim()).exists() {
        return Ok(running);
    }
    let node = std::fs::read_dir(CLUSTER).into_iter().flatten().flatten()
        .find(|n| n.path().join("qemu-server").join(format!("{name}.conf")).exists())
        .map(|n| n.file_name().to_string_lossy().into_owned());
    Err(match node {
        Some(n) if n != crate::share::host_name() => format!("This virtual machine is on the node {n}."),
        Some(_) => "This virtual machine is switched off.".into(),
        None => "There is no such virtual machine.".into(),
    })
}

/// Has `slip-proxmox` look for settings that make a machine slow or awkward, and passes on what it finds. It takes root's
/// rights to begin, and a moment to end. Finds nothing outside of Proxmox.
pub fn look_over(control: &std::path::Path, found: impl FnOnce(Vec<Warning>) + Send + 'static) {
    let Some(name) = control.file_stem().filter(|_| control.starts_with(PROXMOX)) else { return };
    let mut c = Command::new("slip-proxmox");
    let c = c.args(["check", "--for-viewer"]).arg(name).stdin(Stdio::null()).stdout(Stdio::piped());
    match c.spawn() {
        Ok(c) => drop(std::thread::spawn(move || match c.wait_with_output() {
            Ok(o) if o.status.success() => found(warnings(&String::from_utf8_lossy(&o.stdout))),
            _ => eprintln!("the machine's settings could not be checked"),
        })),
        Err(e) => eprintln!("the machine's settings could not be checked: {e}"),
    }
}

/// A line for each: what it is, a tab, and the command that changes it.
fn warnings(text: &str) -> Vec<Warning> {
    text.lines().filter_map(|l| l.split_once('\t')).map(|(text, fix)| Warning { text: text.into(), fix: fix.into() }).collect()
}

/// Checks a login for one machine and tells where that is. Nobody learns what exists without a valid login. Blocks.
pub fn open(from: std::net::IpAddr, user: &str, password: &str, name: &str) -> Result<PathBuf, String> {
    check_with(from, user, password, |user, password| {
        if is_proxmox() {
            proxmox(user, password, name).map_err(|e| format!("{e:#}"))?;
        } else {
            let l = Login::new(user, password)?;
            if !crate::service::is_in_charge(&l.user) {
                return Err("This account may not use virtual machines. It has to be in the group libvirt.".into());
            }
        }
        Ok(())
    })?;
    find(name)
}

/// Asks Proxmox. Its accounts belong to realms, and tokens to accounts: ann@pve, ann@pve!laptop. Like at its own login,
/// a ticket can take the place of the password, so that programs which are already logged in need not know that.
fn proxmox(user: &str, password: &str, name: &str) -> Result<()> {
    const WRONG: &str = "Wrong user name or password.";
    ensure!(!user.contains(['\r', '\n']) && !password.contains(['\r', '\n']), WRONG);
    let user = if user.contains('@') { user.to_string() } else { format!("{user}@pam") };
    let header = if user.contains('!') {
        format!("Authorization: PVEAPIToken={user}={password}")
    } else {
        let body = format!("username={}&password={}", escape(&user), escape(password));
        let (status, r) = request("POST /api2/json/access/ticket", "", &body)?;
        ensure!(status == 200, WRONG);
        let ticket = r["data"]["ticket"].as_str().context(WRONG)?;
        ensure!(
            !ticket.starts_with("PVE:!tfa!") && r["data"]["NeedTFA"].as_u64().unwrap_or(0) == 0,
            "This account needs a second factor. Use an API token instead: its name as the user, its secret as the password.",
        );
        format!("Cookie: PVEAuthCookie={}", escape(ticket))
    };
    let path = format!("/vms/{}", escape(name));
    let (status, r) = request(&format!("GET /api2/json/access/permissions?path={path}"), &header, "")?;
    ensure!(status == 200, WRONG);
    ensure!(allows(&r, &format!("/vms/{name}")), "This account may not see the console of this virtual machine.");
    Ok(())
}

fn allows(answer: &serde_json::Value, path: &str) -> bool {
    // Rights that are not passed on to what lies below have the value 0, but count here.
    !answer["data"][path]["VM.Console"].is_null()
}

fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn request(what: &str, header: &str, body: &str) -> Result<(u16, serde_json::Value)> {
    let ask = || -> Result<Vec<u8>> {
        let mut s = TcpStream::connect_timeout(&API.parse()?, Duration::from_secs(3))?;
        s.set_read_timeout(Some(Duration::from_secs(15)))?;
        let header = if header.is_empty() { String::new() } else { format!("{header}\r\n") };
        let kind = "Content-Type: application/x-www-form-urlencoded";
        write!(s, "{what} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{header}{kind}\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
        let mut all = vec![];
        s.take(1 << 20).read_to_end(&mut all)?;
        Ok(all)
    };
    let all = ask().context("Proxmox does not answer")?;
    let Some(end) = all.windows(4).position(|w| w == b"\r\n\r\n") else { bail!("Proxmox does not answer") };
    let status = String::from_utf8_lossy(&all[..end]).split(' ').nth(1).and_then(|s| s.parse().ok()).context("Proxmox does not answer")?;
    Ok((status, serde_json::from_slice(&all[end + 4..]).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_come_with_or_without_a_command() {
        let w = |text: &str, fix: &str| Warning { text: text.into(), fix: fix.into() };
        assert_eq!(warnings("Slow.\tqm set 1 --cpu host\nOld.\t\nnoise\n"), [w("Slow.", "qm set 1 --cpu host"), w("Old.", "")]);
    }

    #[test]
    fn names_cannot_lead_elsewhere() {
        for n in ["", "..", "../101", "a/b", ".hidden", "a b", "ä"] {
            assert!(find(n).is_err(), "{n}");
        }
    }

    #[test]
    fn special_characters_stay_inside_their_field() {
        assert_eq!(escape("a@pam&x=ü"), "a%40pam%26x%3D%C3%BC");
    }

    #[test]
    fn the_right_has_to_be_for_this_machine() {
        let r = serde_json::json!({"data": {"/vms/101": {"VM.Console": 0, "VM.Audit": 1}, "/vms/102": {"VM.Audit": 1}}});
        assert!(allows(&r, "/vms/101"));
        assert!(!allows(&r, "/vms/102"));
        assert!(!allows(&r, "/vms/103"));
        assert!(!allows(&serde_json::Value::Null, "/vms/101"));
    }
}
