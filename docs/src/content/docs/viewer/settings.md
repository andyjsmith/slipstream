---
title: Settings and monitors
description: Viewer settings, bandwidth options, and multi-monitor use.
---

![A remote desktop with the viewer's toolbar and settings open](../../../assets/settings.png)

The toolbar shows the host's name and connection statistics. It has buttons for Ctrl+Alt+Del, settings, multiple monitors (if you have more than one), full screen, and disconnect. In full screen, move the mouse to the top edge to show the toolbar. Select the pin to keep it visible.

The settings have three tabs: **Display**, **Devices**, and **USB**. Changes apply immediately, and only to this connection. When you disconnect, your defaults are back.

## Your defaults

Every connection starts with your defaults. For example, you can always share the microphone, or always resize the desktop to the window, even if the computer has a real monitor.

- **On the connect page**, select **Settings...** and change what you want. Changes are saved immediately.
- **While connected**, select **Always use these** at the bottom of the settings to save the current settings as your defaults.

To use different settings for a host, save them to a [connection file](/slipstream/viewer/connecting/#connection-files).

## All settings

| Setting | Description | Default |
| --- | --- | --- |
| **Optimize for** | See [Performance modes](#performance-modes) | Highest frame rate |
| **Desktop size** | See [Desktop size](#desktop-size) | Automatic |
| **Frame rate** | Maximum frame rate. "As fast as possible" uses the host's limit, which is 240 by default | 60 |
| **Text size** | Display scale of the remote desktop. "Like this display" matches your local display. "Set on the desktop" keeps the remote setting. See the [supported desktops](/slipstream/host/linux-desktops/#comparison) | Like this display |
| **Use all displays** | See [Multiple monitors](#multiple-monitors) | Off |
| **Hardware decoding** | Decodes the video on the graphics card, which is faster and uses less CPU time. Grayed out if the card or its driver cannot do it. Turn it off if the picture has errors | On |
| **Quality**, under **Advanced** | Video quality from 1 to 100. Applies to moving content | 75 |
| **Bandwidth**, under **Advanced** | See [Bandwidth](#bandwidth) | Automatic |
| **Sharpen still areas**, under **Advanced** | Sends lossless pixels for areas that stopped changing | On |
| **Sound** | Plays audio from the host. The volume keys then change only the volume of your own computer | On |
| **Clipboard** | Shares copied text, images, and files in both directions. See [Copy and paste](/slipstream/viewer/devices/#copy-and-paste) | On |
| **Lock mouse in games** | See [Games](/slipstream/viewer/keys-and-mouse/#games) | On |
| **Microphone**, **Camera**, **Print here**, **USB** | See [Devices](/slipstream/viewer/devices/#devices). Grayed out if the host does not support them | Off |

:::note
The toolbar shows 0 FPS when nothing on the desktop is changing. This is normal.
:::

## Desktop size

- **Automatic**: a computer with a real monitor keeps its resolution and scale. Everything else, such as VMs and new virtual sessions, is resized to match the window.
- **Always resize**: the desktop always matches the window, even if the computer has a real monitor.
- **Never resize**: the desktop always keeps its resolution and scale.

If the desktop keeps its size, the picture is scaled to the window, and **Text size** has no effect. If the computer has several monitors, you see the main one. In full screen on [multiple monitors](#multiple-monitors), you see as many as you use here.

When you disconnect, the computer's monitors get their own resolution back.

## Performance modes

- **Highest frame rate**: uses the CPU time and bandwidth it needs.
- **Low CPU use**: less work for the host. The frame rate is limited to 60 FPS, and Linux desktops draw no more frames than you set in **Frame rate**. For even less CPU usage, set it to 30.
- **Low bandwidth**: for slow connections. The host spends more CPU time on each frame to make it smaller. The frame rate is limited to 60 FPS.

## Bandwidth

- **Automatic**: the host measures the available bandwidth and uses up to 80 % of it. If bandwidth is low, it reduces the frame rate. Recommended for most networks.
- **A fixed value**: the maximum bitrate for video. A value above the network's capacity increases latency.
- **No limit**: uses the host's limit, which is 500 Mbps by default.

Lossless pixels cause short bandwidth peaks when a large area stops changing. Turn them off to reduce total bandwidth.

## Multiple monitors

You can use up to four monitors.

1. Turn on **Use all displays**. The settings show a map of your monitors.
2. Select a monitor on the map to include or exclude it.
3. Press **Ctrl+Alt+Enter** to enter full screen.

The remote desktop gets one screen for each monitor, in the same arrangement.

Multiple monitors are not available for:

- COSMIC, Sway, labwc, niri, and Budgie sessions on Linux
- [Existing local X11 sessions](/slipstream/host/local-desktop/)
- Proxmox VM consoles
- Windows hosts without the [virtual display](/slipstream/host/windows/#virtual-display)

## Configuration files

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\slip-viewer` |
| Linux | `~/.config/slip-viewer` |
| macOS | `~/Library/Application Support/slip-viewer` |

- `settings.txt` contains the settings.
- `hosts.txt` contains the known hosts.
- `passwords.txt` lists the accounts with a [saved password](/slipstream/viewer/connecting/#saved-passwords). The passwords are in the system's password store.

Delete the files to reset the viewer.
