//! Slipstream host: shares a desktop with a viewer over the network.

mod codec;
mod desktop;
#[cfg_attr(windows, path = "native_windows.rs")]
mod native;
mod screen;
mod share;
use share::Sink;

use clap::Parser;
use std::{net::IpAddr, path::PathBuf};

#[derive(Parser)]
#[command(version, about)]
pub struct Args {
    /// Address to listen on
    #[arg(long, default_value = "0.0.0.0")]
    bind: IpAddr,
    #[arg(long, default_value_t = slip_proto::DEFAULT_PORT)]
    port: u16,
    /// Highest frame rate any viewer may ask for
    #[arg(long, default_value_t = 240, value_parser = clap::value_parser!(u32).range(1..=240))]
    fps: u32,
    /// Highest bandwidth in megabits per second any viewer may ask for
    #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(u32).range(1..=2000))]
    bitrate_mbps: u32,
    /// Keep the desktop's size, whatever the viewer asks for
    #[arg(long)]
    fixed_size: bool,
    /// Do not offer a sound output
    #[arg(long)]
    no_audio: bool,
    /// Encoder threads; by default one less than the CPU count, at most 4
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=16))]
    threads: Option<u32>,
    /// Frames the viewer may be behind before new ones are held back
    #[arg(long, default_value_t = 4)]
    max_in_flight: u64,
    /// Where the host's certificate and pairing token are kept
    #[arg(long)]
    config_dir: Option<PathBuf>,
    /// Print the pairing key for the viewer and exit
    #[arg(long)]
    show_key: bool,
    /// Install the virtual display from this folder and exit. Needs administrator rights
    #[cfg(windows)]
    #[arg(long, value_name = "FOLDER")]
    install_display: Option<PathBuf>,
    /// Remove the virtual display and exit
    #[cfg(windows)]
    #[arg(long)]
    remove_display: bool,
    /// Do not share the clipboard
    #[arg(long)]
    no_clipboard: bool,
    /// Log speed and bandwidth once a second
    #[arg(long)]
    stats: bool,
}

fn config_dir() -> anyhow::Result<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|d| !d.is_empty()).map(PathBuf::from);
    #[cfg(windows)]
    let base = var("APPDATA");
    #[cfg(not(windows))]
    let base = var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")));
    Ok(base.ok_or_else(|| anyhow::anyhow!("no home directory: pass --config-dir"))?.join("slip-host"))
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    #[cfg(windows)]
    {
        use desktop::virtual_display;
        if let Some(dir) = &args.install_display {
            return virtual_display::install(dir);
        }
        if args.remove_display {
            return virtual_display::remove();
        }
    }
    let dir = args.config_dir.clone().map_or_else(config_dir, Ok)?;
    let id = slip_net::Identity::load_or_create(&dir)?;
    if args.show_key {
        println!("{}", id.pairing_key());
        return Ok(());
    }
    #[cfg(windows)]
    native::prepare();
    tokio::runtime::Runtime::new()?.block_on(share::run(args, id))
}
