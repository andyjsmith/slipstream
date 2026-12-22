//! Everything a program needs to show a Slipstream desktop, apart from the window itself: connecting and
//! logging in ([`link`]), decoding ([`decoder`], or [`canvas`] for ready pictures) and sound ([`sound`]).

pub mod canvas;
#[cfg_attr(windows, path = "decoder_windows.rs")]
pub mod decoder;
pub mod files;
pub mod hosts;
mod jitter;
pub mod link;
#[cfg_attr(windows, path = "play_windows.rs")]
mod play;
pub mod sound;
