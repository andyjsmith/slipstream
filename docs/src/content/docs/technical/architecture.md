---
title: Architecture
description: The parts of Slipstream and what happens from a change on the desktop to a picture in the viewer.
---

## The programs

```
 viewer's computer                          host
┌──────────────────────────┐      ┌───────────────────────────────────────┐
│ slip-viewer              │      │ slip-host --service      (root)       │
│   or a program with      │ QUIC │   checks the login, finds or starts   │
│   libslipstream          │◄────►│   the user's desktop, hands over      │
│                          │ UDP  │        │                              │
│ decode → canvas → screen │47800 │        ▼                              │
│ keys, mouse, clipboard   │◄────►│ slip-host --inner        (the user)   │
└──────────────────────────┘      │   capture → encode → send             │
                                  │   input, clipboard, sound             │
                                  │        │                              │
                                  │ GNOME, KDE, X11 …        (the user)   │
                                  └───────────────────────────────────────┘
```

On Windows and for a host started by hand there is no second process: one host does all of it.

## The crates

| Path | What it is | License |
| --- | --- | --- |
| `crates/proto` | The messages, picture tiles and sound packets. No input or output | MIT |
| `crates/net` | QUIC, recognizing hosts, logging in, measuring the link | MIT |
| `crates/client` | What every client needs: reconnecting, questions, decoding, sound | MIT |
| `crates/viewer` | The viewer's window, toolbar and drawing | MIT |
| `crates/capi` | [The library for other programs](/slipstream/technical/library/), with a C interface | MIT |
| `crates/clipboard` | Clipboards of X11, Wayland and Windows | MIT |
| `crates/probe` | A client without a window, which measures and tests | MIT |
| `crates/host` | The host: one backend for each kind of desktop, capture, encoder, sound, the services | GPL |
| `crates/gnome-gl`, `crates/smithay-gl` | [Speed-ups](/slipstream/technical/software-rendering/) for drawing without a graphics card | GPL |
| `driver` | [The virtual display](/slipstream/technical/windows/#the-display-driver) for Windows | GPL |
| `scripts/session.sh` | Starts a desktop without a monitor; installed as `slip-session` | GPL |

## From a change to a picture

1. **The desktop draws** something and tells the host which areas changed: through PipeWire (GNOME, KDE), X Damage (X11), Desktop Duplication (Windows) or QEMU's display interface.
2. **Capture** compares these areas with the last picture in blocks of 16×16 pixels, and copies the ones that really differ. Desktops often report more than they changed, and comparing is far cheaper than encoding.
3. **The encoder** waits until the viewer is ready for another frame and the frame rate allows it. Then it takes whatever is newest. x264 is told which blocks are unchanged and skips them.
4. **The frame** travels on a QUIC stream of its own, so a lost packet delays only this frame.
5. **The viewer** decodes it, on the graphics card if possible, and copies the changed blocks into its *canvas*, the picture it draws in its window. It then confirms the frame.
6. **Blocks that have been still** for 120 milliseconds are sent once more, as exact pixels, and replace the ones from the video.

There is no queue of frames anywhere. A slow viewer or network gets *fewer* frames, never older ones. [Video and pacing](/slipstream/technical/video/) has the details.

The other direction is simpler: input travels on one stream in order, and goes to the desktop at once.

## Backends

A backend in `crates/host/src/desktop/` opens one kind of desktop and returns a set of jobs: one that captures, one that takes input, one for the clipboard, and a function that changes the screens. Everything else is common to all.

| Backend | Picture | Input | Sizes |
| --- | --- | --- | --- |
| `gnome.rs` | Mutter's ScreenCast, over PipeWire | libei | Virtual monitors |
| `kde.rs`, `kde_cast.rs` | Portal and KWin's screencast protocol, over PipeWire | libei | Virtual outputs, `kscreen-doctor` |
| `x11.rs` | MIT-SHM with Damage | XTest | RandR |
| `windows.rs`, `virtual_display.rs` | Desktop Duplication | `SendInput` | The display driver |
| `qemu.rs` | QEMU's D-Bus display | The same | The machine's own driver |

## Handing over a connection on Linux

The service listens on the network, but a user's desktop should not have to pass through a process of root. So the connection moves:

1. The client connects to the service and logs in.
2. The service finds or starts the user's host, which listens on a socket in `/run/slipstream/UID/`. The two make a key for a single connection.
3. The client gets this key in a `Handoff`, closes its connection, and connects again **from the same local port** to the same address.
4. Meanwhile the service has opened a second UDP socket on port 47800 that is *connected* to exactly this client's address, and passed it to the user's host over the Unix socket. The kernel prefers a connected socket over the one that listens to all, so the client's packets now reach the user's process directly.

The service is out of the picture from then on, and could even be busy with other logins without anyone noticing.

## Sessions on Linux

A helper process opens each session, because the system books a session on the process that opened it. It gets the password on its standard input, opens a PAM session of the class `user`, and runs `slip-session` in the user's login shell. When the desktop ends, it closes the session again.

For a [desktop at the computer](/slipstream/host/local-desktop/) there is a different helper. It finds the session through logind, takes the environment from the oldest program in it, grabs the keyboards and mice (`EVIOCGRAB`), unlocks the session, and runs the host inside. Whatever happens to that host, the helper locks the session afterward.
