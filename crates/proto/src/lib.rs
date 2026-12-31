//! Wire messages shared by the host and every client.
//!
//! Stream layout on one QUIC connection:
//! - one bidirectional control stream opened by the client: [`ClientHello`], then [`ServerMsg`]s back. The first is
//!   [`ServerMsg::Welcome`], [`ServerMsg::Rejected`] or [`ServerMsg::Handoff`], after any number of [`ServerMsg::Wait`]
//! - unidirectional client streams carrying [`ClientMsg`]s (input and feedback travel separately)
//! - one unidirectional server stream per picture update: [`FrameHeader`] with moved areas, video bytes, a still image, exact pixels.
//!   Every screen has its own sequence of updates
//! - datagrams carry sound, see [`audio`]: what the desktop plays from the server, and the microphone from the client
//! - more bidirectional streams for devices: the server opens one for each [`PrintJob`],
//!   and the client one for each [`UsbDevice`]

use anyhow::{ensure, Context, Result};
pub mod audio;
pub mod jitter;
pub mod keys;
pub mod tiles;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Goes up only when older programs could not work with newer ones. What is just new keeps the number, by these rules:
/// - New messages are new variants at the end of [`ServerMsg`], [`ClientMsg`], or [`Opening`]. Whoever does not know one
///   skips it, see [`decode`]
/// - New fields go to the end of a whole message, where older programs do not read them. For newer programs they are
///   zero if they are missing: false, nothing, or empty. That must mean what older programs do
/// - Everything inside of messages stays as it is: structures in lists or in the middle, and all other enums
/// - Whoever must know whether the other side can do something asks for a field in [`Accepts`] or [`Offer`]
pub const PROTOCOL_VERSION: u32 = 12;
/// Changes with the version, so that the two sides never misread each other.
pub const ALPN: &[u8] = b"slip/12";
/// Both sides offer this too. They settle on it if they have no version in common, and then the host only says which
/// one it has: it closes the connection with [`about`] as the reason. None of this may ever change.
pub const ALPN_VERSION: &[u8] = b"slip-version";
/// The version of the whole program. Those with the same [`PROTOCOL_VERSION`] work together whatever this is.
pub const RELEASE: &str = env!("CARGO_PKG_VERSION");
pub const MAX_SCREENS: usize = 4;
/// Addresses may be written as slip://host or slip://host:port, followed by /machine for a virtual machine there.
pub const SCHEME: &str = "slip://";
pub const DEFAULT_PORT: u16 = 47800;
/// Largest control message. Cursor images are the biggest thing sent this way.
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
}

/// What matters most to the viewer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// The highest frame rate.
    #[default]
    Speed,
    /// Less work for the host: the desktop draws no more than the frame rate limit, and less is spent on each picture.
    LowCpu,
    /// As few bytes as possible, for more work.
    LowBandwidth,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Speed, Mode::LowCpu, Mode::LowBandwidth];

    /// As it is written on command lines and in files.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Speed => "speed",
            Mode::LowCpu => "low-cpu",
            Mode::LowBandwidth => "low-bandwidth",
        }
    }
}

impl std::str::FromStr for Mode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Mode::ALL.into_iter().find(|m| m.name() == s).ok_or_else(|| "use speed, low-cpu, or low-bandwidth".into())
    }
}

/// Which size the desktop has while it is shared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fit {
    /// That of its own monitors, if it has real ones, and otherwise the one that the viewer asks for.
    #[default]
    Auto,
    /// The one that the viewer asks for.
    Viewer,
    /// The one it has by itself.
    Host,
}

impl Fit {
    pub const ALL: [Fit; 3] = [Fit::Auto, Fit::Viewer, Fit::Host];

    /// As it is written on command lines and in files.
    pub fn name(self) -> &'static str {
        match self {
            Fit::Auto => "auto",
            Fit::Viewer => "viewer",
            Fit::Host => "host",
        }
    }
}

impl std::str::FromStr for Fit {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Fit::ALL.into_iter().find(|f| f.name() == s).ok_or_else(|| "use auto, viewer, or host".into())
    }
}

/// As [`Settings::bitrate_mbps`]: as much as the host allows, whatever the network does.
pub const NO_LIMIT: u32 = u32::MAX;

/// What the viewer asks for. The host may cap any of it, and it can change at any time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Highest frame rate; 0 means as fast as the host allows.
    pub fps: u32,
    /// Sharpness of moving pictures, 1 to 100.
    pub quality: u8,
    /// Bandwidth in megabits per second. With 0 the host finds out what the network can do, and stays below that.
    /// Anything else is taken as it is, up to the host's own limit; [`NO_LIMIT`] is that limit.
    pub bitrate_mbps: u32,
    /// Resend areas that stopped changing as exact pixels.
    pub exact: bool,
    pub audio: bool,
    pub mode: Mode,
    pub fit: Fit,
}

