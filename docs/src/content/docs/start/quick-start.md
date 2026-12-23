---
title: Quick start
description: Install a host and a viewer, and make the first connection.
---

You need a host on the computer you want to use and a viewer on the one you sit at. Get both from [Releases](https://github.com/andyjsmith/slipstream/releases).

## 1. Install the host

### Fedora

```bash
sudo dnf install ./slip-host-*.rpm
```

### Debian and Ubuntu

```bash
sudo apt install ./slip-host_*.deb
```

### Windows

Run `slip-host-…-setup.exe` and keep all components selected. The installer is not signed, so Windows warns about it: choose *More info*, then *Run anyway*.

The host starts right away, and again with every start of the computer. Each has a page with the details: [Linux](/slipstream/host/linux/), [Windows](/slipstream/host/windows/).

:::tip[Virtual machines]
Set the virtual graphics card to **VirtIO-GPU**. KDE does not work without it, and other desktops are at their best with it. See [Performance](/slipstream/host/performance/).
:::

## 2. Open the port

The host listens on **UDP port 47800**. The Windows installer opens it. On Linux, open it if a firewall is active:

```bash
# Fedora
sudo firewall-cmd --permanent --add-port=47800/udp && sudo firewall-cmd --reload
```

```bash
# Ubuntu, if ufw is on
sudo ufw allow 47800/udp
```

## 3. Install the viewer

| System | File | |
| --- | --- | --- |
| Windows | `slip-viewer-…-setup.exe` | Not signed, like the host |
| Linux | `slip-viewer-…-x86_64.AppImage` | Make it executable, then start it |
| macOS | `slip-viewer-….dmg` | `arm64` for Apple's processors, `x86_64` for Intel. Not signed: allow it under *System Settings > Privacy & Security* |

```bash
chmod +x slip-viewer-*.AppImage && ./slip-viewer-*.AppImage
```

## 4. Connect

![The viewer's first page, with fields for the computer, user name and password](../../../assets/connect.png)

1. Enter the computer's name or address.
2. Enter the user name and password of an account **on that computer**. There is no separate Slipstream account.
3. The first time, the viewer shows the host's identity. [Compare it](/slipstream/viewer/connecting/#the-first-connection) if you do not trust the network in between, then choose **Connect**.

On Linux you get the desktop you have open at that computer, or a new one if there is none. On Windows you get what is on its screen, including the login screen.

If something goes wrong, see [troubleshooting for the viewer](/slipstream/viewer/troubleshooting/) or [for the host](/slipstream/host/troubleshooting/).
