---
title: Phones and tablets
description: Install and use the viewer on Android, iPhone, and iPad.
---

The apps are viewers only. A phone or tablet cannot be a host.

:::note
The apps are new. The Android app has been tested on one phone and in the emulator, and the iOS app only in the simulator.
:::

## Install on Android

The app requires Android 9 or newer.

1. Download `slipstream-….apk` from the [releases](https://github.com/andyjsmith/slipstream/releases) on the device.
2. Open the file, and allow the installation from this source.

If an update does not install, remove the old version first. This happens when the two were signed with different keys. It also removes the saved computers.

## Install on iPhone and iPad

The app requires iOS 17 or newer. Apple's devices only run apps that are signed by a developer. The release contains `slipstream-…-unsigned.ipa`, which you sign yourself:

- With a tool such as [AltStore](https://altstore.io) or [Sideloadly](https://sideloadly.io), and your own Apple account. With a free account, Apple limits this to seven days, after which the app has to be signed again.
- With Xcode on a Mac, see [Building from source](/slipstream/technical/building/#phones-and-tablets).

## Connect

Tap **Add**, and enter the name or address of the host. Everything else is optional. Saved passwords are kept in the device's secure storage.

Links that begin with `slip://` open in the app.

## Touch

| | Touchpad | Direct |
| --- | --- | --- |
| Move the pointer | Drag one finger | |
| Click | Tap | Tap the place |
| Double-click | Tap twice | Tap twice |
| Right-click | Tap with two fingers | Hold until it buzzes, then lift. Or tap with two fingers |
| Middle-click | Tap with three fingers | Tap with three fingers |
| Drag | Tap, then drag. Or hold until it buzzes, then drag | Hold until it buzzes, then drag |
| Scroll | Drag two fingers | Drag one finger |
| Zoom | Pinch | Pinch |
| Move the zoomed picture | Move the pointer to the edge | Drag two fingers |

**Touchpad** is the default. The menu switches between the two. To open it, tap the button at the top of the screen. You can drag this button out of the way.

A mouse works as it does on a computer.

## Desktop size

A computer with a real monitor keeps its resolution. Everything else, such as VMs, gets the size of your device. **Desktop size** in the menu changes this for one computer, and the app remembers it. The app's settings have the default for all others:

- **Automatic**: as described above.
- **Always resize**: the desktop always gets the size of your device, even if the computer has a real monitor.
- **Never resize**: the desktop always keeps its resolution and scale.

## Keyboard

**Keyboard** in the menu opens the on-screen keyboard, with a row for keys that phones do not have. Scroll the row sideways for more of them. **Ctrl**, **Alt**, **Shift**, and **Win** stay pressed until the next key.

The on-screen keyboard types with the positions of the US layout. Set the remote desktop to a US layout, or some characters come out wrong. Characters without a key on that layout, such as é, can only be pasted.

Hardware keyboards send key positions, as on a [computer](/slipstream/viewer/keys-and-mouse/#keyboard-layouts). Android and iOS keep some shortcuts for themselves, such as the Windows key on Android. Use **Win** in the row instead.

## Files, clipboard, and microphone

- **Clipboard**: text and images, in both directions. iOS asks before the app may read what you copied. To stop the question, allow **Paste from Other Apps** in the system's settings for Slipstream.
- **Files**: **Send files** in the menu sends them to the downloads on the remote desktop. When you copy files on the remote desktop, the app offers to save them.
- **Microphone**: the menu shares it, on hosts that support this.

## In the background

On Android, the connection and the sound continue for ten minutes while another app is in front. On iOS, the system stops the app after a few seconds. In both cases, the app connects again when you return.

While the app is not visible, the host does not send pictures.

## Missing

- More than one monitor
- USB devices and printers
- Mouse locking for games
- Video decoding by the graphics processor on Android
