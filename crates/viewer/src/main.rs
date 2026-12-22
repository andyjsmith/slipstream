//! Slipstream viewer: shows a remote desktop.

#[cfg(windows)]
mod app;
#[cfg_attr(not(windows), allow(dead_code))]
mod jitter;
#[cfg_attr(not(windows), allow(dead_code))]
mod layout;
#[cfg_attr(not(windows), allow(dead_code))]
mod prefs;
#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod video;
#[cfg(windows)]
mod window;

use anyhow::{Context, Result};
use clap::Parser;
use std::{net::SocketAddr, path::PathBuf};

#[derive(Parser)]
#[command(version, about, after_help = "Settings given here are changes to the remembered ones. The menu changes them at any time.")]
pub struct Args {
    /// Host to connect to: slip://myserver, or just a name or address, with an optional :port
    host: String,
    /// Pairing key printed by "slip-host --show-key"
    #[arg(long, env = "SLIP_KEY", hide_env_values = true)]
    key: slip_net::PairingKey,
    /// Frames per second, up to what the host allows; 0 takes the host's limit
    #[arg(long)]
    fps: Option<u32>,
    /// Picture quality while things move, from 1 to 100
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,
    /// Most bandwidth to use, in megabits per second; 0 takes the host's limit
    #[arg(long)]
    bitrate_mbps: Option<u32>,
    /// Play the host's sound
    #[arg(long)]
    sound: Option<bool>,
    /// Resize the remote desktop along with the window
    #[arg(long)]
    auto_resize: Option<bool>,
    /// Start in full screen. Ctrl+Alt+Enter switches at any time, Ctrl+Alt+M opens the menu
    #[arg(long)]
    fullscreen: bool,
    /// Print speed and timing once a second
    #[arg(long)]
    stats: bool,
    /// Save the picture decoded after three seconds as raw BGRA, for testing
    #[arg(long, hide = true)]
    snapshot: Option<PathBuf>,
    /// Decode and draw on the CPU, for testing
    #[arg(long, hide = true)]
    no_gpu: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
async fn resolve(host: &str) -> Result<SocketAddr> {
    let host = slip_proto::strip_scheme(host);
    let found = match tokio::net::lookup_host(host).await {
        Ok(a) => Ok(a.collect::<Vec<_>>()),
        Err(_) => tokio::net::lookup_host((host, slip_proto::DEFAULT_PORT)).await.map(|a| a.collect()),
    };
    found.with_context(|| format!("cannot find {host}"))?.first().copied().with_context(|| format!("no address for {host}"))
}

fn main() -> Result<()> {
    let args = Args::parse();
    #[cfg(windows)]
    return app::run(args);
    #[cfg(not(windows))]
    {
        let _ = args;
        anyhow::bail!("the viewer runs on Windows only for now")
    }
}
