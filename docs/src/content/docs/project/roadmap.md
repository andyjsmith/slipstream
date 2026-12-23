---
title: Roadmap
description: What is missing, what is slower than it should be, and what needs more testing.
---

## Missing, most useful first

- **Clipboard** for pictures and files. Text works.
- **Linux: taking over desktops** other than GNOME, KDE and those on X11 from the computer's own screen. Taking one over
  shows it there for about a second first. Whoever logs in at the computer while their own remote desktop runs
  gets a second one.
- **Windows: real monitors** come back only when the service stops, not when the viewer leaves. The PC has to be locked at
  that moment, or whoever stands in front of it sees the open desktop. Until then the host suits virtual machines and PCs
  that nobody sits at.
- **Lossy networks.** The bandwidth follows the speed of the link and loss is repaired, but every repair takes a round trip.
- **Scaling for high-DPI viewers** on X11 desktops. GNOME, KDE and Windows scale.
- **Logging out** of a GNOME desktop that Slipstream started. It has to be ended [from a terminal](/slipstream/host/linux/#ending-a-desktop).
- File transfer, microphone, printers, USB, touch and pen.
- Encoding on a GPU, newer codecs, and full color detail while things move. In a first comparison at 1080p on 4 cores, AV1 (libaom)
  needed a half to a fifth of x264's bandwidth and VP9 about 60-80%, but took 7-9 and 5-7 ms for a picture instead of 2.
  Their faster settings do not get below about 7 and 5 ms, and allowing them as much bandwidth as x264 does not help either.
- **Two versions at once.** Host and viewer must have the same protocol version, and say so with both versions if not. This should be settled before version 1.0.
- Signed programs for Windows and macOS.
- **Proxmox**: live migration, and VirGL displays.

## Slower than it should be

- GNOME at 55 and KDE at 51 FPS on Fedora 44, in a full-page Firefox animation on 4 CPUs without a GPU. In GNOME, this Firefox's
  picture arrives without transparency (`XRGB`). Mesa converts every pixel of it on GNOME's main thread, and never takes
  its fast path for such pictures. For KDE this is likely, but not checked.
- KDE in WSL (the demo) still draws everything twice, because graphics memory there is too slow to read.
- niri at 37–39 FPS. It draws the whole screen about twice for each change when it runs in a window.
- Windows without our display driver: 15–37 FPS, which is how slowly emulated graphics cards are read.

## Not tested enough

- The locked mouse with real games, on macOS, and in COSMIC, Sway, labwc, niri and Budgie, which run inside an X11 window.
- The macOS viewer has only been built, never run by a person.
- Decoding on the GPU under Linux.
- Different keyboard layouts on the two sides.
- Windows as a guest with the Proxmox console.
- Proxmox clusters, and Proxmox VE 8.
