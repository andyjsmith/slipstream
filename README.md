# <picture><source media="(prefers-color-scheme: dark)" srcset="brand/logo-on-dark.svg"><img alt="Slipstream" src="brand/logo.svg" height="72"></picture>

Slipstream is a remote desktop for Linux and Windows machines without a GPU, made for virtual machines and fast local
networks. Sixty frames a second at 1080p is the least it aims for. This is an alpha: it works, and it still changes.

**[Documentation](https://andyjsmith.github.io/slipstream/)** · [Quick start](https://andyjsmith.github.io/slipstream/start/quick-start/) · [Releases](https://github.com/andyjsmith/slipstream/releases)

- **Hosts**: Linux with nearly any desktop, on Wayland or X11; Windows 10 and 11; and
  [virtual machines on Proxmox](https://andyjsmith.github.io/slipstream/host/proxmox/) with nothing installed in them
- **Viewer** for Windows, Linux and macOS, decoding on the GPU where there is one
- **Video** is H.264, made on the CPU with x264. What stops moving is sent again as exact pixels. Sound is uncompressed
- Up to four screens that follow the viewer's window, a shared text clipboard, and connections that come back by themselves
- Everything goes over one UDP port (47800) with QUIC, always encrypted

## Install

| | Host | Viewer |
| --- | --- | --- |
| Windows | `slip-host-…-setup.exe` | `slip-viewer-…-setup.exe` |
| Debian, Ubuntu (tested on 26.04) | `slip-host_….deb` | `….AppImage` |
| Fedora (tested on 44) | `slip-host-….rpm` | `….AppImage` |
| macOS | | `….dmg`, not signed: allow it under Privacy & Security |
| Proxmox VE | `slip-proxmox_….deb`, see [its page](https://andyjsmith.github.io/slipstream/host/proxmox/) | |

The host installs a service that starts with the computer. Open the viewer, enter the computer's name, and log in with an
account of that computer. The [quick start](https://andyjsmith.github.io/slipstream/start/quick-start/) has the details.

## Speed

At 1080p on a VM with 4 CPUs and no GPU:

- Dragging a window, with the viewer set to 165 FPS: KDE 170 FPS, GNOME 161–168, XFCE 157.
- A full-page animation in Firefox, at 60 FPS: most Linux desktops 50–60, niri 37–39. [All of them](https://andyjsmith.github.io/slipstream/host/linux-desktops/#at-a-glance).

## Development

    scripts/dev.sh cargo build --release   # Linux programs, in a container
    scripts/demo.sh start                  # a Plasma desktop to try on one PC (Windows with WSL and Docker)
    scripts/demo.sh view                   # opens the viewer

[How it is put together](https://andyjsmith.github.io/slipstream/technical/architecture/), [the protocol](https://andyjsmith.github.io/slipstream/technical/protocol/),
[the library for other programs](https://andyjsmith.github.io/slipstream/technical/library/), [building](https://andyjsmith.github.io/slipstream/technical/building/) and
[what is missing](https://andyjsmith.github.io/slipstream/project/roadmap/) are in the documentation. Its source is in `docs/`.

## License

- The host is under [GPL-2.0-or-later](LICENSE-GPL), because it contains x264: `crates/host`, `crates/gnome-gl`,
  `crates/smithay-gl`, `driver` and `packaging/kwin-shaders`, which is adapted from KWin.
- Everything else is under the [MIT license](LICENSE-MIT): the protocol, the viewer, and the library for other programs.
- On Linux and macOS, the viewer and the library contain FFmpeg's H.264 decoder, which is under the LGPL 2.1 or later.
  `docker/ffmpeg.sh` gets its source and builds it, so that anyone can put in another one.
