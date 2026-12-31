//! Everything a program needs to show a Slipstream desktop, apart from the window itself: connecting and
//! logging in ([`link`]), decoding ([`decoder`], or [`screen`] for ready pictures) and sound ([`sound`]).

pub mod camera;
pub mod canvas;
#[cfg_attr(windows, path = "decoder_windows.rs")]
pub mod decoder;
pub mod files;
pub mod hosts;
pub mod link;
pub mod microphone;
#[cfg_attr(windows, path = "play_windows.rs")]
mod play;
pub mod print;
#[cfg_attr(windows, path = "record_windows.rs")]
mod record;
pub mod screen;
pub mod sound;
pub mod stills;
pub mod transfers;
pub mod usb;
