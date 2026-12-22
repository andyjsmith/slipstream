# Slipstream

Slipstream is an early, working remote desktop for Linux VMs without a GPU. The host runs a desktop of its own (KDE or
GNOME on Wayland, XFCE or MATE on X11); the viewer runs on Windows. Video is H.264 (x264 on the CPU) over
QUIC, areas that stop moving are resent as exact pixels, and sound is uncompressed.

## Try it on one PC (Windows with WSL and Docker)

    scripts/demo.sh start     # Plasma desktop in a container; the first run builds the images
    scripts/demo.sh view      # opens the Windows viewer (needs Rust for Windows to build it once)
    scripts/demo.sh stop

- The desktop user `u` has no password; `sudo` works without one. Installed programs last until the next `start`.
- `SLIP_CPUS=0-3 scripts/demo.sh start` limits the desktop to four CPUs, like a small VM.

## The viewer

- The menus set frame rate, quality, bandwidth limit, sound and automatic resizing. They apply at once and are
  remembered in `%APPDATA%\slip-viewer\settings.txt`. `slip-viewer --help` lists the same as options.
- Ctrl+Alt+Enter switches full screen and Ctrl+Alt+M opens the menu there. In full screen the Windows key and
  Alt+Tab go to the remote desktop.
- The title bar shows frame rate, bandwidth and timing. A still desktop sends nothing, so 0 FPS is normal then.
- It decodes on the GPU, or on the CPU where there is none, for example inside a VM.

## Run it on a Linux machine

Build with the packages listed in `docker/dev.Dockerfile`, then start a desktop:

    cargo build --release -p slip-host
    SLIP_HOST_BIN=$PWD/target/release/slip-host scripts/session.sh --desktop kde    # or gnome, xfce, mate
    target/release/slip-host --show-key     # give this key to the viewer

`slip-viewer.exe slip://HOST --key KEY` connects, on UDP port 47800. Anyone with the key controls the desktop, so keep it
private. A binary built on Fedora 44 also runs on Ubuntu 26.04.

- The host only sets upper limits: `--fps` (240) and `--bitrate-mbps` (500). Viewers choose within them.
- `loginctl enable-linger` keeps the user's services running with nobody logged in. The desktop then is the
  user's normal session, and snaps such as Ubuntu's Firefox work in it. If the user already has a desktop open,
  or for KDE on a graphics card without 3D, it runs apart from those services and snaps do not start.
- KDE needs access to the graphics device. `session.sh` says which group to join if that is missing.
- XFCE and MATE need Xvfb and xauth.

## Share a Windows PC

Run `slip-host-…-setup.exe` on Windows 10 or 11 (tested on 11). It installs a service that starts with Windows, and the
virtual display. Then connect and log in with a Windows account:

- Administrators always get in. Others only while nobody else is logged in; they are cut off once somebody is.
- The lock screen, the login screen and admin prompts are shown and can be used.
- The desktop follows the viewer's window, on up to four screens. Real monitors stay off while the service runs, and come
  back when it stops.
- The log is `C:\ProgramData\Slipstream\host.log`. `slip-host.exe --show-key --config-dir C:\ProgramData\Slipstream`, run as
  administrator, shows a pairing key that works instead of an account.
- The installer adds a certificate to those Windows trusts, because it has to accept our display driver. Each build makes
  its own and throws the private key away. Leave out "Virtual display" to avoid that. The host then shares the main screen
  in the sizes Windows offers, and a VM's emulated graphics card can limit it to 15-37 FPS.

To build it: `scripts/host-windows.sh` makes the host from Linux or WSL with Docker, `driver/build.ps1 -Out dist/display`
makes the driver on Windows with Visual Studio's C++ tools, and `packaging/windows.sh` the installers, with NSIS.

## Layout

| Path | What it is |
| --- | --- |
| `crates/proto` | Messages shared by both sides |
| `crates/net` | QUIC transport, pairing key, frame ordering |
| `crates/host` | Linux host: one backend per kind of desktop, capture, x264, exact pixels, sound |
| `driver` | Virtual display driver for the Windows host |
| `crates/viewer` | Windows viewer: Media Foundation decoding, Direct3D 11 display |
| `crates/probe` | Headless test client that measures frame pacing |
| `scripts/bench.sh` | End-to-end test of typing and window dragging |
| `docs/research-notes.md` | Background and decisions |

## Not there yet

See [docs/roadmap.md](docs/roadmap.md) for what is missing and what comes next.

The host links x264, which makes it GPL-2.0-or-later.
