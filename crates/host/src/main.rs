//! Slipstream host: shares a desktop with a viewer over the network.
// Much is for devices and ways to log in that macOS does not have here yet.
#![cfg_attr(target_os = "macos", allow(dead_code))]

#[cfg(target_os = "macos")]
mod agent_mac;
#[cfg(windows)]
mod clipboard_windows;
mod codec;
mod desktop;
mod devices;
mod login;
#[cfg(target_os = "linux")]
mod machines;
mod moves;
#[cfg_attr(windows, path = "native_windows.rs")]
#[cfg_attr(target_os = "macos", path = "native_mac.rs")]
mod native;
#[cfg(target_os = "linux")]
mod printer;
mod screen;
#[cfg(target_os = "linux")]
mod seat;
#[cfg_attr(windows, path = "service_windows.rs")]
#[cfg(not(target_os = "macos"))]
mod service;
mod share;
mod still;
mod transfers;
#[cfg_attr(windows, path = "usb_windows.rs")]
#[cfg_attr(target_os = "macos", path = "usb_mac.rs")]
mod usb;
mod usb_camera;
#[cfg(any(windows, test))]
mod usb_microphone;
mod usb_wire;
#[cfg(target_os = "linux")]
mod usbredir;
#[cfg(not(target_os = "macos"))]
use share::Sink;
use share::Sinks;

