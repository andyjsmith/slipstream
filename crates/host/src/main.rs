//! Slipstream host: shares a desktop with a viewer over the network.

mod codec;
mod desktop;
mod login;
#[cfg(target_os = "linux")]
mod machines;
#[cfg_attr(windows, path = "native_windows.rs")]
mod native;
mod screen;
#[cfg_attr(windows, path = "service_windows.rs")]
mod service;
mod share;
use share::{Sink, Sinks};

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
    /// Install the service, which starts the host with Windows. All further options are for that host
    #[cfg(windows)]
    #[arg(long)]
    install_service: bool,
    /// Stop and remove the service
    #[cfg(windows)]
    #[arg(long)]
    remove_service: bool,
    #[cfg(windows)]
    #[arg(long, hide = true)]
    service: bool,
    /// Started by the service
    #[cfg(windows)]
    #[arg(long, hide = true)]
    at_screen: bool,
    /// Run as the system's service, which lets users log in and gives each a desktop of their own
    #[cfg(target_os = "linux")]
    #[arg(long)]
    service: bool,
    /// Serve only viewers that the system's service passes on through this socket
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true)]
    inner: Option<PathBuf>,
    /// Open a session for this user, whose password is read from the input
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, requires = "inner")]
    open_session: Option<String>,
    /// Share a virtual machine instead of this computer's desktop: the control socket of a QEMU with a D-Bus display
    #[cfg(target_os = "linux")]
    #[arg(long, value_name = "SOCKET", conflicts_with = "service")]
    qemu: Option<PathBuf>,
    /// Change the mouse of this virtual machine when the input says so
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, value_name = "SOCKET")]
    game_mouse: Option<PathBuf>,
    /// Do not share the clipboard
    #[arg(long)]
    no_clipboard: bool,
    /// Let viewers in only with the pairing key, not with an account of this computer
    #[arg(long)]
    no_login: bool,
    /// Log speed and bandwidth once a second
    #[arg(long)]
    stats: bool,
}

impl Args {
    /// Whether this shares a virtual machine rather than a desktop.
    fn is_machine(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.qemu.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Whether the service started this for a virtual machine, and would do so again.
    fn is_served_machine(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.qemu.is_some() && self.inner.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }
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
        if args.remove_service {
            return service::remove();
        }
        if args.install_service {
            return service::install(&std::env::args().skip(1).filter(|a| a != "--install-service").collect::<Vec<_>>());
        }
        if args.service {
            return service::run();
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(control) = &args.game_mouse {
        return desktop::qemu::game_mouse(control);
    }
    #[cfg(target_os = "linux")]
    if let Some(path) = args.inner.clone() {
        if let Some(user) = &args.open_session {
            return service::open_session(user, &path);
        }
        let door = share::Door::Inner(service::inner_listener(&path)?);
        return tokio::runtime::Runtime::new()?.block_on(share::run(args, door));
    }
    #[cfg(target_os = "linux")]
    if args.service {
        let dir = args.config_dir.clone().unwrap_or("/var/lib/slipstream".into());
        let id = slip_net::Identity::load_or_create(&dir)?;
        return tokio::runtime::Runtime::new()?.block_on(service::run(args, id));
    }
    let dir = args.config_dir.clone().map_or_else(config_dir, Ok)?;
    let id = slip_net::Identity::load_or_create(&dir)?;
    if args.show_key {
        println!("{}", id.pairing_key());
        return Ok(());
    }
    #[cfg(windows)]
    native::prepare();
    tokio::runtime::Runtime::new()?.block_on(share::run(args, share::Door::Network(id)))
}
