---
title: Overview
description: What Slipstream is, which platforms it supports, and its current limitations.
---

Slipstream is a remote desktop. It has two parts:

- The **host** runs on the remote computer and shares its desktop.
- The **viewer** runs on your local computer and displays it.

Slipstream is designed for virtual machines and local networks. Capture and video encoding run on the CPU, so the host does not need a GPU.

## Supported platforms

| | Host | Viewer |
| --- | --- | --- |
| Windows 10 and 11 (64-bit) | Yes | Yes |
| Fedora | Yes (tested on 44) | Yes |
| Debian and Ubuntu | Yes (tested on Ubuntu 26.04) | Yes |
| macOS 12 or newer | No | Yes, but only the build is tested |
| Proxmox VE | Yes, for VM consoles (tested on 9.3) | No |

All packages are for x86-64. The macOS viewer is also available for Apple silicon.

## Features

- H.264 video at up to 240 FPS
- Lossless pixels for areas that are not changing
- Up to four monitors, resized to match the viewer
- Uncompressed audio from the host
- Shared text clipboard
- Automatic reconnect

## Limitations

- File transfer, printers, USB devices, microphones, touch and pen input are not supported.
- The clipboard supports text only, not images or files.
- Each desktop accepts one viewer at a time. A new viewer replaces the current one.
- Video encoding uses the CPU only, even if the host has a GPU.
- There is no relay or gateway. The viewer must be able to reach the host's UDP port directly, over the local network or a VPN.

See the [roadmap](/slipstream/project/roadmap/) for the full list.

## Version compatibility

The host and viewer do not need to be the same release, but they must use the same protocol version. Release 0.1 uses protocol version 5. If the versions do not match, the viewer shows both and tells you which side to update.
