//! What the viewer remembers between runs, in a small text file of "name = value" lines.

use slip_proto::Settings;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prefs {
    pub settings: Settings,
    /// Change the remote desktop's size along with the window.
    pub auto_resize: bool,
    /// Keep the text on both clipboards the same.
    pub clipboard: bool,
    /// How large the desktop draws things, in percent. 0 follows this computer's display.
    pub scale: u32,
    /// Use every display in full screen.
    pub all_displays: bool,
    /// Go to full screen once connected.
    pub full_screen: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { settings: Settings::default(), auto_resize: true, clipboard: true, scale: 0, all_displays: false, full_screen: false }
    }
}

impl Prefs {
    /// Unknown or damaged lines keep their default, so an old or edited file never stops the viewer.
    pub fn parse(text: &str) -> Self {
        fn set<T: std::str::FromStr>(to: &mut T, value: &str) {
            if let Ok(v) = value.parse() {
                *to = v;
            }
        }
        let mut p = Self::default();
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            match name.trim() {
                "fps" => set(&mut p.settings.fps, value),
                "quality" => set(&mut p.settings.quality, value),
                "bitrate_mbps" => set(&mut p.settings.bitrate_mbps, value),
                "exact" => set(&mut p.settings.exact, value),
                "sound" => set(&mut p.settings.audio, value),
                "auto_resize" => set(&mut p.auto_resize, value),
                "scale" => set(&mut p.scale, value),
                "all_displays" => set(&mut p.all_displays, value),
                "full_screen" => set(&mut p.full_screen, value),
                "clipboard" => set(&mut p.clipboard, value),
                _ => {}
            }
        }
        p.settings.quality = p.settings.quality.clamp(1, 100);
        p
    }

    pub fn text(&self) -> String {
        let s = &self.settings;
        format!(
            "fps = {}\nquality = {}\nbitrate_mbps = {}\nexact = {}\nsound = {}\nauto_resize = {}\nclipboard = {}\nscale = {}\nall_displays = {}\nfull_screen = {}\n",
            s.fps, s.quality, s.bitrate_mbps, s.exact, s.audio, self.auto_resize, self.clipboard, self.scale, self.all_displays, self.full_screen
        )
    }

    pub fn load() -> Self {
        read(FILE).map_or_else(Self::default, |t| Self::parse(&t))
    }

    pub fn save(&self) {
        write(FILE, &self.text());
    }
}

const FILE: &str = "settings.txt";

/// Where the viewer keeps its files.
fn folder() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    Some(base?.join("slip-viewer"))
}

pub fn read(name: &str) -> Option<String> {
    std::fs::read_to_string(folder()?.join(name)).ok()
}

/// Replaces a file as a whole, so that a crash in between leaves the old one.
pub fn write(name: &str, text: &str) {
    let Some(folder) = folder() else { return };
    let write = || {
        std::fs::create_dir_all(&folder)?;
        let new = folder.join(format!("{name}.{}.new", std::process::id()));
        std::fs::write(&new, text)?;
        std::fs::rename(&new, folder.join(name))
    };
    if let Err(e) = write() {
        eprintln!("{name} was not saved to {}: {e}", folder.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_bad_lines() {
        let mut p = Prefs { auto_resize: false, clipboard: false, scale: 150, all_displays: true, ..Default::default() };
        (p.settings.fps, p.settings.quality, p.settings.audio) = (144, 90, false);
        assert_eq!(Prefs::parse(&p.text()), p);
        assert_eq!(Prefs::parse("fps = lots\nnonsense\ncolour = red"), Prefs::default());
        assert_eq!(Prefs::parse("quality = 0").settings.quality, 1);
    }
}
