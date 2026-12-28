---
title: Overview
description: What Slipstream is, which platforms it supports, and its current limitations.
---

Slipstream is a remote desktop. It has two parts:

- The **host** runs on the remote computer and shares its desktop.
- The **viewer** runs on your local computer and displays it.

Slipstream is designed for virtual machines and local networks. Capture and video encoding run on the CPU, so the host does not need a GPU.

## When to use Slipstream

Slipstream is a good choice for:

- Virtual machines and servers without a GPU
- Linux servers where several users each need their own desktop
- VM consoles on Proxmox VE

Slipstream is not the best choice for:

- **Computers with a GPU.** Slipstream does not use the GPU to encode video. Software that does needs less CPU time and handles high resolutions and frame rates better.
- **Game streaming.** Slipstream has no gamepad support and no HDR, and encoding takes CPU time away from the game.
- **Full-screen video and 3D applications at high resolutions.** Every frame changes the whole screen, which is the most expensive case for a CPU encoder.

For these, use software that is made for game streaming:

- [Sunshine](https://docs.lizardbyte.dev/projects/sunshine/latest/) as the host with [Moonlight](https://moonlight-stream.org/) as the viewer. Both are open source. Sunshine encodes on AMD, Intel, and NVIDIA GPUs.
- [Parsec](https://parsec.app/), which is a commercial product.

## Supported platforms

| | Host | Viewer |
| --- | --- | --- |
| Windows 10 and 11 (x86-64) | Yes | Yes |
| Windows 11 on Arm | No | Yes, but only the build is tested |
| Fedora | Yes | Yes |
| Debian and Ubuntu | Yes | Yes |
| macOS 12 or newer | No | Yes, but only the build is tested |
| Proxmox VE | Yes, for VM consoles (tested on 9.3) | No |

Packages are available for x86-64 and arm64. The Windows host and the Proxmox VE package are x86-64 only.

See [Compatibility](/slipstream/host/compatibility/) for the tested versions, desktops, and hypervisors.

## Features

- H.264 video at up to 240 FPS
- Lossless pixels for areas that are not changing
- Up to four monitors, resized to match the viewer
- Uncompressed audio from the host
- Shared clipboard for text, images, and files
- Send files by dropping them on the viewer's window
- Microphone, printers, and USB devices of the local computer, on Linux hosts. The microphone also works in Proxmox VM consoles
- Automatic reconnect

## Limitations

- Touch and pen input are not supported.
- Printers and USB devices do not work with Windows hosts or Proxmox VM consoles, and microphones do not work with Windows hosts.
- The [browser client](/slipstream/technical/web/) shares only text, and cannot send files.
- Each desktop accepts one viewer at a time. A new viewer replaces the current one.
- Video encoding uses the CPU only, even if the host has a GPU. See [When to use Slipstream](#when-to-use-slipstream).
- Gamepads and HDR are not supported.
- There is no relay or gateway. The viewer must be able to reach the host's UDP port directly, over the local network or a VPN.

See the [roadmap](/slipstream/project/roadmap/) for the full list.

## Version compatibility

The host and viewer do not need to be the same release, but they must use the same protocol version. If the versions do not match, the viewer shows both and tells you which side to update.
