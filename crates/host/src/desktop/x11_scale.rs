//! How large X11 desktops draw things. X11 itself knows nothing of that: every desktop has settings of its own, most of
//! them a whole factor for windows and another one for text. What the user had there comes back afterward.

use anyhow::{bail, Context, Result};
use std::{collections::BTreeMap, io::Write, path::PathBuf, process::{Command, Stdio}};
use x11rb::{connection::Connection, protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode}, wrapper::ConnectionExt as _};

/// A setting's place: a folder and a name.
type Key = (&'static str, &'static str);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Xfce,
    Mate,
    Cinnamon,
    /// Only the resources that all programs may read.
    Other,
}

/// The last thing to set is 100, which puts everything back.
pub struct Scale {
    kind: Kind,
    nested: bool,
    now: u32,
}

/// The factor for windows, which is a whole number, and the one for text on top of it.
fn factors(percent: u32) -> (u32, f64) {
    let whole = ((percent + 25) / 100).max(1);
    (whole, f64::from(percent) / 100.0 / f64::from(whole))
}

impl Scale {
    pub fn new(nested: bool) -> Self {
        let current = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase();
        let is = |n: &str| current.split(':').any(|d| d == n);
        let kind = if is("XFCE") { Kind::Xfce } else if is("MATE") { Kind::Mate } else if is("X-CINNAMON") { Kind::Cinnamon } else { Kind::Other };
        // A host that was killed could not put things back.
        Self { kind, nested, now: if saved().is_empty() { 100 } else { 0 } }
    }

    /// 0 leaves it to the desktop, and 100 is how it is by itself.
    pub fn set(&mut self, percent: u32) {
        let percent = if percent == 0 { 100 } else { percent };
        if percent == self.now {
            return;
        }
        let done = if self.nested { nested(percent) } else if percent == 100 { self.restore() } else { self.change(percent) };
        match done {
            Ok(()) => self.now = percent,
            Err(e) => eprintln!("the desktop was not scaled to {percent}%: {e:#}"),
        }
    }

    fn change(&self, percent: u32) -> Result<()> {
        let (windows, text) = factors(percent);
        let (dpi, cursor) = ((96.0 * text).round() as u32, 24 * percent / 100);
        let mut want: Vec<(Key, &str, String)> = vec![];
        match self.kind {
            Kind::Xfce => {
                want.push((("xsettings", "/Gdk/WindowScalingFactor"), "int", windows.to_string()));
                want.push((("xsettings", "/Xft/DPI"), "int", dpi.to_string()));
                want.push((("xsettings", "/Gtk/CursorThemeSize"), "int", cursor.to_string()));
                want.extend(title_bars(percent).map(|t| (TITLE_BARS, "string", t)));
            }
            Kind::Mate => {
                want.push((("org.mate.interface", "window-scaling-factor"), "", windows.to_string()));
                want.push((("org.mate.font-rendering", "dpi"), "", format!("{dpi}.0")));
                want.push((("org.mate.peripherals-mouse", "cursor-size"), "", cursor.to_string()));
            }
            // It has a factor for windows too, but heeds that only when it starts.
            Kind::Cinnamon => {
                want.push((("org.cinnamon.desktop.interface", "text-scaling-factor"), "", format!("{:.2}", f64::from(percent) / 100.0)));
                want.push((("org.cinnamon.desktop.interface", "cursor-size"), "", cursor.to_string()));
            }
            Kind::Other => {}
        }
        let mut old = saved();
        for (key, ..) in &want {
            if !old.contains_key(&name(*key)) {
                old.insert(name(*key), self.read(*key)?);
            }
        }
        // Before anything changes, so that it can be undone whatever happens.
        save(&old)?;
        for (key, kind, value) in &want {
            self.write(*key, kind, value)?;
        }
        // XFCE does this by itself, and would do so again.
        if self.kind != Kind::Xfce {
            resources(Some((96 * percent / 100, cursor)))?;
        }
        Ok(())
    }

    fn restore(&self) -> Result<()> {
        for (name, value) in saved() {
            let Some((folder, key)) = name.split_once(' ') else { continue };
            match (self.kind, value) {
                (Kind::Xfce, Some(v)) => drop(run("xfconf-query", &["-c", folder, "-p", key, "-s", &v])?),
                (Kind::Xfce, None) => drop(run("xfconf-query", &["-c", folder, "-p", key, "-r"])),
                (_, Some(v)) => drop(run("gsettings", &["set", folder, key, &v])?),
                (_, None) => drop(run("gsettings", &["reset", folder, key])?),
            }
        }
        save(&BTreeMap::new())?;
        if self.kind != Kind::Xfce {
            resources(None)?;
        }
        Ok(())
    }

    /// `None` is a setting that nobody has made.
    fn read(&self, (folder, key): Key) -> Result<Option<String>> {
        match self.kind {
            // An error means that it was never set.
            Kind::Xfce => Ok(run("xfconf-query", &["-c", folder, "-p", key]).ok()),
            _ => run("gsettings", &["get", folder, key]).map(|v| Some(v.rsplit(' ').next().unwrap_or_default().to_string())),
        }
    }

    fn write(&self, (folder, key): Key, kind: &str, value: &str) -> Result<()> {
        match self.kind {
            Kind::Xfce => run("xfconf-query", &["-c", folder, "-p", key, "-n", "-t", kind, "-s", value]).map(drop),
            _ => run("gsettings", &["set", folder, key, value]).map(drop),
        }
    }
}

const TITLE_BARS: Key = ("xfwm4", "/general/theme");

