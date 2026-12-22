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
}

impl Default for Prefs {
    fn default() -> Self {
        Self { settings: Settings::default(), auto_resize: true, clipboard: true }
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
            "fps = {}\nquality = {}\nbitrate_mbps = {}\nexact = {}\nsound = {}\nauto_resize = {}\nclipboard = {}\n",
            s.fps, s.quality, s.bitrate_mbps, s.exact, s.audio, self.auto_resize, self.clipboard
        )
    }

    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("slip-viewer").join("settings.txt"))
    }

    pub fn load() -> Self {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).map_or_else(Self::default, |t| Self::parse(&t))
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        let write = || {
            std::fs::create_dir_all(path.parent().expect("has a folder"))?;
            std::fs::write(&path, self.text())
        };
        if let Err(e) = write() {
            eprintln!("settings were not saved to {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_bad_lines() {
        let mut p = Prefs { auto_resize: false, clipboard: false, ..Default::default() };
        (p.settings.fps, p.settings.quality, p.settings.audio) = (144, 90, false);
        assert_eq!(Prefs::parse(&p.text()), p);
        assert_eq!(Prefs::parse("fps = lots\nnonsense\ncolour = red"), Prefs::default());
        assert_eq!(Prefs::parse("quality = 0").settings.quality, 1);
    }
}
