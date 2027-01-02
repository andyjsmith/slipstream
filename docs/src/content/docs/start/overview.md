---
title: Overview
description: What Slipstream is, which platforms it supports, and its current limitations.
---

Slipstream is a remote desktop. It has two parts:

- The **host** runs on the remote computer and shares its desktop.
- The **viewer** runs on your local computer and displays it.

Slipstream is designed for virtual machines and local networks. The host does not need a GPU. If it has one, Slipstream uses it to encode video.

## When to use Slipstream

Slipstream is a good choice for:

- Virtual machines and servers without a GPU
- Linux servers where several users each need their own desktop
- VM consoles on Proxmox VE

Slipstream is not the best choice for:

- **Game streaming.** Slipstream has no gamepad support and no HDR, and every picture goes through the CPU, even if the GPU encodes it.
- **Full-screen video and 3D applications at high resolutions without a GPU.** Every frame changes the whole screen, which is the most expensive case for a CPU encoder.

For these, use software that is made for game streaming:

- [Sunshine](https://docs.lizardbyte.dev/projects/sunshine/latest/) as the host with [Moonlight](https://moonlight-stream.org/) as the viewer. Both are open source. Sunshine encodes on AMD, Intel, and NVIDIA GPUs.
- [Parsec](https://parsec.app/), which is a commercial product.

## Supported platforms

| | Host | Viewer |
| --- | --- | --- |
| Windows 10 and 11 (x86-64) | Yes | Yes |
| Windows 11 on Arm | No | Yes, but only partly tested |
| Fedora | Yes | Yes |
| Debian and Ubuntu | Yes | Yes |
| macOS 12 or newer | [Experimental](/slipstream/host/macos/), from macOS 13 | Yes, but only partly tested |
| Android 9 or newer | No | [Yes](/slipstream/viewer/mobile/), but only tested in the emulator |
| iOS and iPadOS 17 or newer | No | [Yes](/slipstream/viewer/mobile/), but only tested in the simulator, and not signed |
| Proxmox VE | Yes, for VM consoles (tested on 9.3) | No |

Packages are available for x86-64 and arm64. The Windows host and the Proxmox VE package are x86-64 only.

See [Compatibility](/slipstream/host/compatibility/) for the tested versions, desktops, and hypervisors.

## Features

- H.264 video at up to 240 FPS
- Lossless pixels for areas that are not changing
- Up to four monitors, resized to match the viewer. Computers with a real monitor keep their resolution, if you want
- Uncompressed audio from the host
- Shared clipboard for text, images, and files
- Send files by dropping them on the viewer's window
- USB, microphone, and camera passthrough from the local computer. Windows hosts need an extra driver, which the installer offers
- Printers of the local computer, on Linux hosts
- Automatic reconnect

## Limitations

- Applications cannot receive pen pressure. [Touchscreens](/slipstream/viewer/keys-and-mouse/#touchscreens) work on Windows, KDE, and GNOME hosts. On [phones and tablets](/slipstream/viewer/mobile/), touch controls the mouse.
- Printers do not work with Windows hosts or in Proxmox VM consoles.
- In the [browser client](/slipstream/technical/web/), files copied on the remote desktop are downloaded with a click, not pasted.
- Each desktop accepts one viewer at a time. A new viewer replaces the current one.
- On Windows, only Intel and NVIDIA GPUs are used for video encoding. With AMD, the CPU encodes. See [Hosts with a GPU](/slipstream/host/performance/#hosts-with-a-gpu).
- Gamepads and HDR are not supported.
- There is no relay or gateway. The viewer must be able to reach the host's UDP port directly, over the local network or a VPN.

See the [roadmap](/slipstream/project/roadmap/) for the full list.

## Version compatibility

The host and viewer do not need to be the same release. From 0.9.0 on, releases work together, and a feature is available if both sides have it. If a later release cannot support older ones, the viewer shows both versions and tells you which side to update.
