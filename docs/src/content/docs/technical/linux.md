---
title: How it works on Linux
description: How desktops run without a monitor, and how the host gets at their picture, input and sizes.
---

Linux has no common way to run a desktop without a monitor or to share one. Slipstream uses three: GNOME's, KDE's, and X11 for everything else.

`scripts/session.sh`, installed as `slip-session`, starts the desktop. It finds out which one is wanted, prepares its environment, starts PipeWire if needed, starts the desktop, and then runs the host inside. When either ends, it takes down what is left.

## The user's session

If the user has no graphical session, the desktop becomes the normal one: it uses the user's own message bus, sound server and systemd instance, and starts `graphical-session.target` through a small unit, because many desktop services only run while that is active. The variables that programs need are passed to systemd and D-Bus, and removed again at the end so that a later login at the computer is not led to the wrong display.

If there is a session already, the new desktop gets a private message bus (`dbus-run-session`), runtime folder and PipeWire.

The Wayland socket is called `wayland-7`, because sandboxes only let programs through to sockets with names like that.

## GNOME

`gnome-shell --headless` starts without any screen. The host talks to Mutter's own D-Bus interfaces, which GNOME's built-in remote desktop uses too:

- `org.gnome.Mutter.ScreenCast` with **RecordVirtual** makes a virtual monitor. It takes the size that the PipeWire stream negotiates, so changing the size means negotiating again.
- `org.gnome.Mutter.RemoteDesktop` gives input through **libei** and the clipboard.
- `org.gnome.Mutter.DisplayConfig` places and scales the monitors.

The portal is not used, so there is no question to answer. When a user clicks the stop button in the top bar, the session ends. The host closes the viewer's connection with a reason and opens a new session for the next one.

## KDE Plasma

`kwin_wayland --virtual` starts with one virtual output.

- The first screen and the input come through the standard **portal** (ScreenCast and RemoteDesktop), with libei for input. The portal asks for permission unless its permission store already has an answer, so the session writes one for `io.github.slipstream.Host` before.
- More screens come from KWin's own protocol, `zkde_screencast_unstable_v1`, which can add virtual outputs. KWin only offers it to programs whose desktop file asks for it. It reads that file as it starts and not again for a while, so the file has to be there first.
- Sizes, places and scales are set with `kscreen-doctor`.

KWin hands pictures over in memory of a graphics device. If that memory can be read quickly, the host asks for it, since KWin then draws only what changed. Otherwise it takes plain memory, for which KWin draws everything a second time. The host measures which is better.

On cards without 3D, KWin has to draw on the CPU but still needs memory from the device, and the kernel allows that only through the card's *main* node (`card0`). `bwrap` puts that one in the place of the render node, for the whole session, because KWin would otherwise not recognize its own clients.

## X11

`Xvfb` starts with the largest size it can ever have, 7680×4320 by default, and is then reduced with RandR to what the viewer wants. Several screens are RandR *monitors* on one large X screen, so desktops see them as separate displays.

- **Capture** waits for X Damage events and copies the damaged areas through shared memory.
- **Input** goes through XTest.
- **The clock.** Window managers draw once for each tick of the server's clock, normally 60 a second. Where Xvfb offers `-fakescreenfps`, it runs at 240, and the host limits what is sent.
- **Access.** The server accepts only programs that know a random cookie, and does not listen on the network.

## Other Wayland desktops

COSMIC, Sway, labwc, Budgie and niri offer no virtual screens to record. All of them can run as a window, which their developers use for testing. They become the only window of an Xvfb screen and are captured like any X11 desktop. The host resizes that window along with the screen and gives it the keyboard. The clipboard goes through Wayland, inside the desktop.

## Taking over a desktop

| | How the real screen is turned off | How it comes back |
| --- | --- | --- |
| GNOME | The host applies a monitor configuration that lists only its virtual monitors | Mutter restores its own configuration when they vanish |
| KDE | `kscreen-doctor output.X.disable` | KWin turns the real ones on when no other is left |
| X11 | All gamma ramps are set to zero. The desktop stays where it is | The host restores the ramps and the mode |

GNOME 50 leaves the last picture on the monitor when no real one is in use, because it does not tell the hardware. Switching its power saving on and off once clears that. The host also looks every second whether a real screen is on again, for example after a monitor was plugged in, and turns it off.

Locking goes through logind first. XFCE, Cinnamon and MATE do not all listen to that, so the host then tries their own commands. Whether a desktop is locked is told by logind's `LockedHint`, or on X11 by some program holding the keyboard.

## Virtual machines

QEMU's [D-Bus display](https://www.qemu.org/docs/master/interop/dbus-display.html) hands the screen of a machine to another program. With `p2p=yes` it does not need a message bus: the host sends one end of a socket through QEMU's control socket. Pictures arrive as changed areas or in shared memory, input goes back the same way, and sound comes through QEMU's `dbus` audio device.

Machines have a tablet, which gives *places*, so that the pointer is where the viewer's is. Games want *movements*. The host plugs in a USB mouse when a game asks for one and takes it out at the end, since a machine with extra devices cannot be moved to another node.
