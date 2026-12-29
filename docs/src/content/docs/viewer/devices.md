---
title: Clipboard, files, and devices
description: Copy and send files, and use the local microphone, printer, and USB devices on the remote desktop.
---

| | Linux hosts | Windows hosts | Proxmox VM consoles |
| --- | --- | --- | --- |
| Copy text and images | Yes | Yes | Yes, with an agent in the VM |
| Copy files | Yes | Yes | No |
| Send files | Yes | Yes | Yes, with an agent in the VM. No folders |

## Copy and paste

Copy on one side and paste on the other, in both directions. This works for text, images, files, and folders.

Copied files are sent right away, not when you paste them, so a large copy needs a moment before you can paste it. The limit is 512 MB, and 64 MB for an image. For more, [send the files](#send-files).

To turn this off, clear **Share the clipboard** in the viewer's settings.

- **Copied files** from the other side are kept in a temporary folder, on Linux in `~/.cache/slipstream/copied`, on macOS in `~/Library/Caches/slipstream/copied`, and on Windows in `%LOCALAPPDATA%\Slipstream\copied`. Only the last two copies are kept. After a day, they are deleted at the next copy.
- **GNOME hosts**: images from X11 programs are not shared, because of a bug in GNOME. Images from Wayland programs are.

## Send files

Drop files or folders on the viewer's window, or select **Send files...** in the toolbar's settings. They arrive in the `Downloads` folder of the remote user. There is no size limit.

The viewer shows the progress and can cancel. Incomplete files are deleted. Video and input have priority, so the desktop stays usable during a transfer.

To get files from the remote desktop, copy them there and paste them here.

In a [Proxmox VM console](/slipstream/host/proxmox/#recommended-vm-settings), the agent in the VM decides where files go. That is usually the `Downloads` folder on Linux and the desktop on Windows.

## Devices

All of these are off by default. To turn them on, connect to a host and open the settings in the toolbar (**Ctrl+Alt+M**). The options are below the monitor options, and are grayed out if the host does not support them:

| | Linux hosts | Windows hosts | Proxmox VM consoles |
| --- | --- | --- | --- |
| Microphone | Yes | No | Yes |
| Printers | Yes, with CUPS | No | No |
| USB devices | Yes, if the administrator allows it | No | Yes |

Windows hosts need signed drivers for these features, which Slipstream does not have.

## Microphone

1. Turn on **Share the microphone** in the viewer.
2. In the remote program, select the microphone **Slipstream microphone**. It is usually selected automatically.

In a [Proxmox VM console](/slipstream/host/proxmox/), the microphone is the input of the sound card that `slip-proxmox on` adds. Nothing needs to be installed in the VM. Windows calls it **Line In (High Definition Audio Device)**.

The viewer records only while a program on the remote desktop is recording. A red microphone in the toolbar shows when it does. The sound is not compressed and uses about 1.5 Mbps.

- **Windows**: allow desktop apps to use the microphone under **Settings → Privacy → Microphone**.
- **macOS**: the system asks for permission the first time.

## Printers

1. Set **Print here** in the viewer:
   - **On the default printer** prints without asking.
   - **Open as PDF** opens each document in your PDF viewer. Select a printer there.
2. On the remote desktop, print to the printer **Slipstream**.

The host adds this printer when the service starts, if CUPS is running. If no viewer with a printer is connected, the document stays on hold in the queue. Connect, then release it with `lp -i JOB -H resume`.

Paper size, orientation, and copies are chosen on the remote desktop. Other printer options, such as trays and two-sided printing, use the defaults of the local printer. The size limit is 512 MB for each document.

## USB devices

Slipstream connects USB devices with USB/IP, which is part of the Linux kernel. The local computer needs a USB/IP server. A Linux host needs the kernel module `vhci-hcd`.

In a [Proxmox VM console](/slipstream/host/proxmox/), the device is plugged into the VM. This is on by default, and nothing needs to be installed on the node or in the VM.

:::caution
An attached USB device is handled by the host's kernel and its drivers, as if someone had plugged it in at the computer. Only allow this if you trust all users with that.
:::

**On a Linux host**, add `--usb` to `SLIP_OPTIONS` in `/etc/default/slip-host` and restart the service:

```bash
sudo systemctl restart slip-host
```

On Ubuntu, the kernel module may be in the package `linux-modules-extra-$(uname -r)`. Fedora includes it in `kernel-modules-extra`.

**On a Windows computer with the viewer**, install [usbipd-win](https://github.com/dorssel/usbipd-win). Then share a device once, as administrator:

```powershell
usbipd list
usbipd bind --busid 1-4
```

**On a Linux computer with the viewer**, install `usbip`, then start its server and share a device:

```bash
sudo modprobe usbip-host && sudo usbipd -D
```

```bash
usbip list -l
```

```bash
sudo usbip bind -b 1-4
```

Then connect with the viewer, open the settings and select the device under **USB devices**. The local computer cannot use the device while it is attached. Clear the checkbox to get it back. `--usb 1-4` attaches a device when the viewer starts.

- Serial adapters, security keys, and similar devices belong to the user who attached them. Disks are handled by the desktop, which may ask for an administrator's password to mount them.
- Eject a disk on the remote desktop before you clear the checkbox or disconnect, then wait a few seconds. USB/IP resets the device when it is released, and some USB drives lose the last second of writes when that happens.
- Devices that need constant timing, such as webcams and sound cards, may not work well over slow networks.
- The macOS viewer does not support USB devices, because there is no USB/IP server for macOS.

:::caution
usbipd accepts connections from the network without a password. Block TCP port 3240 in the local firewall. Slipstream connects to it only from the same computer.
:::
