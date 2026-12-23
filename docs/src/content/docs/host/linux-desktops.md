---
title: Linux desktops
description: Requirements, features and known issues for each Linux desktop environment.
---

This page lists the requirements and known issues for each desktop environment. For implementation details, see [Linux internals](/slipstream/technical/linux/).

## Comparison

| Desktop | Session type | Screens | *Text size* setting | [Existing local sessions](/slipstream/host/local-desktop/) | Browser animation |
| --- | --- | --- | --- | --- | --- |
| GNOME | Wayland | 4 | Yes | Yes | 55 FPS |
| KDE Plasma | Wayland | 4 | Yes | Yes | 51 FPS |
| XFCE | X11 | 4 | No | Yes | 59 FPS |
| MATE | X11 | 4 | No | Not tested | 60 FPS |
| Cinnamon | X11 | 4 | No | Not tested | 50 to 54 FPS |
| LXDE, LXQt | X11 | 4 | No | Not tested | 60 FPS |
| Budgie, Sway | Nested Wayland | 1 | No | No | 59 FPS |
| labwc | Nested Wayland | 1 | No | No | 56 FPS |
| COSMIC | Nested Wayland | 1 | No | No | 54 to 55 FPS |
| niri | Nested Wayland | 1 | No | No | 37 to 39 FPS |

*Browser animation* is a full-page animation in Firefox at 1080p, with the viewer limited to 60 FPS, on a VM with 4 CPUs and no GPU. Dragging windows reaches 157 to 170 FPS on GNOME, KDE and XFCE.

**Recommendation**: use XFCE for the lowest CPU usage. Use GNOME or KDE if you connect from a high-DPI display, because they support scaling.

Other desktops in `/usr/share/xsessions` or `/usr/share/wayland-sessions` may also work. i3 and Plasma on X11 (`kde-x11`) are tested.

## GNOME

**Requirements**: GNOME on Wayland, PipeWire and WirePlumber. No graphics device is needed.

- An orange screen sharing button appears in the top bar while you are connected. Clicking it stops sharing. You can reconnect from the viewer.
- GNOME starts in the Activities overview. Press Esc or select a window to close it.
- On Ubuntu, the session uses Ubuntu's GNOME theme and dock.
- Logging out is not available in virtual sessions. See [End a session](/slipstream/host/linux/#end-a-session).

## KDE Plasma

**Requirements**: Plasma 6 on Wayland, PipeWire, the KDE portal, and a render node (`/dev/dri/renderD*`).

KWin can only share its screen through a graphics device, even with software rendering. On Proxmox and other QEMU/KVM hypervisors, set the VM's display to **VirtIO-GPU**. QXL (SPICE) and standard VGA do not provide a render node, so the login fails with an error.

If you cannot change the VM's display, load the `vgem` kernel module, which provides a virtual device:

```bash
sudo modprobe vgem && echo vgem | sudo tee /etc/modules-load.d/vgem.conf
```

This is slower: dragging windows reaches 74 FPS instead of 170.

- **Screen sharing permission** is granted to the host automatically in Slipstream sessions.
- **Screen locking** is disabled in Slipstream sessions.
- **Snap and Flatpak** applications may not start on graphics devices without 3D support, because the session runs in `bwrap` there.
- **KWin before 6.8** (including 6.6 on Ubuntu 26.04) limits virtual 60 Hz screens to about 40 FPS. The host works around this by using a higher refresh rate.

## XFCE, MATE, LXDE, LXQt and Plasma on X11

**Requirements**: `Xvfb` and `xauth`.

- **Text size** in the viewer has no effect. Change the scale or font DPI in the desktop's own settings.
- The desktop may show its own first-run dialogs, such as the XFCE panel setup.

## Cinnamon

**Requirements**: `Xvfb` and `xauth`.

- **Text size** in the viewer has no effect.
- Slipstream fixes a [rendering issue](/slipstream/technical/software-rendering/#cinnamon) that made Cinnamon slow without a GPU.

## COSMIC, Sway, Budgie, labwc and niri

**Requirements**: `Xvfb` and `xauth`.

These desktops do not support virtual screens that can be captured. Slipstream runs them nested in a virtual X11 screen. Applications inside still use Wayland.

- Only one screen is supported.
- **Sway, labwc and Budgie** use the `pixman` renderer by default. Set `WLR_RENDERER` to change it.
- **niri** is slower than the others because it redraws the screen about twice for each change.

## Distributions

| Distribution | Notes |
| --- | --- |
| **Fedora** | The package includes an SELinux module. Open the port in `firewalld` |
| **Ubuntu** | Firefox is a snap. It may not start if the user has [another session open](#multiple-sessions-for-one-user) |
| **Debian** | Packages are built on Debian 12, but no desktop has been tested on Debian |
| **Others** | No package is available. [Build from source](/slipstream/technical/building/) and install the files listed in `crates/host/Cargo.toml` |

## Multiple sessions for one user

If the user has no other session, the Slipstream session uses the user's normal systemd services, D-Bus session bus and audio server. Snaps and Flatpaks work.

If the user already has another session, the Slipstream session runs isolated with its own D-Bus session bus and audio server. In this case:

- Snaps and Flatpaks may not start.
- Applications that allow one instance per user, such as Firefox with the same profile, may show an error.
- The log contains `running apart from the user's own session`.