use clap::Parser;
use std::{net::IpAddr, path::PathBuf, process::ExitCode};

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
    /// Do not offer viewers' microphones to programs
    #[arg(long)]
    no_microphone: bool,
    /// Do not offer viewers' cameras to programs
    #[arg(long)]
    no_camera: bool,
    /// Do not offer viewers' printers to programs
    #[cfg(target_os = "linux")]
    #[arg(long)]
    no_printer: bool,
    /// Let viewers attach their USB devices to this computer. On Linux only for the service. On Windows it needs usbip-win2
    #[arg(long)]
    usb: bool,
    /// Do not let viewers attach their USB devices to virtual machines
    #[cfg(target_os = "linux")]
    #[arg(long)]
    no_usb: bool,
    /// Print this file, or the input for "-", at the viewer of the user given with --print-user. CUPS calls this
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, value_name = "FILE", requires = "print_user")]
    print_job: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true)]
    print_user: Option<String>,
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, default_value = "Document")]
    print_title: String,
    /// Where to encode video
    #[arg(long, value_enum, default_value_t = EncodeOn::Auto)]
    encoder: EncodeOn,
    /// Encoder threads; by default one less than the CPU count, at most 4
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=16))]
    threads: Option<u32>,
    /// Frames the viewer may be behind before new ones are held back
    #[arg(long, default_value_t = 4)]
    max_in_flight: u64,
    /// Where the host's certificate and pairing token are kept
    #[arg(long)]
    config_dir: Option<PathBuf>,
    /// Print the pairing key for the viewer and exit. With administrator rights, that of the service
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
    /// Leave the Mac's own display on for everybody to see, and do not lock it after the viewer left
    #[cfg(target_os = "macos")]
    #[arg(long)]
    keep_screen: bool,
    /// Started by launchd
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true)]
    agent: bool,
    /// Only tells whether macOS lets it record the screen
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true)]
    may_record: bool,
    /// When to use the computer's own monitors again and lock it, after the viewer left. Only for the service
    #[cfg(windows)]
    #[arg(long, value_enum, default_value_t = LocalMonitors::Auto)]
    local_monitors: LocalMonitors,
    /// Go on playing sound at the computer while its monitors are off for a viewer. Only for the service
    #[cfg(windows)]
    #[arg(long)]
    local_sound: bool,
    /// Run as the system's service, which lets users log in and gives each a desktop: the one open here, or a new one
    #[cfg(target_os = "linux")]
    #[arg(long)]
    service: bool,
    /// What to do when the user has a desktop open at the computer itself. Only for the service
    #[cfg(target_os = "linux")]
    #[arg(long, value_enum, default_value_t = LocalDesktop::Use)]
    local_desktop: LocalDesktop,
    /// Share the desktop of this login session, which was there before, and leave it locked
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, requires = "inner")]
    borrow: Option<String>,
    /// Make the screen of an X11 desktop visible again
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true)]
    show_screen: bool,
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
    /// Change the mouse and the agent's port of this virtual machine when the input says so
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, value_name = "SOCKET")]
    helper: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, value_delimiter = ',', requires = "helper")]
    port_ends: Vec<i32>,
    #[cfg(target_os = "linux")]
    #[arg(long, hide = true, requires = "helper")]
    usb_end: Option<i32>,
    /// Read and write the clipboard for the service's host
    #[cfg(windows)]
    #[arg(long, hide = true)]
    clipboard_helper: bool,
    /// Do not share the clipboard
    #[arg(long)]
    no_clipboard: bool,
    /// Do not exchange files, neither on the clipboard nor dropped on the viewer
    #[arg(long)]
    no_files: bool,
    /// Let viewers in only with the pairing key, not with an account of this computer
    #[arg(long)]
    no_login: bool,
    /// Log speed and bandwidth once a second
    #[arg(long)]
    stats: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum EncodeOn {
    /// On a graphics card if there is one that can, otherwise on the processor
    Auto,
    /// The same, also when the viewer wants to save bandwidth, where the processor needs less of it
    Gpu,
    /// On the processor, with x264
    Cpu,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum LocalDesktop {
    /// Take it over, and start a new one only if there is none
    Use,
    /// Always start a new one
    Ignore,
    /// Take it over, and never start a new one
    Only,
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum LocalMonitors {
    /// If there are any, which virtual machines do not have
    Auto,
    /// Always
    On,
    /// Never. They stay off while the host runs
    Off,
}

impl Args {
    /// The options that also apply to the hosts which the service starts.
    #[cfg(target_os = "linux")]
    fn passed_on(&self) -> Vec<String> {
        let mut all = vec![format!("--fps={}", self.fps), format!("--bitrate-mbps={}", self.bitrate_mbps), format!("--max-in-flight={}", self.max_in_flight)];
        all.extend(self.threads.map(|t| format!("--threads={t}")));
        all.extend(clap::ValueEnum::to_possible_value(&self.encoder).map(|e| format!("--encoder={}", e.get_name())));
        let flags = [(self.fixed_size, "--fixed-size"), (self.no_audio, "--no-audio"), (self.no_clipboard, "--no-clipboard"), (self.no_files, "--no-files"), (self.stats, "--stats"),
            (self.no_microphone, "--no-microphone"), (self.no_camera, "--no-camera"), (self.no_printer, "--no-printer"), (self.no_usb, "--no-usb")];
        all.extend(flags.iter().filter(|f| f.0).map(|f| f.1.to_string()));
        all
    }

    /// The login session whose desktop this shares without having started it.
    fn borrowed(&self) -> Option<&str> {
        #[cfg(target_os = "linux")]
        return self.borrow.as_deref();
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// Whether this shares a virtual machine rather than a desktop.
    fn is_machine(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.qemu.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Whether the service started this for a user's desktop or a virtual machine.
    fn is_served(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.inner.is_some();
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
    #[cfg(target_os = "macos")]
    let base = var("HOME").map(|h| h.join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    let base = var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")));
    Ok(base.ok_or_else(|| anyhow::anyhow!("no home directory: pass --config-dir"))?.join("slip-host"))
}

#[cfg(target_os = "linux")]
const SERVICE_DIR: &str = "/var/lib/slip-host";

/// Where the service keeps its identity, if this system has one.
fn service_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    return Some(SERVICE_DIR.into());
    #[cfg(windows)]
    return std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Slipstream"));
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

fn main() -> anyhow::Result<ExitCode> {
    let args = Args::parse();
    #[cfg(target_os = "linux")]
    if let (Some(file), Some(user)) = (&args.print_job, &args.print_user) {
        return Ok(printer::job(user, &args.print_title, file));
    }
    start(args).map(|()| ExitCode::SUCCESS)
}

fn start(args: Args) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        if args.clipboard_helper {
            return clipboard_windows::helper();
        }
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
    #[cfg(target_os = "macos")]
    if let Some(app) = agent_mac::opened_as_app() {
        return agent_mac::set_up(&app);
    }
    #[cfg(target_os = "macos")]
    if args.may_record {
        std::process::exit((!agent_mac::may_record()).into());
    }
    #[cfg(target_os = "macos")]
    if args.agent {
        agent_mac::wait_until_allowed()?;
    }
    #[cfg(target_os = "linux")]
    if let Some(control) = &args.helper {
        return desktop::qemu::helper(control, &args.port_ends, args.usb_end);
    }
    #[cfg(target_os = "linux")]
    if args.show_screen {
        return desktop::show_x11_screen();
    }
    #[cfg(target_os = "linux")]
    if let Some(path) = args.inner.clone() {
        if let Some(user) = &args.open_session {
            return match &args.borrow {
                Some(id) => service::borrow_session(user, id, &path, &args.passed_on()),
                None => service::open_session(user, &path, &args.passed_on()),
            };
        }
        let door = share::Door::Inner(service::inner_listener(&path)?);
        return tokio::runtime::Runtime::new()?.block_on(share::run(args, door));
    }
    #[cfg(target_os = "linux")]
    if args.service {
        let dir = args.config_dir.clone().unwrap_or(SERVICE_DIR.into());
        let id = slip_net::Identity::load_or_create(&dir)?;
        return tokio::runtime::Runtime::new()?.block_on(service::run(args, id));
    }
    // With an administrator's rights, the key is that of the service, which viewers see. Others cannot read it.
    let service = service_dir().filter(|_| args.show_key && args.config_dir.is_none());
    let readable = service.as_ref().is_some_and(|d| std::fs::File::open(d.join("host.key")).is_ok());
    if service.as_ref().is_some_and(|d| d.exists()) && !readable {
        eprintln!("This is the key of a host that you start yourself. For that of the service, run this as administrator (on Linux with sudo).");
    }
    let dir = service.filter(|_| readable).or_else(|| args.config_dir.clone()).map_or_else(config_dir, Ok)?;
    let id = slip_net::Identity::load_or_create(&dir)?;
    if args.show_key {
        // Grouped as the viewer shows it. Apart from the key, so that scripts get only that.
        let hex: Vec<_> = id.pairing_key().fingerprint.chunks(2).map(|b| format!("{:02x}{:02x}", b[0], b[1])).collect();
        eprintln!("Identity, as viewers show it:\n  {}\n  {}\nPairing key, which gives access and is secret:", hex[..8].join(" "), hex[8..].join(" "));
        println!("{}", id.pairing_key());
        return Ok(());
    }
    #[cfg(windows)]
    native::prepare();
    #[cfg(target_os = "macos")]
    {
        std::thread::Builder::new().name("host".into()).spawn(move || {
            let run = || tokio::runtime::Runtime::new()?.block_on(share::run(args, share::Door::Network(id)));
            let r = run();
            if let Err(e) = &r {
                eprintln!("Error: {e:#}");
            }
            std::process::exit(r.is_err().into())
        })?;
        desktop::mac::events()
    }
    #[cfg(not(target_os = "macos"))]
    tokio::runtime::Runtime::new()?.block_on(share::run(args, share::Door::Network(id)))
}
