# <picture><source media="(prefers-color-scheme: dark)" srcset="brand/logo-on-dark.svg"><img alt="Slipstream" src="brand/logo.svg" height="72"></picture>

Slipstream is an open-source remote desktop for Linux and Windows. It is designed for virtual machines and local networks,
and targets at least 60 FPS at 1080p using only the CPU. This is an alpha release.

**[Documentation](https://andyjsmith.github.io/slipstream/)** · [Quick start](https://andyjsmith.github.io/slipstream/start/quick-start/) · [Releases](https://github.com/andyjsmith/slipstream/releases)

- **Hosts**: Linux (most desktop environments, on Wayland and X11), Windows 10 and 11, and
  [Proxmox VM consoles](https://andyjsmith.github.io/slipstream/host/proxmox/) without software in the VM
- **Viewer**: Windows, Linux, and macOS, with hardware video decoding, and Android and iOS
- **Video**: H.264, encoded on the GPU (NVIDIA, or Intel and AMD on Linux) or on the CPU with x264. Areas that stop changing are sent again as lossless pixels
- **Other features**: up to four monitors, uncompressed audio, shared clipboard for text, images, and files, file transfer, and automatic reconnect
- **Network**: one UDP port (47800), encrypted with QUIC and TLS 1.3

Slipstream is made for virtual machines and servers. For game streaming,
[Sunshine](https://docs.lizardbyte.dev/projects/sunshine/latest/) with [Moonlight](https://moonlight-stream.org/), or
[Parsec](https://parsec.app/), is a better choice. See
[When to use Slipstream](https://andyjsmith.github.io/slipstream/start/overview/#when-to-use-slipstream).

## Install

| | Host | Viewer |
| --- | --- | --- |
| Windows | `slip-host-…-setup.exe` | `slip-viewer-…-setup.exe` |
| Debian, Ubuntu (tested on 26.04) | `slip-host_….deb` | `slip-viewer_….deb` |
| Fedora (tested on 44) | `slip-host-….rpm` | `slip-viewer-….rpm` |
| Other Linux distributions | | `slip-viewer-….AppImage` |
| Android 9 or newer | | `slipstream-….apk` |
| iOS 17 or newer | | `slipstream-…-unsigned.ipa` ([sign it yourself](https://andyjsmith.github.io/slipstream/viewer/mobile/#install-on-iphone-and-ipad)) |
| macOS | `slip-host-….dmg` ([experimental](https://andyjsmith.github.io/slipstream/host/macos/)) | `slip-viewer-….dmg` (not signed: allow it under Privacy & Security) |
| Proxmox VE | `slip-proxmox_….deb` ([setup](https://andyjsmith.github.io/slipstream/host/proxmox/)) | |

The Linux host, the Linux viewer, and the Windows viewer are also available for arm64.

The host runs as a service. To connect, enter the host's name in the viewer and log in with an account on the host. See the
[quick start](https://andyjsmith.github.io/slipstream/start/quick-start/).

## Performance

At 1080p on a VM with 4 CPUs and no GPU:

- Dragging a window, counted on the viewer's screen: Windows 11 195 FPS, XFCE 191, KDE 188, and GNOME 163
  ([comparison with RDP and VNC](https://andyjsmith.github.io/slipstream/host/performance/#comparison-with-rdp-and-vnc)).
- Scrolling text: most Linux desktops 130–225 FPS, COSMIC 46
  ([all desktops](https://andyjsmith.github.io/slipstream/host/performance/#frame-rate-by-desktop)).

## Development

    scripts/dev.sh cargo build --release   # build for Linux in a container
    scripts/demo.sh start                  # start a demo Plasma desktop (Windows with WSL and Docker)
    scripts/demo.sh view                   # connect to it

See the documentation for the [architecture](https://andyjsmith.github.io/slipstream/technical/architecture/),
[protocol](https://andyjsmith.github.io/slipstream/technical/protocol/),
[library](https://andyjsmith.github.io/slipstream/technical/library/),
[browser client](https://andyjsmith.github.io/slipstream/technical/web/),
[build instructions](https://andyjsmith.github.io/slipstream/technical/building/) and
[roadmap](https://andyjsmith.github.io/slipstream/project/roadmap/). Its source is in `docs/`.

## License

- The host is licensed under [GPL-2.0-or-later](LICENSE-GPL), because it contains x264. This covers `crates/host`,
  `crates/gnome-gl`, `crates/kwin-gl`, `crates/smithay-gl`, `driver`, and `packaging/kwin-shaders`, which is adapted from KWin.
- Everything else is licensed under the [MIT license](LICENSE-MIT), including the protocol, viewer, libslipstream, and the
  browser client (`web`, `bridge`).
- On Linux and macOS, the viewer and libslipstream contain FFmpeg's H.264 decoder, licensed under LGPL 2.1 or later.
  `docker/ffmpeg.sh` downloads and builds its source.
