---
title: Slipstream
description: A fast remote desktop for Linux and Windows machines without a GPU.
template: splash
hero:
  tagline: A fast, open-source remote desktop for virtual machines and local networks. No GPU needed on the host.
  actions:
    - text: Quick start
      link: /slipstream/start/quick-start/
      icon: right-arrow
    - text: Download
      link: https://github.com/andyjsmith/slipstream/releases
      icon: external
      variant: minimal
---

## What it does

- **Smooth on plain CPUs.** The target is at least 60 frames a second at 1080p on a virtual machine with four CPUs and no graphics card.
- **Sharp when it counts.** Video carries movement. Whatever stops moving is sent again as exact pixels, so text is never left blurry.
- **Linux and Windows hosts.** Nearly any Linux desktop on Wayland or X11, Windows 10 and 11, and [virtual machines on Proxmox](/slipstream/host/proxmox/) with nothing installed in them.
- **Viewers for Windows, Linux and macOS**, with up to four screens, sound, a shared text clipboard, and a mouse that works in games.
- **One UDP port, always encrypted.** People log in with the accounts the computer already has.

## Where to go

| You want to | Read |
| --- | --- |
| Try it now | [Quick start](/slipstream/start/quick-start/) |
| Use a remote desktop somebody set up for you | [Connecting](/slipstream/viewer/connecting/) |
| Set up a computer for others to connect to | [Linux](/slipstream/host/linux/), [Windows](/slipstream/host/windows/) or [Proxmox](/slipstream/host/proxmox/) |
| Know how it works, or write a client | [Architecture](/slipstream/technical/architecture/) and [the protocol](/slipstream/technical/protocol/) |

:::caution[This is an alpha]
Version 0.1 works and is used, but it is young. Expect rough edges, and expect host and viewer to need updating together. [The roadmap](/slipstream/project/roadmap/) says what is missing.
:::
