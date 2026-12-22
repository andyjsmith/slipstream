# Roadmap

In order:

1. **Windows 10/11 as a host**: a prototype shares the main screen with input and sound. Next: a virtual display driver,
   for any size and for more than the 15-37 FPS an old VM display driver gives; start at boot; admin prompts and lock
   screen; hearing the sound on a machine that has an output; Windows 10.
2. **GNOME's stop button** must only disconnect the viewer. Today the host ends with it and nobody can reconnect.
3. **GNOME and KDE speed** without a GPU: find out where the time goes and what can be saved, and compare with X11.
4. **Clipboard**: text both ways first, then images. Together with **reconnecting by itself** after a network drop.
5. **Two monitors**: a toggle in the viewer, needed only in full screen.
6. **Viewer for Linux and macOS**, decoding on the GPU like the Windows one (VA-API or Vulkan Video, VideoToolbox) with
   the CPU as a fallback. Newer codecs that GPUs decode can follow.

Also missing:

- Needed for daily use: start at boot, packages, access per user instead of one key per host, lock screen.
- Display scaling for high-DPI viewers.
- Sharing the desktop of someone already logged in.
- Keyboard layouts: untested when viewer and host differ.
- Slow or lossy networks: the bandwidth limit is set by hand and does not adapt.
- Locked mouse for games and 3D programs, file transfer, microphone, printers, USB, touch and pen.
- Encoding on a GPU, newer codecs, and full colour detail while things move.
- KDE without a GPU: KWin draws a full-page animation at about 38 FPS on 4 CPUs (GNOME 56, XFCE 60).
