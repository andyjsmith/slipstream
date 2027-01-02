---
title: Quick start
description: Install a host and a viewer, and make the first connection.
---

Install the host on the remote computer and the viewer on your local computer. Download both from [Releases](https://github.com/andyjsmith/slipstream/releases).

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

Run `slip-host-…-setup.exe` and leave all components selected. The installer is not signed yet, so Windows shows a warning. Select **More info**, then **Run anyway**.

The host runs as a service and starts automatically. For details, see [Linux hosts](/slipstream/host/linux/) and [Windows hosts](/slipstream/host/windows/).

:::tip[Virtual machines]
On Proxmox and other QEMU/KVM hypervisors, set the virtual graphics card to **VirtIO-GPU**. KDE requires it there. See [Performance](/slipstream/host/performance/).
:::

## 2. Open the port

The host uses **UDP port 47800**. The Windows installer adds a firewall rule for it. On Linux, open the port if a firewall is enabled:

```bash
# Fedora
sudo firewall-cmd --permanent --add-port=47800/udp && sudo firewall-cmd --reload
```

```bash
# Ubuntu with ufw
sudo ufw allow 47800/udp
```

## 3. Install the viewer

| System | File | Notes |
| --- | --- | --- |
| Windows | `slip-viewer-…-setup.exe` | Use the file with `arm64` in its name for Windows on Arm. Not signed yet |
| Fedora | `slip-viewer-….rpm` | `x86_64` for Intel and AMD, `aarch64` for Arm |
| Debian 12, Ubuntu 22.04 and newer | `slip-viewer_….deb` | `amd64` for Intel and AMD, `arm64` for Arm |
| Other Linux distributions | `slip-viewer-….AppImage` | Make it executable before running it |
| macOS | `slip-viewer-….dmg` | Use `arm64` for Apple silicon and `x86_64` for Intel. Not signed yet: allow it under *System Settings > Privacy & Security*. Also allow it to find devices on your local network when macOS asks |

```bash
# Fedora
sudo dnf install ./slip-viewer-*.rpm
```

```bash
# Debian and Ubuntu
sudo apt install ./slip-viewer_*.deb
```

```bash
# Other distributions
chmod +x slip-viewer-*.AppImage && ./slip-viewer-*.AppImage
```

## 4. Connect

![The connect page, with fields for the computer, user name, and password](../../../assets/connect.png)

1. Enter the host's name or IP address.
2. Enter the user name and password of an account on the host. Slipstream does not have its own accounts.
3. On the first connection, the viewer shows the host's fingerprint. [Verify it](/slipstream/viewer/connecting/#verify-the-host) if you do not trust the network, then select **Connect**.

On a Linux host, you get your open desktop session, or a new one if you have none. On a Windows host, you get the console session, including the login screen.

If the connection fails, see [viewer troubleshooting](/slipstream/viewer/troubleshooting/) or [host troubleshooting](/slipstream/host/troubleshooting/).
