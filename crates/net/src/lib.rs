//! QUIC transport, host identity and pairing.

mod client;
mod framing;
mod identity;
mod server;
mod speed;
pub mod transfer;

pub use client::{Client, Dialed, FrameReceiver, OtherVersion, Refused, WrongHost};
pub use framing::{read_known, read_msg, write_msg};
pub use identity::{unhex, Identity, PairingKey};
pub use quinn;
pub use speed::{link, Link};
pub use server::{open_stream, greet, listen, listen_on, renew, send_frame, Accepted, Knock};

use std::{sync::Arc, time::Duration};

/// Why a connection was closed on purpose.
pub mod close {
    pub const DONE: u32 = 0;
    pub const REJECTED: u32 = 1;
    /// Another viewer took over.
    pub const REPLACED: u32 = 2;
    pub const ERROR: u32 = 3;
    /// Someone ended the sharing on the desktop itself.
    pub const STOPPED: u32 = 4;
    /// The viewer may not see this desktop any longer; the reason says why.
    pub const NOT_ALLOWED: u32 = 5;
    /// The two sides have no version in common; the reason is the host's, see [`slip_proto::about`].
    pub const VERSION: u32 = 6;
}

/// A decoded frame envelope as it arrived from the host.
pub struct Frame {
    pub header: slip_proto::FrameHeader,
    pub data: Vec<u8>,
}

/// `ring` builds everywhere without extra tools. It has no post-quantum key exchange, which rustls
/// flags as deprecated; that is an acceptable trade for a LAN protocol, and this is the one place to change it.
#[allow(deprecated)]
fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(Duration::from_secs(1)));
    t.max_idle_timeout(Some(Duration::from_secs(5).try_into().expect("valid timeout")));
    // Sound that has waited longer than this is too late to play.
    t.datagram_send_buffer_size(16 << 10);
    t.datagram_receive_buffer_size(Some(256 << 10));
    t.max_concurrent_uni_streams(256u32.into());
    // One for the greeting, the others for devices and files.
    t.max_concurrent_bidi_streams(17u32.into());
    // Frames come in bursts. Large windows keep flow control from splitting a frame over round trips.
    t.stream_receive_window((16u32 << 20).into());
    t.receive_window((64u32 << 20).into());
    t.send_window(64 << 20);
    t.initial_rtt(Duration::from_millis(5));
    // The VirtIO network driver for Windows leaves the length out of bundled packets. Linux then drops them, if it is the
    // computer the virtual machine runs on.
    t.enable_segmentation_offload(!cfg!(windows));
    // The last packet of a frame has none behind it that would show that it is lost. The sender then waits for as long as
    // the other side may take to confirm a packet, which is 25 ms if nothing else is agreed on.
    let mut acks = quinn::AckFrequencyConfig::default();
    acks.max_ack_delay(Some(Duration::from_millis(2)));
    t.ack_frequency_config(Some(acks));
    let mut cc = quinn::congestion::CubicConfig::default();
    cc.initial_window(1 << 20);
    t.congestion_controller_factory(Arc::new(speed::MeasuredConfig(Arc::new(cc))));
    Arc::new(t)
}

/// Whether the two sides have no version in common, and only met to say so.
fn only_versions(conn: &quinn::Connection) -> bool {
    let data = conn.handshake_data().and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok());
    data.and_then(|d| d.protocol).is_some_and(|p| p == slip_proto::ALPN_VERSION)
}

#[cfg(test)]
mod tests;
