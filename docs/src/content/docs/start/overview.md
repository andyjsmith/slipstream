---
title: What Slipstream is
description: The parts of Slipstream, what works today, and what it is not for.
---

Slipstream shows the desktop of one computer in a window on another. It has two programs:

- The **host** runs on the computer you want to use.
- The **viewer** runs on the computer you sit at.

It is built for virtual machines and fast local networks. Those machines usually have no graphics card, so everything on the host is made to run well on the CPU: how the desktop is drawn, how its picture is captured, and how the video is encoded.

## What works today

| | Host | Viewer |
| --- | --- | --- |
| Windows 10 and 11 (64-bit) | Yes | Yes |
| Fedora | Yes, tested on 44 | Yes |
| Debian and Ubuntu | Yes, tested on Ubuntu 26.04 | Yes |
| macOS 12 or newer | No | Built, but not yet tried by a person |
| Proxmox VE | Yes, for the consoles of virtual machines. Tested on 9.3 | |

All packages are for x86-64. The macOS viewer also comes for Apple's processors.

Each connection has:

- H.264 video at up to 240 frames a second, and exact pixels for whatever holds still
- Up to four screens, which follow the size of the viewer's window or its displays
- Sound from the host, uncompressed
- Text on a shared clipboard
- A connection that comes back by itself after the network was gone

## What it does not do yet

- Files, printers, USB devices, microphones, touch and pens are not passed on.
- Pictures and files on the clipboard are not shared. Text is.
- One viewer at a time can use a desktop. A second one takes it over.
- Encoding happens on the CPU only, even if the host has a graphics card.
- There is no relay or gateway. The viewer has to reach the host's UDP port directly, on the local network or through a VPN.

[The roadmap](/slipstream/project/roadmap/) has the whole list.

## Versions

Host and viewer do not need the same release. They need the same *protocol version*, which is 5 in release 0.1. If the two do not fit, the viewer shows both versions and says which side to update.