impl Default for Settings {
    fn default() -> Self {
        Self { fps: 60, quality: 75, bitrate_mbps: 0, exact: true, audio: true, mode: Mode::Speed, fit: Fit::Auto }
    }
}

/// One screen of the remote desktop and its place there, in pixels. The first screen is the main one, at 0, 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenMode {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// How large things are drawn, in percent. 0 leaves it to the desktop.
    pub scale: u32,
}

/// Puts the main screen at 0, 0 and makes sizes something every desktop and encoder can handle.
pub fn tidy_screens(screens: &mut Vec<ScreenMode>) {
    screens.truncate(MAX_SCREENS);
    let Some((x, y)) = screens.first().map(|s| (s.x, s.y)) else { return };
    for s in screens {
        (s.x, s.y) = (s.x.saturating_sub(x).clamp(-32768, 32767), s.y.saturating_sub(y).clamp(-32768, 32767));
        (s.width, s.height) = (s.width.clamp(320, 7680) & !1, s.height.clamp(200, 4320) & !1);
        s.scale = if s.scale == 0 { 0 } else { s.scale.clamp(100, 500) };
    }
}

/// Where these screens go on a desktop that counts in scaled pixels, given each one's real scale. Screens that touch
/// keep touching, and none overlap.
pub fn scaled_places(screens: &[ScreenMode], scales: &[f64]) -> Vec<(i32, i32)> {
    let size = |i: usize| {
        let by = |n: u32| (f64::from(n) / scales[i]).round() as i32;
        (by(screens[i].width), by(screens[i].height))
    };
    let mut places: Vec<Option<(i32, i32)>> = vec![None; screens.len()];
    let fits = |places: &[Option<(i32, i32)>], i: usize, (x, y): (i32, i32)| {
        let (w, h) = size(i);
        places.iter().enumerate().all(|(j, p)| {
            let (Some((px, py)), (pw, ph)) = (*p, size(j)) else { return true };
            x >= px + pw || px >= x + w || y >= py + ph || py >= y + h
        })
    };
    // Beside a screen it touches in the viewer's arrangement, moved along the edge as far as that screen is scaled.
    let beside = |i: usize, j: usize, (px, py): (i32, i32)| {
        let (a, b, (w, h), (pw, ph)) = (screens[i], screens[j], size(i), size(j));
        let along = |a: i32, b: i32, len: i32, other: i32| {
            (f64::from(a - b) / scales[j]).round().clamp(f64::from(1 - len), f64::from(other - 1)) as i32
        };
        let overlap = |a: i32, al: u32, b: i32, bl: u32| a < b + bl as i32 && b < a + al as i32;
        if overlap(a.y, a.height, b.y, b.height) {
            let y = py + along(a.y, b.y, h, ph);
            if a.x == b.x + b.width as i32 {
                return Some((px + pw, y));
            }
            if a.x + a.width as i32 == b.x {
                return Some((px - w, y));
            }
        }
        if overlap(a.x, a.width, b.x, b.width) {
            let x = px + along(a.x, b.x, w, pw);
            if a.y == b.y + b.height as i32 {
                return Some((x, py + ph));
            }
            if a.y + a.height as i32 == b.y {
                return Some((x, py - h));
            }
        }
        None
    };
    if let Some(first) = places.first_mut() {
        *first = Some((0, 0));
    }
    while let Some(free) = places.iter().position(|p| p.is_none()) {
        let found = (0..screens.len()).filter(|i| places[*i].is_none()).find_map(|i| {
            (0..screens.len()).find_map(|j| beside(i, j, places[j]?).filter(|p| fits(&places, i, *p)).map(|p| (i, p)))
        });
        let (i, place) = found.unwrap_or_else(|| {
            // Touches none, so it goes to the far right.
            let last = (0..screens.len()).filter_map(|j| places[j].map(|p| (p.0 + size(j).0, p.1))).max();
            (free, last.unwrap_or((0, 0)))
        });
        places[i] = Some(place);
    }
    let places: Vec<_> = places.into_iter().flatten().collect();
    let (left, top) = (places.iter().map(|p| p.0).min().unwrap_or(0), places.iter().map(|p| p.1).min().unwrap_or(0));
    places.into_iter().map(|(x, y)| (x - left, y - top)).collect()
}

