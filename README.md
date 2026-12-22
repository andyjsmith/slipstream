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

## Share a Windows PC (prototype)

    scripts/host-windows.sh          # builds dist/slip-host.exe from Linux or WSL, needs Docker

Copy it to Windows 10 or 11 (tested on 11), then in a terminal there:

    slip-host.exe --show-key         # the key for the viewer
    slip-host.exe                    # shares the main screen; allow it in the firewall when asked

For a screen of any size and full speed in a VM, also install the virtual display, in a terminal run as administrator:

    slip-host.exe --install-display display     # the folder scripts/get-virtual-display.sh put in dist/

- With it, the desktop follows the viewer's window, and real monitors stay off while the host runs. They come back when it
  stops, at the latest after a restart. `--remove-display` removes it. The host needs administrator rights to offer sizes
  that are not on the driver's list.
- Without it, the host shares the main screen and picks the closest size on offer. The emulated graphics card of a VM can
  then limit it to 15-37 FPS.
- Admin prompts, the lock screen and Ctrl+Alt+Del are out of reach unless it runs as the system account (untested).
- The driver is the [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) (MIT licence).

## Layout

| Path | What it is |
| --- | --- |
| `crates/proto` | Messages shared by both sides |
| `crates/net` | QUIC transport, pairing key, frame ordering |
| `crates/host` | Linux host: one backend per kind of desktop, capture, x264, exact pixels, sound |
| `crates/viewer` | Windows viewer: Media Foundation decoding, Direct3D 11 display |
| `crates/probe` | Headless test client that measures frame pacing |
| `scripts/bench.sh` | End-to-end test of typing and window dragging |
| `docs/research-notes.md` | Background and decisions |

## Not there yet

See [docs/roadmap.md](docs/roadmap.md) for what is missing and what comes next.

The host links x264, which makes it GPL-2.0-or-later.
