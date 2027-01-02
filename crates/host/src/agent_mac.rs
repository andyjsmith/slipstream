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
    fn slip_mac_missing(ask: c_int) -> c_int;
}

/// Started by launchd, which starts it again whenever it ends. So it must not ask for anything.
pub fn is_agent() -> bool {
    std::env::args_os().any(|a| a == "--agent")
}

/// Whether macOS lets this program record the screen.
pub fn may_record() -> bool {
    // SAFETY: no preconditions.
    unsafe { slip_mac_missing(0) & 1 == 0 }
}

/// Waits until the user allowed recording. A program only gets to know that from its start on, so others are started to look.
pub fn wait_until_allowed() -> Result<()> {
    if may_record() {
        return Ok(());
    }
    eprintln!("waiting until macOS lets this program record the screen: System Settings > Privacy & Security > Screen & System Audio Recording");
    let exe = std::env::current_exe()?;
    while !Command::new(&exe).arg("--may-record").status().is_ok_and(|s| s.success()) {
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    // launchd starts it again, and then it may.
    std::process::exit(0)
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

/// Offers to install the driver that comes with the app, unless the same one is there.
fn microphone(exe: &Path) -> Result<()> {
    const NAME: &str = "SlipstreamMicrophone.driver";
    let source = "Contents/Resources/source";
    let Some(new) = exe.parent().and_then(Path::parent).map(|p| p.join("Resources").join(NAME)) else { return Ok(()) };
    let old = Path::new("/Library/Audio/Plug-Ins/HAL").join(NAME);
    let Ok(ours) = std::fs::read(new.join(source)) else { return Ok(()) };
    if std::fs::read(old.join(source)).is_ok_and(|there| there == ours) {
        return Ok(());
    }
    let text = "Programs on this Mac can then record the viewer's microphone. This installs an audio driver, which takes an administrator's password. \
                Sound stops for a moment.";
    if ask("Use viewers' microphones?", text, "Install", Some("Not Now")) {
        return Ok(());
    }
    // The path is an argument, not part of the script, as it may contain anything.
    let script = r#"on run {new}
do shell script "d=/Library/Audio/Plug-Ins/HAL; mkdir -p $d && rm -rf $d/SlipstreamMicrophone.driver && cp -R " & quoted form of new & " $d/ && chown -R root:wheel $d/SlipstreamMicrophone.driver && killall coreaudiod" with administrator privileges
end run"#;
    let out = Command::new("/usr/bin/osascript").args(["-e", script]).arg(&new).output()?;
    let why = String::from_utf8_lossy(&out.stderr);
    // -128: the user changed their mind.
    if !out.status.success() && !why.contains("-128") {
        ask("The microphone was not installed", why.trim(), "OK", None);
    }
    Ok(())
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
    let wanted = plist(exe, &home.join("Library/Logs/slip-host.log"));
    // Opening the app again must not end a session.
    let runs = std::fs::read_to_string(&file).is_ok_and(|there| there == wanted) && launchctl(&["print", &service]);
    if !runs {
        std::fs::write(&file, wanted)?;
        launchctl(&["bootout", &service]);
    }
    // The old one needs a moment to end.
    let started = runs || (0..20).any(|_| {
        launchctl(&["bootstrap", &domain, &file.to_string_lossy()]) || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            false
        }
    });
    ensure!(started, "launchd did not start the host");
    // Only here, where somebody is looking, and once.
    // SAFETY: no preconditions.
    let missing = unsafe { slip_mac_missing(0) };
    for (bit, what) in [(1, "ScreenCapture"), (2, "Accessibility")] {
        if missing & bit != 0 {
            // An entry of an older build may be left, which looks as if it was allowed.
            let _ = Command::new("/usr/bin/tccutil").args(["reset", what, "io.github.andyjsmith.slipstream.host"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
    // SAFETY: no preconditions.
    unsafe { slip_mac_missing(1) };
    let text = format!(
        "Connect to {} with the name and password of your account on this Mac. It starts whenever you log in.\n\n\
         macOS has to allow two things, in System Settings > Privacy & Security:\n\
         • Screen & System Audio Recording\n• Accessibility, for the mouse and keyboard",
        crate::native::host_name()
    );
    if ask("This Mac can be reached with Slipstream", &text, "OK", Some("Turn Off")) {
        launchctl(&["bootout", &service]);
        std::fs::remove_file(&file)?;
        return Ok(());
    }
    microphone(exe)?;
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
