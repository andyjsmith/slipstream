# Roadmap

In order:

1. **Windows 10/11 as a host**: works on 11, with the virtual display at the viewer's size and rate. Still to do: start at
   boot; admin prompts and lock screen; give real monitors back when the viewer leaves; hearing the sound on a machine
   that has an output; Windows 10.
2. **GNOME's stop button**: done, it only disconnects the viewer.
3. **GNOME and KDE speed** without a GPU: cause found, see the research notes. It is in KWin and Mesa, not in the host.
4. **Clipboard and reconnecting by itself**: done for text. Images are still missing.
5. **Two monitors**: a toggle in the viewer, needed only in full screen.
6. **Viewer for Linux and macOS**, decoding on the GPU like the Windows one (VA-API or Vulkan Video, VideoToolbox) with
   the CPU as a fallback. Newer codecs that GPUs decode can follow.

7. **GitHub Actions**: written, not run yet; the macOS app and AppImage wait for those viewers. Tests and builds on every push. A tag makes a release with binaries, a Windows installer, macOS app,
   .deb, .rpm and an AppImage of the viewer.

Later idea: **a console for Proxmox/QEMU VMs**. A service on the VM server that uses QEMU's D-Bus display (shared memory
picture, input, clipboard, sound) as one more desktop backend, so it needs no patched QEMU. Limits: the emulated graphics
card's drawing speed, QEMU's 30 ms refresh for simple cards, encoding on the server, and access rules per VM. Open: whether
Proxmox's QEMU includes it (`kvm -display help`), and how fast VirtIO-GPU is.

Also missing:

- Needed for daily use: start at boot, packages, access per user instead of one key per host, lock screen.
- Display scaling for high-DPI viewers.
- Sharing the desktop of someone already logged in.
- Keyboard layouts: untested when viewer and host differ.
- Slow or lossy networks: the bandwidth limit is set by hand and does not adapt.
- Locked mouse for games and 3D programs, file transfer, microphone, printers, USB, touch and pen.
- Encoding on a GPU, newer codecs, and full colour detail while things move.
- KDE without a GPU: KWin draws a full-page animation at about 38 FPS on 4 CPUs (GNOME 56, XFCE 60).
