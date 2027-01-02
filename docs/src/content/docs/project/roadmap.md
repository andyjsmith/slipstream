---
title: Roadmap
description: Missing features, known performance issues, and areas that need more testing.
---

## Missing features

In approximate order of priority:

- **Linux local sessions**:
  - Support for Wayland desktops other than GNOME and KDE.
  - Move a running Slipstream session to the local monitor when the user logs in at the computer.
- **Display scaling**: labwc, Budgie, and COSMIC.
- **macOS hosts**: a first version shares the display, sound, and clipboard of the logged-in user, but there is no installer yet. Full-screen motion is slow at the full resolution of Retina displays.
- **Devices**: pen pressure. Printers on Windows hosts. Cameras of Macs and phones.
- **Video**: GPU encoding on Windows with AMD, [newer codecs](/slipstream/technical/video/#encoder), and full color resolution for moving content.
- **Phones and tablets**: decode video on the graphics processor on Android, type characters outside the US layout, use several monitors, and lock the mouse in games.
- **Code signing** for Windows, macOS, and iOS, and a fixed key for Android.
- **Proxmox**: folders and copied files, printers, and live migration. With VirGL, encoding pictures without copying them from the GPU.

## Known performance issues

- **GNOME**: about 60 FPS in a full-page Firefox animation on Fedora 44 with 4 CPUs and no GPU, with nothing to spare. Firefox's window has no alpha channel (`XRGB`), and Mesa converts every pixel on GNOME's main thread instead of using its fast path.
- **KDE in WSL** (the demo environment) renders each frame twice, because reading DMA-BUFs is too slow there.
- **niri**: 37 to 39 FPS in the same animation, because it redraws the screen about twice for each change when nested.
- **COSMIC**: 46 FPS when scrolling and 36 FPS when dragging a window. Its rounded corners, shadows, and window borders are slow without a GPU.
- **Windows without the virtual display**: 15 to 37 FPS, limited by the read speed of emulated graphics cards.

## Needs more testing

- Mouse locking with real games, on macOS, and in nested desktops (COSMIC, Sway, labwc, niri, and Budgie)
- The Android and iOS viewers on real devices, including their frame rate, sound, and microphone
- The macOS viewer on Apple silicon
- Existing local sessions with physical monitors and GPUs
- Hardware video decoding on Linux
- The camera with real webcams of different makers, USB devices that record, printing on macOS, and the microphone on macOS
- Different keyboard layouts on the host and viewer
- Windows hosts with physical monitors. Turning them on and locking Windows has only been tested in a VM
- Proxmox clusters and Proxmox VE 8
