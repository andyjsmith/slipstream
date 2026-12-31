//! What the viewer remembers between runs, in a small text file of "name = value" lines.

use slip_client::{files::{read, write}, print::To};
use slip_proto::{Fit, Settings};

#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub settings: Settings,
    /// Keep the text on both clipboards the same.
    pub clipboard: bool,
    /// How large the desktop draws things, in percent. 0 follows this computer's display.
    pub scale: u32,
    /// Use several displays in full screen: all but those below.
    pub all_displays: bool,
    /// Displays to leave alone, as [`crate::layout::name`] calls them. New ones are not in here, and so get used.
    pub skip_displays: Vec<String>,
    /// Go to full screen once connected.
    pub full_screen: bool,
    /// Lock the mouse by itself when a game wants it.
    pub games: bool,
    /// Programs there may record from this computer's microphone.
    pub microphone: bool,
    /// The camera that programs there may film with, [`slip_client::camera::ANY`], or nothing.
    pub camera: String,
    /// What happens to documents printed there.
    pub printing: To,
    /// Decode on the GPU if it can.
    pub hardware: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { settings: Settings::default(), clipboard: true, scale: 0, all_displays: false, skip_displays: vec![], full_screen: false, games: true, microphone: false, camera: String::new(), printing: To::Nowhere, hardware: true }
    }
}

impl Prefs {
    pub fn parse(text: &str) -> Self {
        let mut p = Self::default();
        p.apply(text);
        p
    }

    /// Unknown or damaged lines change nothing, so an old or edited file never stops the viewer.
    pub fn apply(&mut self, text: &str) {
        fn set<T: std::str::FromStr>(to: &mut T, value: &str) {
            if let Ok(v) = value.parse() {
                *to = v;
            }
        }
        let p = self;
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            match name.trim() {
                "fps" => set(&mut p.settings.fps, value),
                "quality" => set(&mut p.settings.quality, value),
                "bitrate_mbps" => set(&mut p.settings.bitrate_mbps, value),
                "mode" => set(&mut p.settings.mode, value),
                "exact" => set(&mut p.settings.exact, value),
                "sound" => set(&mut p.settings.audio, value),
                "size" => set(&mut p.settings.fit, value),
                // From before there was a choice
                "auto_resize" if value == "false" => p.settings.fit = Fit::Host,
                "scale" => set(&mut p.scale, value),
                "all_displays" => set(&mut p.all_displays, value),
                "skip_displays" => p.skip_displays = value.split_whitespace().map(str::to_string).collect(),
                "full_screen" => set(&mut p.full_screen, value),
                "games" => set(&mut p.games, value),
                "clipboard" => set(&mut p.clipboard, value),
                "microphone" => set(&mut p.microphone, value),
                "camera" => p.camera = if value == "off" { String::new() } else { value.into() },
                "printing" => set(&mut p.printing, value),
                "hardware_decoding" => set(&mut p.hardware, value),
                _ => {}
            }
        }
        p.settings.quality = p.settings.quality.clamp(1, 100);
    }

    pub fn text(&self) -> String {
        let s = &self.settings;
        format!(
            "mode = {}\nfps = {}\nquality = {}\nbitrate_mbps = {}\nexact = {}\nsound = {}\nsize = {}\nclipboard = {}\nscale = {}\nall_displays = {}\nskip_displays = {}\nfull_screen = {}\ngames = {}\nmicrophone = {}\ncamera = {}\nprinting = {}\nhardware_decoding = {}\n",
            s.mode.name(), s.fps, s.quality, s.bitrate_mbps, s.exact, s.audio, s.fit.name(), self.clipboard, self.scale, self.all_displays, self.skip_displays.join(" "), self.full_screen, self.games,
            self.microphone, self.camera, self.printing.name(), self.hardware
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_bad_lines() {
        let mut p = Prefs { clipboard: false, games: false, microphone: true, camera: "HD Webcam = 2".into(), printing: To::Printer, hardware: false, scale: 150, all_displays: true, skip_displays: vec!["0,0,1920x1080".into(), "-1280,5,1280x1024".into()], ..Default::default() };
        (p.settings.fps, p.settings.quality, p.settings.audio, p.settings.fit) = (144, 90, false, Fit::Viewer);
        assert_eq!(Prefs::parse(&p.text()), p);
        assert_eq!(Prefs::parse("fps = lots\nnonsense\ncolor = red"), Prefs::default());
        assert_eq!(Prefs::parse("auto_resize = false").settings.fit, Fit::Host);
        assert_eq!(Prefs::parse("quality = 0").settings.quality, 1);
    }
}
