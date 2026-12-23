//! Slipstream viewer: shows a remote desktop.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod keys;
mod layout;
mod prefs;
mod screen;
mod system;
mod ui;
#[cfg_attr(windows, path = "video_windows.rs")]
#[cfg_attr(not(windows), path = "video_gpu.rs")]
mod video;

use anyhow::{ensure, Context, Result};
use clap::Parser;
use slip_client::{hosts, link};
use std::{io::Read, path::{Path, PathBuf}};

#[derive(Parser)]
#[command(version, about, after_help = "\
Settings given here are changes to the remembered ones. The viewer's own settings change them at any time.

To connect without any questions:
  slip-viewer slip://ann@myserver --password-file secret.txt --accept-new
  slip-viewer myserver --key KEY")]
pub struct Args {
    /// Host to connect to: slip://myserver, or just a name or address, with an optional user@ in front and
    /// :port behind. A virtual machine on a host is slip://node/101
    host: Option<String>,
    /// Account on the host
    #[arg(long, short)]
    user: Option<String>,
    /// Its password. Other programs on this computer can see it here; the variable or a file is safer
    #[arg(long, env = "SLIP_PASSWORD", hide_env_values = true)]
    password: Option<String>,
    /// Read the password from the first line of this file, or of the standard input for "-"
    #[arg(long, value_name = "FILE")]
    password_file: Option<PathBuf>,
    /// Pairing key printed by "slip-host --show-key", instead of an account
    #[arg(long, env = "SLIP_KEY", hide_env_values = true)]
    key: Option<slip_net::PairingKey>,
    /// Accept only the host with this identity, without asking
    #[arg(long, value_parser = fingerprint, value_name = "HEX")]
    fingerprint: Option<[u8; 32]>,
    /// Do not ask about hosts that were never used before. One that has changed is still asked about
    #[arg(long)]
    accept_new: bool,
    /// Frames per second, up to what the host allows; 0 takes the host's limit
    #[arg(long)]
    fps: Option<u32>,
    /// Picture quality while things move, from 1 to 100
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,
    /// Most bandwidth to use, in megabits per second; 0 follows what the network can do, and 4294967295 is no limit
    #[arg(long)]
    bitrate_mbps: Option<u32>,
    /// Play the host's sound
    #[arg(long)]
    sound: Option<bool>,
    /// Let programs on the remote desktop record from this computer's microphone
    #[arg(long)]
    microphone: Option<bool>,
    /// What to do with documents printed on the remote desktop: off, printer (this computer's default one), or open
    #[arg(long, value_name = "WHERE")]
    printing: Option<slip_client::print::To>,
    /// Attach this USB device to the remote computer, by its bus ID such as 1-4. "usbip list -l" or "usbipd list" shows it.
    /// Can be given several times
    #[arg(long, value_name = "BUSID")]
    usb: Vec<String>,
    /// Resize the remote desktop along with the window
    #[arg(long)]
    auto_resize: Option<bool>,
    /// How large the desktop draws things, in percent; 0 is like this display, 1 leaves it to the desktop
    #[arg(long)]
    scale: Option<u32>,
    /// Start in full screen. Ctrl+Alt+Enter switches at any time, Ctrl+Alt+M opens the settings
    #[arg(long)]
    fullscreen: bool,
    /// Use several displays in full screen, up to four: all but those left out in the settings
    #[arg(long)]
    all_displays: bool,
    /// Print speed and timing once a second
    #[arg(long)]
    stats: bool,
    /// Save the picture shown after three seconds as raw BGRA, for testing
    #[arg(long, hide = true)]
    snapshot: Option<PathBuf>,
    /// Decode and draw on the CPU, for testing
    #[arg(long, hide = true)]
    no_gpu: bool,
}

fn fingerprint(s: &str) -> Result<[u8; 32], String> {
    hosts::unhex(s).ok_or_else(|| "an identity is 64 hex characters".into())
}

/// Takes the user out of "user@host".
fn split_user(address: &str) -> (Option<String>, String) {
    let a = slip_proto::strip_scheme(address);
    // A machine's name comes after the host and may hold anything.
    let (front, machine) = a.find('/').map_or((a, ""), |i| a.split_at(i));
    match front.rsplit_once('@').map(|(u, h)| (u, format!("{h}{machine}"))) {
        Some((u, h)) if !u.is_empty() => (Some(u.into()), h),
        _ => (None, a.into()),
    }
}

fn first_line(file: &Path) -> Result<String> {
    let mut text = String::new();
    if file == Path::new("-") {
        std::io::stdin().read_line(&mut text)?;
    } else {
        std::fs::File::open(file).and_then(|f| f.take(4096).read_to_string(&mut text)).with_context(|| format!("read {}", file.display()))?;
    }
    Ok(text.lines().next().unwrap_or_default().to_string())
}

fn target(args: &mut Args) -> Result<Option<link::Target>> {
    let password = args.password.take();
    let password = match &args.password_file {
        Some(f) => Some(first_line(f)?),
        None => password,
    };
    let Some(host) = &args.host else {
        ensure!(args.key.is_none() && password.is_none(), "a key or password needs the host it is for");
        return Ok(None);
    };
    let (user, address) = split_user(host);
    let user = args.user.clone().or(user).or_else(|| hosts::Hosts::load().find(&address).map(|k| k.user.clone()));
    Ok(Some(link::Target {
        address, user: user.unwrap_or_default(), password: password.unwrap_or_default(), key: args.key.take(), fingerprint: args.fingerprint,
        accept_new: args.accept_new, remember: true,
    }))
}

fn main() -> Result<()> {
    let mut args = Args::parse();
    let target = target(&mut args)?;
    app::run(args, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_are_taken_from_addresses() {
        assert_eq!(split_user("slip://ann@box:1/"), (Some("ann".into()), "box:1".into()));
        assert_eq!(split_user("ann@corp.example@box"), (Some("ann@corp.example".into()), "box".into()));
        assert_eq!(split_user("box"), (None, "box".into()));
        assert_eq!(split_user("slip://root@pam@node/101"), (Some("root@pam".into()), "node/101".into()));
    }
}
