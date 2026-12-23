---
title: Settings and screens
description: What each setting of the viewer does, and how to use several displays.
---

![A remote desktop with the viewer's bar and its settings open](../../../assets/settings.png)

The bar above the desktop shows the host's name and the current speed. In full screen it slides in when the mouse touches the top edge; the pin keeps it there. From right to left, its buttons disconnect, switch full screen, use several displays (if this computer has more than one), open the settings, and press Ctrl+Alt+Del on the host.

Settings apply at once and are remembered for all hosts.

| Setting | What it does | Default |
| --- | --- | --- |
| **Frame rate** | The most frames a second. "As fast as possible" takes what the host allows, usually 240 | 60 |
| **Quality** | How sharp the picture is *while things move*, from 1 to 100. It does not matter for what holds still if exact pixels are on | 75 |
| **Bandwidth** | See below | Automatic |
| **Text size** | How large the remote desktop draws things. "Like this display" matches the computer you sit at, "Set on the desktop" leaves it alone. GNOME, KDE and Windows hosts follow it; X11 desktops do not | Like this display |
| **Sharpen still areas to exact pixels** | Sends whatever stopped moving again without any loss | On |
| **Play sound** | | On |
| **Share the clipboard** | Text in both directions | On |
| **Fit the desktop to this window** | The remote desktop changes its size along with the window. When off, the picture is scaled to fit | On |
| **Lock the mouse in games** | See [Keys and mouse](/slipstream/viewer/keys-and-mouse/#games) | On |
| **Use several displays in full screen** | See below | Off |

:::note
**0 FPS is normal** when nothing moves. A still desktop sends nothing at all.
:::

## Bandwidth

- **Automatic**: the host measures what the network can do and stays a little below that. On a slow line you get fewer, better frames instead of a picture that lags behind. This is right for nearly everyone.
- **A number**: the most to use, whatever the network can do. Use it to leave room for others. Setting more than the line can carry makes the picture late.
- **No limit**: as much as the host allows, 500 Mbps unless its administrator changed that. For fast local networks.

Exact pixels make short peaks when a large area comes to rest. Turn them off if every bit counts.

## Several displays

A desktop can have up to four screens.

1. Turn on **Use several displays in full screen**. The settings show a map of your displays.
2. Click a display to use it or leave it out. New displays are used unless you leave them out.
3. Press **Ctrl+Alt+Enter**.

Each display becomes a screen of the remote desktop, with the same arrangement as here, so windows can be dragged across.

It is not possible everywhere. The settings then say why:

- COSMIC, Sway, labwc and niri run as one screen on Slipstream hosts.
- An X11 desktop that was [taken over](/slipstream/host/local-desktop/) has the one picture its monitor had.
- The console of a virtual machine on Proxmox is one screen.
- Windows hosts need the [virtual display](/slipstream/host/windows/#the-virtual-display).

## Where the viewer keeps its files

`settings.txt` and `hosts.txt` are in:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\slip-viewer` |
| Linux | `~/.config/slip-viewer` |
| macOS | `~/Library/Application Support/slip-viewer` |

Both are plain text. Deleting them resets the viewer. Passwords are never saved.