/// How the viewer proves that it may connect.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auth {
    /// The secret part of a host's pairing key.
    Token([u8; 32]),
    /// An account on the host's system.
    Password { user: String, password: String },
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token(_) => f.write_str("Token(..)"),
            Self::Password { user, .. } => write!(f, "Password({user:?}, ..)"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientHello {
    pub version: u32,
    /// A virtual machine on the host, or empty for the host itself.
    pub machine: String,
    pub auth: Auth,
    pub codecs: Vec<Codec>,
    pub settings: Settings,
    /// Screens to start with; none keeps what the desktop has.
    pub screens: Vec<ScreenMode>,
}

impl ClientHello {
    pub fn new(auth: Auth) -> Self {
        Self { version: PROTOCOL_VERSION, machine: String::new(), auth, codecs: vec![Codec::H264], settings: Settings::default(), screens: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    /// The host's frame rate limit.
    pub max_fps: u32,
    pub codec: Codec,
    /// How many screens the desktop can have.
    pub max_screens: u32,
    /// The computer's name.
    pub host: String,
    /// The kind of desktop, for people to read.
    pub desktop: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectKind {
    /// Wrong user name, password or key. Another one may work.
    Login,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorImage {
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    /// Premultiplied BGRA, tightly packed.
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMsg {
    Welcome(StreamInfo),
    Rejected { kind: RejectKind, why: String },
    /// The login was right, but the desktop needs a moment to start. Another message follows.
    Wait(String),
    /// Connect again from the same local port. The user's own desktop answers there, with this key.
    Handoff { token: [u8; 32], fingerprint: [u8; 32] },
    /// `None` hides the cursor.
    Cursor(Option<CursorImage>),
    /// New text on the desktop's clipboard.
    Clipboard(String),
    /// Whether a program on the desktop records from the viewer's microphone right now. The client sends sound only
    /// meanwhile.
    Microphone(bool),
    /// Which devices this host can use. Comes first after the greeting.
    Accepts(Accepts),
    /// What makes this desktop slow or awkward, all of it. Can come at any time.
    Warnings(Vec<Warning>),
    /// Something for the person at the viewer to read once.
    Notice(String),
    /// A program on the desktop films with the viewer's camera, in this size. The client sends pictures only meanwhile.
    Camera(Option<CameraMode>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    /// For people to read.
    pub text: String,
    /// The command that changes it, for whoever looks after the host. Can be empty.
    pub fix: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepts {
    pub microphone: bool,
    pub printer: bool,
    pub usb: bool,
    /// Images on the clipboard.
    pub images: bool,
    /// Files on the clipboard.
    pub files: bool,
    /// Files that are dropped on the viewer.
    pub drops: bool,
    pub camera: bool,
}

/// A size in which a camera films.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// Most sizes that a viewer offers for its camera.
pub const MAX_CAMERA_MODES: usize = 8;
/// Largest picture of a camera, as a JPEG file.
pub const MAX_CAMERA_PICTURE: usize = 4 << 20;

impl CameraMode {
    /// Whether a camera can be like this. Also keeps a JPEG file of this size below [`MAX_CAMERA_PICTURE`].
    pub fn is_sane(&self) -> bool {
        (16..=1920).contains(&self.width) && (16..=1080).contains(&self.height) && (1..=60).contains(&self.fps)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMsg {
    /// Position across one screen, 0..=65535 on each axis.
    MouseMove { screen: u8, x: u16, y: u16 },
    MouseButton { button: MouseButton, pressed: bool },
    /// 120 units per wheel notch. Positive y scrolls down, positive x scrolls right.
    Wheel { dx: i32, dy: i32 },
    /// Linux evdev key code.
    Key { code: u16, pressed: bool },
    /// Release everything held, for example when the viewer loses focus.
    ReleaseAll,
    /// The frame has been decoded and handed to the display.
    Ack { screen: u8, seq: u64 },
    RequestKeyframe { screen: u8 },
    Settings(Settings),
    /// Ask for other sizes, or another number of screens. The pictures that follow say what it became.
    Screens(Vec<ScreenMode>),
    /// New text on the viewer's clipboard.
    Clipboard(String),
    /// The mouse moved by this much, wherever the pointer is: for games, which want movement and not a place.
    MouseMotion { dx: i32, dy: i32 },
    /// Which of its devices the viewer shares. Nothing until this comes.
    Offer(Offer),
    /// A finger on the viewer's touchscreen. Its number is below [`MAX_FINGERS`], and free again once it is lifted. The
    /// position is as for [`ClientMsg::MouseMove`]. Desktops without touch make a mouse of it.
    Touch { screen: u8, finger: u8, phase: TouchPhase, x: u16, y: u16 },
}

/// Most fingers at once.
pub const MAX_FINGERS: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
    /// It was no touch after all, such as a palm.
    Cancel,
}

/// Devices of the viewer's computer that the desktop may use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub microphone: bool,
    /// Takes [`PrintJob`]s.
    pub printer: bool,
    /// Takes images from the desktop's clipboard.
    pub images: bool,
    /// Takes files from the desktop's clipboard.
    pub files: bool,
    /// What its camera can do, the usual size first. Empty if it shares none.
    pub camera: Vec<CameraMode>,
}

/// The first message on every stream in both directions that either side opens after the login. The other side answers
/// with a `Result<(), String>` when it is done, or for USB devices once they are attached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Opening {
    /// From the server. A PDF file follows, up to the end of the stream.
    Print(PrintJob),
    /// From the client.
    Usb(UsbDevice),
    /// An image was copied. It follows as a PNG file, up to the end of the stream.
    Image,
    /// Files were copied, or dropped on the viewer. Their contents follow in the order of the list, without gaps.
    Files(Files),
    /// From the client, after [`ServerMsg::Camera`]. Pictures in this size follow, each a JPEG file behind its length as
    /// four bytes, the lowest first. The server answers every picture with one byte once it has it.
    Camera(CameraMode),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Files {
    /// Dropped files are kept in the user's downloads. Copied ones go on the clipboard. Only the client drops files.
    pub dropped: bool,
    pub list: Vec<File>,
}

/// A file, or a folder. Folders come before what is in them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Its name, after those of the folders it is in. Everything is relative to a place that the receiver picks.
    pub path: Vec<String>,
    /// `None` for folders.
    pub size: Option<u64>,
}

/// Largest image on the clipboard, as a PNG file.
pub const MAX_IMAGE: usize = 64 << 20;
/// Most that copied files may have together. They are sent before anybody pastes them.
pub const MAX_COPIED: u64 = 512 << 20;
/// Most files and folders at once.
pub const MAX_FILES: usize = 20_000;

/// A document to print on the client's side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintJob {
    pub title: String,
}

/// Largest document to print.
pub const MAX_DOCUMENT: usize = 512 << 20;

/// A USB device that the client has taken over from its own system. After a good answer, the stream carries USB/IP
/// requests and replies in both directions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbDevice {
    /// As the Linux kernel numbers them: 1 low, 2 full, 3 high, 5 super, 6 super plus.
    pub speed: u32,
    /// The bus number times 65536, plus the device number, both on the client's side.
    pub id: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameHeader {
    pub screen: u8,
    /// Counts up from 0 on each screen.
    pub seq: u64,
    pub keyframe: bool,
    /// Time from the desktop drawing the frame to the host starting to send it.
    pub host_us: u32,
    pub width: u32,
    pub height: u32,
    /// Areas to copy within the picture shown now, before anything else in this update is drawn. All of them read what was
    /// there before the first is written.
    pub moves: Vec<tiles::Move>,
    /// Bytes of video at the start of the body. After it come `stills_len` bytes of a still image, and compressed exact
    /// pixels for `tiles`.
    pub video_len: u32,
    /// Blocks this video frame changes, see [`tiles::pack_blocks`]. Others keep what they show now.
    pub changed: Vec<u8>,
    /// Bytes of a JPEG image with the blocks in `stills`, which are none of those in `changed`.
    pub stills_len: u32,
    /// Blocks to draw from the still image, as a list like `changed`. [`tiles::still_places`] tells where each one is.
    pub stills: Vec<u8>,
    pub tiles: Vec<tiles::Tile>,
}

/// Encodes a message with a little-endian u32 length in front.
pub fn encode<T: Serialize>(msg: &T) -> Result<Vec<u8>> {
    let mut out = postcard::to_extend(msg, vec![0u8; 4]).context("encode message")?;
    let len = out.len() - 4;
    ensure!(len <= MAX_MESSAGE, "message too large: {len}");
    out[..4].copy_from_slice(&(len as u32).to_le_bytes());
    Ok(out)
}

/// This program's protocol and release, for one that has another protocol.
pub fn about() -> String {
    format!("{PROTOCOL_VERSION} {RELEASE}")
}

/// Reads [`about`] from any version. More words may follow one day.
pub fn read_about(text: &str) -> Option<(u32, String)> {
    let mut words = text.split_whitespace();
    let (protocol, release) = (words.next()?.parse().ok()?, words.next()?);
    let plain = release.len() <= 40 && release.chars().all(|c| c.is_ascii_alphanumeric() || ".-+~".contains(c));
    plain.then(|| (protocol, release.to_string()))
}

/// The host and optional port in an address, with or without [`SCHEME`] in front.
pub fn strip_scheme(address: &str) -> &str {
    let a = address.trim();
    let rest = a.get(..SCHEME.len()).filter(|s| s.eq_ignore_ascii_case(SCHEME)).map_or(a, |_| &a[SCHEME.len()..]);
    rest.trim_end_matches('/')
}

/// Splits an address into the host and the virtual machine on it, which is empty if none is given.
pub fn split_machine(address: &str) -> (&str, &str) {
    strip_scheme(address).split_once('/').unwrap_or((strip_scheme(address), ""))
}

/// More zeros than all fields that are ever added to one message.
const MISSING: usize = 64;

/// Reads a message without its length. Fields that only the sender knows are ignored, and those that it does not know are
/// zero. Fails for messages that are new altogether.
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    postcard::from_bytes(body).or_else(|e| {
        ensure!(!body.is_empty(), e);
        postcard::from_bytes(&[body, &[0; MISSING]].concat()).context("malformed message")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_with_length_prefix() {
        let msg = ClientMsg::Wheel { dx: -120, dy: 240 };
        let bytes = encode(&msg).unwrap();
        let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(len, bytes.len() - 4);
        assert_eq!(decode::<ClientMsg>(&bytes[4..]).unwrap(), msg);
    }

    #[test]
    fn addresses_may_have_a_scheme() {
        for a in ["slip://box:1/", "SLIP://box:1", "box:1", " box:1 "] {
            assert_eq!(strip_scheme(a), "box:1");
        }
        assert_eq!(strip_scheme("é"), "é");
        assert_eq!(split_machine("slip://node:1/101/"), ("node:1", "101"));
        assert_eq!(split_machine("node/"), ("node", ""));
    }

    #[test]
    fn screens_are_made_sensible() {
        let s = |x, y, width, height, scale| ScreenMode { x, y, width, height, scale };
        let mut v = vec![s(-1920, 100, 1921, 1081, 0), s(0, 0, 10, 99999, 20)];
        tidy_screens(&mut v);
        assert_eq!(v, [s(0, 0, 1920, 1080, 0), s(1920, -100, 320, 4320, 100)]);
        let mut many = vec![s(0, 0, 800, 600, 0); 9];
        tidy_screens(&mut many);
        assert_eq!(many.len(), MAX_SCREENS);
    }

    #[test]
    fn passwords_stay_out_of_logs() {
        let a = Auth::Password { user: "ann".into(), password: "secret".into() };
        assert_eq!(format!("{a:?}"), "Password(\"ann\", ..)");
    }

    #[test]
    fn versions_are_told_and_read() {
        assert!(ALPN.ends_with(format!("/{PROTOCOL_VERSION}").as_bytes()));
        assert_eq!(read_about(&about()), Some((PROTOCOL_VERSION, RELEASE.into())));
        assert_eq!(read_about("12 3.4.5-rc1 and more"), Some((12, "3.4.5-rc1".into())));
        for junk in ["", "5", "x 1.0", "5 <b>"] {
            assert_eq!(read_about(junk), None);
        }
    }

    #[test]
    fn older_and_newer_messages_are_read() {
        let new = encode(&ServerMsg::Accepts(Accepts { microphone: true, images: true, camera: true, ..Default::default() })).unwrap();
        // From a host that knew no cameras, and from one that knows more than we do.
        let old = decode::<ServerMsg>(&new[4..new.len() - 1]).unwrap();
        assert_eq!(old, ServerMsg::Accepts(Accepts { microphone: true, images: true, ..Default::default() }));
        assert_eq!(encode(&decode::<ServerMsg>(&[&new[4..], &[1, 2, 3]].concat()).unwrap()).unwrap(), new);
        assert_eq!(decode::<ClientMsg>(&[11, 1, 0, 0, 0]).unwrap(), ClientMsg::Offer(Offer { microphone: true, ..Default::default() }));
        assert!(decode::<ServerMsg>(&[99, 1]).is_err());
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(decode::<ClientMsg>(&[0xff; 8]).is_err());
        assert!(decode::<ClientMsg>(&[]).is_err());
    }

    #[test]
    fn oversized_messages_are_refused() {
        let cursor = CursorImage { width: 1, height: 1, hot_x: 0, hot_y: 0, bgra: vec![0; MAX_MESSAGE + 1] };
        assert!(encode(&ServerMsg::Cursor(Some(cursor))).is_err());
    }
}
