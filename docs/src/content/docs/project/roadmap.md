---
title: Roadmap
description: Missing features, known performance issues, and areas that need more testing.
---

## Missing features

In approximate order of priority:

- **Clipboard**: images and files.
- **Linux local sessions**:
  - Support for Wayland desktops other than GNOME and KDE.
  - Hide the desktop on the local monitor during the first second of a connection.
  - Move a running Slipstream session to the local monitor when the user logs in at the computer.
- **Windows physical monitors**: turn them on when the viewer disconnects, and lock the computer at that moment. They currently stay off until the service stops.
- **Networks with packet loss**: recover without waiting for a round trip.
- **Display scaling**: labwc, Budgie, and COSMIC.
- **Devices**: file transfer, touch, and pen input. Microphone, printers, and USB devices on Windows hosts, which need signed drivers.
- **Video**: GPU encoding, [newer codecs](/slipstream/technical/video/#encoder), and full color resolution for moving content.
- **Version compatibility**: support connections between different protocol versions. Planned before version 1.0.
- **Code signing** for Windows and macOS.
- **Proxmox**: live migration and VirGL displays.

## Known performance issues

- **GNOME and KDE**: 55 and 51 FPS in a full-page Firefox animation on Fedora 44 with 4 CPUs and no GPU. On GNOME, Firefox's window has no alpha channel (`XRGB`), and Mesa converts every pixel on GNOME's main thread instead of using its fast path. KDE probably has the same problem, but this is not confirmed.
- **KDE in WSL** (the demo environment) renders each frame twice, because reading DMA-BUFs is too slow there.
- **niri**: 37 to 39 FPS in the same animation, because it redraws the screen about twice for each change when nested.
- **COSMIC**: 46 FPS when scrolling and 36 FPS when dragging a window. Its rounded corners, shadows, and window borders are slow without a GPU.
- **Windows without the virtual display**: 15 to 37 FPS, limited by the read speed of emulated graphics cards.

## Needs more testing

- Mouse locking with real games, on macOS, and in nested desktops (COSMIC, Sway, labwc, niri, and Budgie)
- The macOS viewer, which has only been built, not used
- Existing local sessions with physical monitors and GPUs
- Hardware video decoding on Linux
- USB passthrough with real devices, printing on macOS, and the microphone on macOS
- Different keyboard layouts on the host and viewer
- Windows 11 guests with the Proxmox console
- Proxmox clusters and Proxmox VE 8
