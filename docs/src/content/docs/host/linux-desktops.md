---
title: Linux desktops
description: What each desktop needs, what Slipstream does to make it work, and what to know about it.
---

Slipstream starts most desktops the way a login screen would. A desktop without a monitor or a graphics card is not what their authors had in mind, though, so each needs some help. This page says what each one needs from you, and what Slipstream does about its quirks. [How it works on Linux](/slipstream/technical/linux/) explains the mechanisms.

## At a glance

| Desktop | Runs as | Screens | Follows *Text size* | Can be [taken over](/slipstream/host/local-desktop/) at the computer | Browser animation |
| --- | --- | --- | --- | --- | --- |
| GNOME | Wayland | 4 | Yes | Yes | 55 FPS |
| KDE Plasma | Wayland | 4 | Yes | Yes | 51 |
| XFCE | X11 | 4 | No | Yes | 59 |
| MATE | X11 | 4 | No | Not tried | 60 |
| Cinnamon | X11 | 4 | No | Not tried | 50 to 54 |
| LXDE, LXQt | X11 | 4 | No | Not tried | 60 |
| Budgie, Sway | Wayland in a window | 1 | No | No | 59 |
| labwc | Wayland in a window | 1 | No | No | 56 |
| COSMIC | Wayland in a window | 1 | No | No | 54 to 55 |
| niri | Wayland in a window | 1 | No | No | 37 to 39 |

The last column is a full-page animation in Firefox at 1080p, with the viewer at 60 FPS, on a virtual machine with 4 CPUs and no graphics card. Firefox itself uses about half of that. Dragging windows reaches 157 to 170 FPS on GNOME, KDE and XFCE.

**If you are free to choose**, XFCE needs the least from the machine. GNOME and KDE feel best on high-resolution displays, because they scale.

Other desktops that describe themselves in `/usr/share/xsessions` or `/usr/share/wayland-sessions` should work too. i3 and Plasma on X11 (`kde-x11`) were tried.

## GNOME

**Needs:** GNOME with Wayland, PipeWire, WirePlumber. No graphics device at all.

- The desktop starts without any screen (`gnome-shell --headless`), and the host adds virtual ones of the size you want.
- **Ubuntu** gets its own look, with the dock, because the session runs in GNOME's `ubuntu` mode where that is installed.
- **An orange sharing button** shows in the top bar for as long as you are connected. Clicking it stops the sharing. The viewer says so, and can connect again.
- GNOME starts in its overview. Press Esc or click a window.
- Without a graphics card, a [library](/slipstream/technical/software-rendering/) is loaded into GNOME Shell to speed up drawing.

## KDE Plasma

**Needs:** Plasma 6 with Wayland, PipeWire, the KDE portal, and a graphics device `/dev/dri/renderD*`.

**The graphics device.** KWin only shares its screen through memory from a graphics device, even if the CPU does the drawing. In a virtual machine, set the display to **VirtIO-GPU**. QXL (SPICE) and standard VGA do not have such a device, and the login fails with a message that says so. If you cannot change the virtual hardware, a kernel module makes a device out of nothing:

```bash
sudo modprobe vgem && echo vgem | sudo tee /etc/modules-load.d/vgem.conf
```

This is slower: 74 instead of about 170 FPS when dragging windows.

- **Permission.** KWin and the portal ask before a program may see the screen. In a Slipstream desktop nobody is there to click, so the session gives the host that permission before it starts. It does so for the program `io.github.slipstream.Host` only.
- **KWin older than 6.8** (Ubuntu 26.04 has 6.6) waits too long between frames of a virtual screen, so that 60 Hz gives only 40 FPS. The host runs the screen faster and evens it out.
- **No lock screen.** Slipstream's own Plasma desktops do not lock. Whoever connects has already given the password.
- **`bwrap` is used on graphics cards without 3D.** KWin gets its memory through the card's main device there, and bubblewrap makes that one appear under the name KWin expects. Snap and Flatpak programs may not start in such a session.

## XFCE, MATE, LXDE, LXQt and Plasma on X11

**Need:** `Xvfb` and `xauth`.

- They run on a virtual X server that can take any size.
- **Text size** in the viewer has no effect, because X11 has no common way to scale. Set it in the desktop's own settings, usually as the font's DPI.
- Some of these desktops set the largest possible screen size as they start. The host puts yours back.
- After an update of the desktop, a first start may show questions by the desktop itself, such as XFCE's about its panel.

## Cinnamon

**Needs:** `Xvfb` and `xauth`.

- Cinnamon is as light as its reputation once two problems are out of the way: without a graphics card, its window manager drew the wallpaper twice, and the desktop behind every window. The [library](/slipstream/technical/software-rendering/#cinnamon) prevents that, which took it from 29 to more than 50 FPS, and from 140 % to 22 % of a CPU.

## COSMIC, Sway, Budgie, labwc and niri

**Need:** `Xvfb` and `xauth`, although they are Wayland desktops.

These cannot create virtual screens for others to record. They can run *as a window*, however, so each runs as the only window of a virtual X screen, and the host keeps that window as large as the screen.

- They have one screen.
- Programs in them are ordinary Wayland programs. They do not see the X screen behind.
- **COSMIC** redrew everything 180 times a second when it ran this way, even when nothing happened. A library stops that: an idle desktop went from more than one CPU to 5 %.
- **Sway, labwc and Budgie** draw with `pixman`, which is faster on a CPU than OpenGL. Set `WLR_RENDERER` to change that.
- **niri** is started directly instead of through its session script, which would hand over to a service that knows nothing of the window. It still draws the whole screen about twice for each change.

## By distribution

| | |
| --- | --- |
| **Fedora** | SELinux stays on; the package brings the one rule it needs. Open the port in `firewalld`. `Xvfb` is in `xorg-x11-server-Xvfb` |
| **Ubuntu** | GNOME gets Ubuntu's own look. Firefox is a snap there, which works if the Slipstream desktop is the user's only session; see below |
| **Debian** | Packages are built on Debian 12. No desktop was tested on Debian itself |
| **Others** | There is no package yet. [Build it](/slipstream/technical/building/), and take the files that the package would install from the list in `crates/host/Cargo.toml` |

## Snaps, Flatpaks and two sessions at once

If the user has no other desktop open, a Slipstream desktop becomes their normal session, with the user's own systemd services, message bus and sound. Snaps and Flatpaks work.

If they do have one open, and it is not taken over, the second desktop has to stay apart from it with its own message bus and sound server. Snaps and Flatpaks may then not start in it, and programs that allow only one copy per user, such as Firefox with the same profile, complain. The log says `running apart from the user's own session` in that case.
