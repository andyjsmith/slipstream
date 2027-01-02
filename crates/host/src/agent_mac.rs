//! What happens when somebody opens the app: from then on, the host starts whenever they log in.

use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_char, c_int, CString},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const LABEL: &str = "io.github.andyjsmith.slipstream.host";

extern "C" {
    fn slip_mac_ask(title: *const c_char, text: *const c_char, first: *const c_char, second: *const c_char) -> c_int;
}

/// The program in the app, if that was opened, rather than started with options or in a terminal.
pub fn opened_as_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    (std::env::args_os().len() == 1 && exe.parent()?.ends_with("Contents/MacOS") && !std::io::IsTerminal::is_terminal(&std::io::stderr())).then_some(exe)
}

/// True if the second button was chosen.
fn ask(title: &str, text: &str, first: &str, second: Option<&str>) -> bool {
    let c = |s: &str| CString::new(s).unwrap_or_default();
    let (title, text, first, second) = (c(title), c(text), c(first), second.map(c));
    // SAFETY: all texts outlive the call, which comes from the main thread.
    unsafe { slip_mac_ask(title.as_ptr(), text.as_ptr(), first.as_ptr(), second.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())) == 1 }
}

fn launchctl(args: &[&str]) -> bool {
    Command::new("/bin/launchctl").args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn plist(exe: &Path, log: &Path) -> String {
    let text = |p: &Path| p.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{}</string><string>--agent</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>{}</string>
</dict></plist>
"#,
        text(exe), text(log)
    )
}

pub fn set_up(exe: &Path) -> Result<()> {
    // macOS runs apps that were not moved yet from a place that is gone later.
    if exe.starts_with("/Volumes") || exe.to_string_lossy().contains("/AppTranslocation/") {
        ask("Move Slipstream Host first", "Drag it to your Applications folder, then open it there.", "OK", None);
        return Ok(());
    }
    let home = PathBuf::from(std::env::var_os("HOME").context("no home directory")?);
    let agents = home.join("Library/LaunchAgents");
    let file = agents.join(format!("{LABEL}.plist"));
    // SAFETY: no preconditions.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let service = format!("{domain}/{LABEL}");
    std::fs::create_dir_all(&agents)?;
    std::fs::write(&file, plist(exe, &home.join("Library/Logs/slip-host.log")))?;
    launchctl(&["bootout", &service]);
    // The old one needs a moment to end.
    let started = (0..20).any(|_| {
        launchctl(&["bootstrap", &domain, &file.to_string_lossy()]) || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            false
        }
    });
    ensure!(started, "launchd did not start the host");
    let text = format!(
        "Connect to {} with the name and password of your account on this Mac. It starts whenever you log in.\n\n\
         macOS has to allow two things, in System Settings > Privacy & Security:\n\
         • Screen & System Audio Recording\n• Accessibility, for the mouse and keyboard",
        crate::native::host_name()
    );
    if ask("This Mac can be reached with Slipstream", &text, "OK", Some("Turn Off")) {
        launchctl(&["bootout", &service]);
        std::fs::remove_file(&file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_fit_into_the_file() {
        let p = plist(Path::new("/Apps/A & B.app/Contents/MacOS/slip-host"), Path::new("/l"));
        assert!(p.contains("<string>/Apps/A &amp; B.app/Contents/MacOS/slip-host</string><string>--agent</string>"));
    }
}
