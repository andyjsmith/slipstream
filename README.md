# Slipstream

Slipstream is a remote desktop for Linux and Windows machines without a GPU, made for virtual machines and fast local
networks. Sixty frames a second at 1080p is the least it aims for. It is young: it works, and it still changes.

- **Hosts**: Linux with nearly any desktop, on Wayland or X11; Windows 10 and 11; and
  [virtual machines on Proxmox](docs/proxmox.md) with nothing installed in them
- **Viewer** for Windows, Linux and macOS, decoding on the GPU where there is one
- **Video** is H.264, made on the CPU with x264. What stops moving is sent again as exact pixels. Sound is uncompressed
- Up to four screens that follow the viewer's window, a shared text clipboard, and connections that come back by themselves
- Everything goes over one UDP port (47800) with QUIC, always encrypted

## Install

Take the files from [Releases](https://github.com/andyjsmith/slipstream/releases), or from the last run under Actions while
there is no release.

| | Host | Viewer |
| --- | --- | --- |
| Windows | `slip-host-…-setup.exe` | `slip-viewer-…-setup.exe` |
| Debian, Ubuntu (tested on 26.04) | `slip-host_….deb` | `….AppImage` |
| Fedora (tested on 44) | `slip-host-….rpm` | `….AppImage` |
| macOS | | `….dmg`, not signed: allow it under Privacy & Security |
| Proxmox VE | `slip-proxmox_….deb`, see [its page](docs/proxmox.md) | |

The host installs a service that starts with the computer. Open the viewer, enter the computer's name, and log in with an
account of that computer. The first time it shows the host's identity; `slip-host --show-key` on the host prints a key that
ends with the same digits. Host and viewer need not have the same version, only the same protocol;
if they do not, the viewer says which of the two to update.

## The viewer

- The bandwidth follows what the network can do. A fixed limit, or none at all, can be set instead.
- Its toolbar sets frame rate, quality, bandwidth, sound and automatic resizing. They apply at once and are remembered.
- Ctrl+Alt+Enter switches full screen, on one display or several; the settings show a map to choose them from. A bar slides in at the top there.
- On Windows, the Windows key goes to the remote desktop while the viewer has the focus, and in full screen Alt+Tab does too.
- Games get the mouse: when a program hides the pointer, a click locks the mouse until the pointer shows again.
  Ctrl+Alt+G locks and frees it at any time, and a setting turns the automatic part off.
- A still desktop sends nothing, so 0 FPS is normal then.
- `slip-viewer --help` lists options for starting it from other programs, and `slip://` links open it.

## Linux hosts

Whoever is logged in at the computer itself gets that desktop, with everything that is open in it. Anyone else gets a
desktop of their own, without a monitor, which keeps running when the viewer leaves.

A desktop taken over from the computer:

- It is unlocked for the viewer, and locked again 15 seconds after the viewer leaves, before it shows on the computer.
- Meanwhile the computer's screens are dark and its keyboards and mice do nothing. Ctrl+Alt+Del there takes it back, locked.
- This works with GNOME and KDE on Wayland and with X11 desktops, which need a screen lock that is running. Others get a
  desktop of their own as before. On X11 the size is one of those the monitor has, and a virtual machine's own console
  still shows the desktop. KDE may need one login after the host was installed.
- `SLIP_OPTIONS=--local-desktop=ignore` in `/etc/default/slip-host` always starts a new desktop, and `only` never does.

More about Linux hosts:

- GNOME, KDE, XFCE, MATE, Cinnamon, Budgie, LXDE, LXQt, COSMIC, Sway, labwc and niri have been tested. The host takes the
  user's usual desktop. `/etc/slip-host/desktop` or `~/.config/slip-host/desktop` with a name such as `kde` chooses another.
- GNOME and KDE need Wayland's usual parts (PipeWire, the portal), the rest Xvfb and xauth. The packages ask for these.
- Without the service, `slip-session --desktop kde` starts one desktop by hand, for the current user.
- The host only sets upper limits: `--fps` (240) and `--bitrate-mbps` (500), also in `SLIP_OPTIONS`. Viewers choose within them.

Speed at 1080p on a VM with 4 CPUs and no GPU:

- Dragging a file manager's window, with the viewer set to 165 FPS: GNOME 161–168 FPS, KDE 170, XFCE 157. On an older virtual
  CPU (Ubuntu 26.04) KDE reaches 136.
- A full-page animation in Firefox: XFCE, MATE, Sway and Budgie 59–60 FPS, labwc 56, COSMIC 54–55, Cinnamon 50–54, niri 37–39.
  With the Firefox of Fedora 44, GNOME reaches 55 and KDE 51 ([why](docs/roadmap.md#slower-than-it-should-be)).

## Windows hosts

The installer adds a service and a virtual display. Log in with a Windows account:

- Administrators always get in. Others only while nobody else is logged in; they are cut off once somebody is.
- The lock screen, the login screen and admin prompts are shown and can be used.
- The desktop follows the viewer's window, on up to four screens. Real monitors stay off while the service runs, and come
  back when it stops.
- The log is `C:\ProgramData\Slipstream\host.log`. `slip-host.exe --show-key --config-dir C:\ProgramData\Slipstream`, run as
  administrator, shows a pairing key that works instead of an account.
- The installer adds a certificate to those Windows trusts, because it has to accept our display driver. Each build makes
  its own and throws the private key away. Leave out "Virtual display" to avoid that. The host then shares the main screen
  in the sizes Windows offers, and a VM's emulated graphics card can limit it to 15-37 FPS.

To build it: `scripts/windows.sh` makes the programs from Linux or WSL with Docker, `driver/build.ps1 -Out dist/display`
makes the driver on Windows with Visual Studio's C++ tools, and `packaging/windows.sh` the installers, with NSIS.

## Try it on one PC (Windows with WSL and Docker)

    scripts/demo.sh start     # Plasma desktop in a container; the first run builds the images
    scripts/demo.sh view      # opens the Windows viewer (needs Rust for Windows to build it once)
    scripts/demo.sh stop

- The desktop user `u` has no password; `sudo` works without one. Installed programs last until the next `start`.
- `SLIP_CPUS=0-3 scripts/demo.sh start` limits the desktop to four CPUs, like a small VM.

## Building

`scripts/dev.sh cargo build --release` builds the Linux programs in a container, which has everything they need.
`docker/dev.Dockerfile` lists the packages for doing it without one. `packaging/` has a script for each kind of package.

| Path | What it is |
| --- | --- |
| `crates/proto`, `crates/net` | The messages, and QUIC with recognizing hosts and logging in. See [the protocol](docs/protocol.md) |
| `crates/host` | The host: one backend per kind of desktop, capture, x264, exact pixels, sound, the services |
| `crates/client` | What every client needs: reconnecting, decoding, sound |
| `crates/viewer` | The viewer |
| `crates/capi` | [The library for other programs](docs/library.md), with a C interface |
| `crates/gnome-gl`, `crates/smithay-gl` | Make GNOME and Cinnamon, and COSMIC and niri, faster without a GPU |
| `crates/clipboard`, `crates/probe` | Windows and X11 clipboard; a test client that measures |
| `driver` | Virtual display driver for the Windows host |

[docs/roadmap.md](docs/roadmap.md) says what is missing.

## License

- The host is under [GPL-2.0-or-later](LICENSE-GPL), because it contains x264: `crates/host`, `crates/gnome-gl`,
  `crates/smithay-gl`, `driver` and `packaging/kwin-shaders`, which is adapted from KWin.
- Everything else is under the [MIT license](LICENSE-MIT): the protocol, the viewer, and the library for other programs.
- On Linux and macOS, the viewer and the library contain FFmpeg's H.264 decoder, which is under the LGPL 2.1 or later.
  `docker/ffmpeg.sh` gets its source and builds it, so that anyone can put in another one.
