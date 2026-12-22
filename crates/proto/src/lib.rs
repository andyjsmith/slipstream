//! Wire messages shared by the host and every client.
//!
//! Stream layout on one QUIC connection:
//! - one bidirectional control stream opened by the client: [`ClientHello`], then [`ServerMsg`]s back
//! - unidirectional client streams carrying [`ClientMsg`]s (input and feedback travel separately)
//! - one unidirectional server stream per picture update: [`FrameHeader`], video bytes, exact pixels
//! - datagrams from the server carry sound, see [`audio`]

use anyhow::{ensure, Context, Result};
pub mod audio;
pub mod keys;
pub mod tiles;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 3;
pub const ALPN: &[u8] = b"slip/2";
/// Addresses may be written as slip://host or slip://host:port.
pub const SCHEME: &str = "slip://";
pub const DEFAULT_PORT: u16 = 47800;
/// Largest control message. Cursor images are the biggest thing sent this way.
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
}

/// What the viewer asks for. The host may cap any of it, and it can change at any time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Highest frame rate; 0 means as fast as the host allows.
    pub fps: u32,
    /// Sharpness of moving pictures, 1 to 100.
    pub quality: u8,
    /// Highest bandwidth in megabits per second; 0 means the host's own limit.
    pub bitrate_mbps: u32,
    /// Resend areas that stopped changing as exact pixels.
    pub exact: bool,
    pub audio: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { fps: 60, quality: 75, bitrate_mbps: 0, exact: true, audio: true }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ClientHello {
    pub version: u32,
    pub token: [u8; 32],
    pub codecs: Vec<Codec>,
    pub settings: Settings,
    /// Desktop size to start with; `None` keeps the current one.
    pub size: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub width: u32,
    pub height: u32,
    /// The host's frame rate limit.
    pub max_fps: u32,
    pub codec: Codec,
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
    Rejected(String),
    /// `None` hides the cursor.
    Cursor(Option<CursorImage>),
    /// New text on the desktop's clipboard.
    Clipboard(String),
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
    /// Position across the desktop, 0..=65535 on each axis.
    MouseMove { x: u16, y: u16 },
    MouseButton { button: MouseButton, pressed: bool },
    /// 120 units per wheel notch. Positive y scrolls down, positive x scrolls right.
    Wheel { dx: i32, dy: i32 },
    /// Linux evdev key code.
    Key { code: u16, pressed: bool },
    /// Release everything held, for example when the viewer loses focus.
    ReleaseAll,
    /// The frame has been decoded and handed to the display.
    Ack { seq: u64 },
    RequestKeyframe,
    Settings(Settings),
    /// Ask for another desktop size. The pictures that follow say what it became.
    Resize { width: u32, height: u32 },
    /// New text on the viewer's clipboard.
    Clipboard(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameHeader {
    pub seq: u64,
    pub keyframe: bool,
    /// Time from the desktop drawing the frame to the host starting to send it.
    pub host_us: u32,
    pub width: u32,
    pub height: u32,
    /// Bytes of video at the start of the body. The rest is compressed exact pixels for `tiles`.
    pub video_len: u32,
    /// Blocks this video frame changes, see [`tiles::pack_blocks`]. Others keep what they show now.
    pub changed: Vec<u8>,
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

/// The host and optional port in an address, with or without [`SCHEME`] in front.
pub fn strip_scheme(address: &str) -> &str {
    let a = address.trim();
    let rest = a.get(..SCHEME.len()).filter(|s| s.eq_ignore_ascii_case(SCHEME)).map_or(a, |_| &a[SCHEME.len()..]);
    rest.trim_end_matches('/')
}

pub fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    postcard::from_bytes(body).context("malformed message")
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
