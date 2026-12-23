---
title: Linux internals
description: How the Linux host runs virtual sessions and accesses screens, input, and audio.
---

Linux has no common interface for virtual sessions or screen sharing. Slipstream uses three: GNOME's, KDE's, and X11 for all other desktops.

`scripts/session.sh`, installed as `slip-session`, starts virtual sessions. It selects the desktop, sets up the environment, starts PipeWire if needed, and starts the desktop and the host. When either exits, it stops the other processes of the session.

## User session

If the user has no graphical session, the virtual session uses the user's own D-Bus session bus, audio server, and systemd instance. It starts `graphical-session.target` through a small unit, because many desktop services require it. Session variables are passed to systemd and D-Bus and removed at the end, so they do not affect a later local login.

If the user already has a graphical session, the virtual session uses a private D-Bus session bus (`dbus-run-session`), runtime directory, and PipeWire instance.

The Wayland socket is named `wayland-7`, because sandboxes only allow access to sockets with this naming pattern.

## GNOME

`gnome-shell --headless` starts without any screens. The host uses Mutter's D-Bus interfaces, as GNOME's built-in remote desktop does:

- `org.gnome.Mutter.ScreenCast` with **RecordVirtual** creates virtual monitors. The PipeWire stream format sets the monitor size, so the host renegotiates the format to resize it.
- `org.gnome.Mutter.RemoteDesktop` provides input through **libei** and clipboard access. GNOME before version 45 has no libei, so input uses the D-Bus methods of the same interface.
- `org.gnome.Mutter.DisplayConfig` sets monitor positions and scale.

The host does not use the portal, so there is no permission dialog. On Ubuntu, the session uses GNOME's `ubuntu` mode if it is installed.

When the user clicks the stop button in the top bar, Mutter ends the screen cast session. The host closes the viewer's connection with a reason and creates a new screen cast session for the next connection.

## KDE Plasma

`kwin_wayland --virtual` starts with one virtual output.

- The first screen and input use the **portal** (ScreenCast and RemoteDesktop) with libei. To avoid the permission dialog, the session script adds a permission for `io.github.slipstream.Host` to the portal's permission store.
- Additional screens use KWin's `zkde_screencast_unstable_v1` protocol, which can create virtual outputs. KWin only offers it to programs whose desktop file requests it. KWin reads the desktop file at startup, so it must be installed before the session starts.
- `kscreen-doctor` sets the size, position, and scale of outputs.

KWin provides frames as DMA-BUFs or in shared memory. With DMA-BUFs, KWin only redraws changed areas. With shared memory, it renders each frame a second time. The host measures the DMA-BUF read speed and uses shared memory if reading is too slow.

On graphics devices without 3D support, KWin renders on the CPU but still needs buffers from the device. The kernel only allows this through the primary node (`card0`). The session uses `bwrap` to mount the primary node in place of the render node. This applies to the whole session, because KWin would otherwise not recognize its own clients.

KWin before 6.8 waits too long between frames on virtual outputs, which limits 60 Hz outputs to about 40 FPS. The host sets a higher refresh rate and limits the frame rate itself.

## X11

`Xvfb` starts with its maximum size, 7680×4320 by default. The host then uses RandR to set the size requested by the viewer. Multiple screens are RandR monitors on one X screen.

- **Capture** waits for X Damage events and copies the damaged areas through shared memory.
- **Input** uses XTest.
- **Refresh rate**: window managers draw once per refresh, normally 60 times per second. If Xvfb supports `-fakescreenfps`, it runs at 240 Hz and the host limits the frame rate.
- **Access control**: clients need a random cookie. The X server does not listen on the network.

Some desktops set the maximum screen size at startup. The host restores the requested size.

## Other Wayland desktops

COSMIC, Sway, labwc, Budgie, and niri do not support virtual screens that can be captured. They can run nested in a window. Slipstream runs them as the only window on an Xvfb screen and captures it like any other X11 session. The host resizes the window with the screen and gives it keyboard focus. Clipboard access uses Wayland inside the nested session.

niri is started directly instead of through its session script, because the script would start it as a systemd service without access to the X11 display.

## Local sessions

To use an [existing local session](/slipstream/host/local-desktop/), the host turns off the physical monitors:

| Desktop | Turn off | Restore |
| --- | --- | --- |
| GNOME | Applies a monitor configuration with only the virtual monitors | Mutter restores its configuration when the virtual monitors are removed |
| KDE | `kscreen-doctor output.X.disable` | KWin enables the physical outputs when no others are left |
| X11 | Sets all gamma ramps to zero. The desktop stays on the physical monitor | The host restores the gamma ramps and the display mode |

GNOME 50 leaves the last frame visible on the monitor when no physical monitor is in use. The host turns power saving on and off once to clear it. The host also checks every second whether a physical monitor was enabled, for example after it was plugged in, and turns it off again.

The host locks the session through logind first. XFCE, Cinnamon, and MATE do not always respond to logind, so the host then tries their own lock commands. To check that the session is locked, it reads logind's `LockedHint`, or on X11 tests whether another program has grabbed the keyboard.

## Virtual machines

QEMU's [D-Bus display](https://www.qemu.org/docs/master/interop/dbus-display.html) gives another program access to a VM's screen. With `p2p=yes`, no message bus is needed: the host passes one end of a socket through QEMU's control socket. Frames arrive as changed areas or in shared memory. Input uses the same connection, and audio uses QEMU's `dbus` audio device.

VMs use a virtual tablet for absolute mouse positions. When a viewer locks the mouse for a game, the host attaches a virtual USB mouse for relative movement. It removes the mouse afterward, because VMs with hot-plugged devices cannot be migrated.
