---
title: Architecture
description: Components, frame pipeline, desktop backends, and session handling.
---

## Processes

```
 local computer                             host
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

On Windows, and for hosts started manually, a single host process does everything.

## Repository layout

| Path | Contents | License |
| --- | --- | --- |
| `crates/proto` | Protocol messages, lossless tiles, and audio packets. Does no I/O | MIT |
| `crates/net` | QUIC transport, host verification, login, and bandwidth measurement | MIT |
| `crates/client` | Shared client code: reconnecting, prompts, decoding, and audio | MIT |
| `crates/viewer` | Viewer window, toolbar, and rendering | MIT |
| `crates/capi` | [libslipstream](/slipstream/technical/library/), the C API | MIT |
| `crates/mobile` | Everything the Android and iOS apps share: session, touch gestures, keys, and rendering | MIT |
| `apps/android`, `apps/ios` | The menus and dialogs of the apps, in Kotlin and Swift | MIT |
| `crates/clipboard` | Clipboard access for X11, Wayland, Windows, and macOS | MIT |
| `crates/probe` | Command-line client for tests and measurements | MIT |
| `crates/host` | Host: desktop backends, capture, encoder, audio, and services | GPL |
| `crates/gnome-gl`, `crates/kwin-gl`, `crates/smithay-gl` | [Software rendering optimizations](/slipstream/technical/software-rendering/) | GPL |
| `driver` | Windows [virtual display driver](/slipstream/technical/windows/#display-driver) | GPL |
| `scripts/session.sh` | Starts virtual sessions. Installed as `slip-session` | GPL |

## Frame pipeline

1. **Change notification.** The desktop reports which areas changed: through PipeWire (GNOME, KDE), X Damage (X11), Desktop Duplication (Windows), or the QEMU display interface.
2. **Capture.** The host compares these areas with the previous frame in 16×16 pixel blocks and copies the blocks that differ. Desktops often report more changes than there are, and comparing is much cheaper than encoding.
3. **Encoding.** The encoder waits until the viewer can accept another frame and the frame rate limit allows it. It then encodes the latest state of the screen. Areas that only moved, such as a dragged window or a scrolled page, are sent as a move instead of video. Small changes are sent as a still image, and everything else as video. x264 receives a list of unchanged blocks and skips them.
4. **Transport.** Each frame uses its own QUIC stream, so a lost packet only delays that frame.
5. **Display.** The viewer decodes the frame, with hardware acceleration if available, moves areas within its canvas, copies the changed blocks into it, and acknowledges the frame.
6. **Lossless update.** Blocks that have not changed for 120 ms, or a little longer after large changes, are sent again as lossless pixels and replace the video in the canvas.

Frames are never queued. If the viewer or network is slow, the frame rate drops, but latency does not build up. See [Video and pacing](/slipstream/technical/video/).

Input uses a single ordered stream and is applied immediately.

## Backends

Each backend in `crates/host/src/desktop/` supports one type of desktop. It provides screen capture, input, clipboard access, and a function to change the screen layout. All other code is shared.

| Backend | Capture | Input | Screen layout |
| --- | --- | --- | --- |
| `gnome.rs` | Mutter ScreenCast through PipeWire | libei, or D-Bus before GNOME 45 | Virtual monitors |
| `kde.rs`, `kde_cast.rs` | Portal and KWin screencast protocol through PipeWire | libei | Virtual outputs, `kscreen-doctor` |
| `x11.rs` | MIT-SHM with Damage | XTest | RandR |
| `windows.rs`, `virtual_display.rs` | Desktop Duplication | `SendInput` | Display driver |
| `qemu.rs` | QEMU D-Bus display | QEMU D-Bus display | Guest driver |

## Connection handoff on Linux

The service runs as root, but session traffic should not pass through a root process. After login, the connection moves to a process that runs as the user:

1. The client connects to the service and logs in.
2. The service finds or starts the user's host process, which listens on a socket in `/run/slipstream/UID/`. They agree on a single-use token.
3. The service sends the token to the client in a `Handoff` message. The client closes the connection and reconnects **from the same local port** to the same address.
4. The service opens a second UDP socket on port 47800, connects it to the client's address, and passes it to the user's host process over the Unix socket. The kernel prefers connected sockets, so the client's packets go directly to the user's process.

After this, the service is no longer involved in the connection.

## Sessions on Linux

A helper process opens each session, because logind assigns a session to the process that opens it. The helper receives the password on standard input, opens a PAM session of class `user`, and runs `slip-session` in the user's login shell. When the desktop ends, the helper closes the session.

[Existing local sessions](/slipstream/host/local-desktop/) use a different helper. It finds the session through logind, reads the environment from the session's oldest process, grabs the keyboards and mice (`EVIOCGRAB`), unlocks the session, and runs the host in it. The helper locks the session when the host exits for any reason, including a crash.
