---
title: macOS host
description: Install the host on a Mac, and what it can and cannot do.
---

The macOS host is new and has only been tested on one Mac, with an Intel processor and macOS 15. It requires macOS 13 or newer.

## Install

1. Open `slip-host-….dmg` and drag **Slipstream Host** to **Applications**.
2. Open it. The app is not signed by Apple, so macOS blocks it the first time. Allow it in **System Settings > Privacy & Security**, then open it again.
3. In **System Settings > Privacy & Security**, allow **Slipstream Host** under **Screen & System Audio Recording** and under **Accessibility**. Without the second one, viewers see the desktop but cannot use the mouse and keyboard.

The host now starts whenever you log in. To stop that, open the app again and choose **Turn Off**. Its log is `~/Library/Logs/slip-host.log`.

Connect with the name and password of your account on the Mac. Only the user who is logged in at the Mac can connect.

macOS may ask for both permissions again after an update.

## Displays

Each viewer gets virtual displays in its own size, up to four. Full-screen motion is much faster that way than at the full resolution of a Retina display. They rely on a part of macOS that Apple does not document, so an update of macOS can break them. The host then shares the Mac's own display.

While a viewer is connected, the Mac's own display is black. After the viewer leaves, the Mac is locked. With `--keep-screen`, the display shows what the viewer does and the Mac is not locked. With `--fixed-size`, the host shares the Mac's own display at its own size.

## Not available

- Connecting before somebody has logged in at the Mac
- USB devices, microphones, cameras, and printers of the viewer
- Turning Control into Command: the Windows key acts as Command