/// XFCE's title bars are pictures, which some themes also have in larger sizes.
fn title_bars(percent: u32) -> Option<String> {
    let now = match saved().get(&name(TITLE_BARS)) {
        Some(before) => before.clone(),
        None => run("xfconf-query", &["-c", TITLE_BARS.0, "-p", TITLE_BARS.1]).ok(),
    }
    .unwrap_or_else(|| "Default".into());
    let larger = match percent {
        ..=124 => return None,
        125..=174 => "-hdpi",
        _ => "-xhdpi",
    };
    let theme = format!("{now}{larger}");
    let home = std::env::var("HOME").unwrap_or_default();
    let there = [format!("{home}/.themes"), format!("{home}/.local/share/themes"), "/usr/share/themes".into()].iter().any(|d| PathBuf::from(d).join(&theme).exists());
    there.then_some(theme)
}

fn name((folder, key): Key) -> String {
    format!("{folder} {key}")
}

fn run(program: &str, args: &[&str]) -> Result<String> {
    output(Command::new(program).args(args))
}

fn output(command: &mut Command) -> Result<String> {
    let o = command.stdin(Stdio::null()).output().with_context(|| format!("run {command:?}"))?;
    if !o.status.success() {
        bail!("{command:?}: {}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// What the user had, by setting. It is in a file because it has to outlast this program.
type Saved = BTreeMap<String, Option<String>>;

fn file() -> Option<PathBuf> {
    crate::config_dir().ok().map(|d| d.join("before-scaling"))
}

fn saved() -> Saved {
    parse(&file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default())
}

fn parse(text: &str) -> Saved {
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.strip_prefix('+').map(str::to_string))).collect()
}

fn text(saved: &Saved) -> String {
    saved.iter().map(|(k, v)| format!("{k}={}\n", v.as_ref().map_or("-".into(), |v| format!("+{v}")))).collect()
}

fn save(saved: &Saved) -> Result<()> {
    let file = file().context("no home directory")?;
    if saved.is_empty() {
        let _ = std::fs::remove_file(file);
        return Ok(());
    }
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    std::fs::File::create(file)?.write_all(text(saved).as_bytes())?;
    Ok(())
}

/// The resources on the X server that many programs read as they start: the size of text and of the pointer. `None`
/// takes them out.
fn resources(want: Option<(u32, u32)>) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let old = conn.get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 20)?.reply()?.value;
    let new = with_sizes(&String::from_utf8_lossy(&old), want);
    conn.change_property8(PropMode::REPLACE, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, new.as_bytes())?.check()?;
    Ok(())
}

fn with_sizes(old: &str, want: Option<(u32, u32)>) -> String {
    let mut lines: Vec<String> = old.lines().filter(|l| !l.starts_with("Xft.dpi:") && !l.starts_with("Xcursor.size:")).map(String::from).collect();
    if let Some((dpi, cursor)) = want {
        lines.extend([format!("Xft.dpi:\t{dpi}"), format!("Xcursor.size:\t{cursor}")]);
    }
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// Wayland desktops can scale, each with a command of its own.
fn nested(percent: u32) -> Result<()> {
    let scale = format!("{:.2}", f64::from(percent) / 100.0);
    let current = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase();
    if current.contains("NIRI") {
        // This program was started before the desktop was, and so was not told.
        let socket = newest("niri.").context("niri does not answer")?;
        let niri = |args: &[&str]| output(Command::new("niri").env("NIRI_SOCKET", &socket).arg("msg").args(args));
        let all: serde_json::Value = serde_json::from_str(&niri(&["--json", "outputs"])?)?;
        let screen = all.as_object().and_then(|o| o.keys().next()).context("niri has no screen")?;
        return niri(&["output", screen, "scale", &scale]).map(drop);
    }
    if current.contains("SWAY") {
        let socket = newest("sway-ipc.").context("sway does not answer")?;
        return output(Command::new("swaymsg").arg("-s").arg(socket).args(["output", "*", "scale", &scale])).map(drop);
    }
    bail!("this desktop can only be scaled in its own settings")
}

/// The socket that was made last, of those with such a name.
fn newest(start: &str) -> Option<PathBuf> {
    let all = std::fs::read_dir(std::env::var("XDG_RUNTIME_DIR").ok()?).ok()?;
    let ours = all.flatten().map(|f| f.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(start)));
    ours.max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_scale() {
        let near = |p, w, t: f64| {
            let (a, b) = factors(p);
            a == w && (b - t).abs() < 0.001
        };
        assert!(near(100, 1, 1.0) && near(125, 1, 1.25) && near(150, 1, 1.5) && near(175, 2, 0.875) && near(200, 2, 1.0) && near(250, 2, 1.25) && near(300, 3, 1.0));
    }

    #[test]
    fn remembers_what_was_there() {
        let s = Saved::from([("xsettings /Xft/DPI".into(), None), ("xfwm4 /general/theme".into(), Some("A=B c".into()))]);
        assert_eq!(parse(&text(&s)), s);
        assert!(parse("").is_empty());
    }

    #[test]
    fn keeps_other_resources() {
        let old = "*color1:\tred\nXft.dpi:\t96\nXft.hinting:\t1\n";
        assert_eq!(with_sizes(old, Some((144, 36))), "*color1:\tred\nXft.hinting:\t1\nXft.dpi:\t144\nXcursor.size:\t36\n");
        assert_eq!(with_sizes(old, None), "*color1:\tred\nXft.hinting:\t1\n");
    }
}
