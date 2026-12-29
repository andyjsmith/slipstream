---
title: Proxmox
description: Connect to VM consoles through a Proxmox VE node.
---

On a Proxmox VE node, Slipstream can share the console of any VM. It works from the boot menu on, with any guest operating system, and needs no software or network in the VM. The Proxmox web console continues to work.

## Set up

Run these commands as root on each node. The second one enables Slipstream for VM 101.

```bash
apt install ./slip-proxmox_VERSION_amd64.deb
```

```bash
slip-proxmox on 101
```

Shut down the VM and start it again. A reboot from inside the VM is not enough, because QEMU must restart with the new options.

`slip-proxmox on` warns about settings that make the console slow or awkward. To check them again later, run `slip-proxmox check 101`.

The viewer also shows a warning sign in its toolbar if the VM's display type or CPU type limits the console. Select it to see the details and the commands that change the settings. The viewer checks the settings the VM was started with. `slip-proxmox check` also looks at the mouse and, for Windows, at Fast Startup and the display driver.

To list the VMs and their status, run `slip-proxmox status`. To disable Slipstream for a VM, run `slip-proxmox off 101`.

If the Proxmox firewall is enabled, allow UDP port 47800 on the node.

To connect, open `slip://NODE/101` in the viewer, or use [Proxima](https://github.com/andyjsmith/proxima) built with libslipstream.

## Access

Users need the `VM.Console` permission for the VM. They log in with their Proxmox account:

| Login | User name | Password |
| --- | --- | --- |
| Proxmox account | `root@pam`, `ann@pve`. `root` means `root@pam` | Account password |
| API token | `ann@pve!name` | Token secret |
| Login ticket, for programs | Account name | Ticket |

Accounts with two-factor authentication must use an API token or a ticket.

The node uses the certificate of the Proxmox web interface. To verify the fingerprint, compare it with the one under *Node > Certificates*.

Connect to the node that the VM is running on. Other nodes reject the connection and return the name of the correct node.

Each VM accepts one viewer at a time. A new viewer replaces the current one.

## Recommended VM settings

| Display | Maximum frame rate | Resizes with the viewer |
| --- | --- | --- |
| VirtIO-GPU (`virtio`) | The VM's [refresh rate](#frame-rate-on-linux), often 60 or 75 Hz. At most about 60 FPS with [Windows](#windows-vms) | Yes, with a guest driver. See [Windows VMs](#windows-vms) |
| Standard VGA, SPICE (`qxl`), and other types | 33 FPS | No |
| VirGL (`virtio-gl`) | Not supported | Not supported |

This command changes the display to VirtIO-GPU and enables Slipstream:

```bash
slip-proxmox on --virtio 101
```

- **Clipboard and files**: requires VirtIO-GPU or a SPICE display, and the SPICE agent in the VM. That is `spice-vdagent` on Linux, which many distributions install by default, and the [SPICE guest tools](https://www.spice-space.org/download.html) on Windows. Text and images are shared, and files can be [dropped on the viewer](/slipstream/viewer/devices/#send-files). On Linux, the agent uses the X11 clipboard, so what is copied in Wayland applications may not be shared.
- **SPICE viewers and noVNC** cannot use the agent while a Slipstream viewer is connected. They get it back about 30 seconds after the viewer disconnects.
- **Audio and microphone**: `slip-proxmox on` adds a sound card for both. Use `--no-sound` to skip it. The [microphone](/slipstream/viewer/devices/#microphone) is off until the user shares it in the viewer.
- **CPU usage**: the node encodes the video, only while a viewer is connected and the screen is changing.
- **Mouse**: keep Proxmox's USB tablet on. Proxmox leaves it out with SPICE displays. Slipstream then adds one while it is in use.

:::caution[Changing the display later]
If you change the display with `qm set` or in the web interface, run `slip-proxmox on 101` again. With `clipboard=vnc`, the mouse otherwise does not work in SPICE viewers. After changing from `clipboard=vnc` to a display such as Standard VGA, the VM otherwise does not start.
:::

### Frame rate on Linux

With recent kernels, such as 6.19 in Fedora 44, a VM with VirtIO-GPU draws at the refresh rate of its virtual monitor.

**QEMU 11.2 or later**: the monitor uses the viewer's frame rate, up to 226 Hz at 1080p. There is nothing to configure. In a test with full-screen changes at 1080p in Fedora 44, the viewer received 160 FPS.

**Older versions**: the refresh rate is 60 or 75 Hz by default, whatever the viewer's setting. `kvm --version` on the node shows the version. The host inside the VM does not have this limit, because it creates its own display.

To add a faster mode with an older version, add this kernel parameter in the VM and restart it. Then select the mode in the VM's display settings, and turn off *Fit the desktop to this window* in the viewer:

```
video=Virtual-1:1920x1080@144
```

In the same test, the viewer received 60 FPS in the 60 Hz mode and 143 FPS in the 144 Hz mode.

### Windows VMs

For daily use, install the [Windows host](/slipstream/host/windows/) inside the VM. The console is limited to about 60 FPS, and there is no way to select a faster mode: the VirtIO-GPU driver does not report a refresh rate, so Windows uses a timer with 64 Hz.

**Fast Startup.** If Windows is shut down and started with Fast Startup, which is on by default, this timer misses many ticks. In a test in Windows 11, the viewer then received 39 FPS, and 57 FPS without Fast Startup. Restarting Windows also helps, but only until the next shutdown.

**Pointer.** By default, the VirtIO-GPU driver paints the mouse pointer into the picture, so it moves with the frame rate and lags. A driver setting lets the viewer draw it instead.

To turn Fast Startup off and let the viewer draw the pointer, run this on the node while the VM is running, then restart Windows:

```bash
slip-proxmox tune 101
```

This needs the QEMU guest agent in Windows, which the [virtio-win](https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/) disk installs, and the option *QEMU Guest Agent* in the VM's settings. Without the agent, run these commands in the VM instead, in PowerShell as administrator:

```powershell
reg add "HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power" /v HiberbootEnabled /t REG_DWORD /d 0 /f
Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ea 0 | ? { (Get-ItemProperty $_.PSPath).DriverDesc -match 'VirtIO GPU' } | % { Set-ItemProperty $_.PSPath HWCursor 1 }
```

**Resizing.** The screen only follows the viewer's window if the driver's resolution service is installed. Insert the virtio-win disk. If it is drive `D:`, run this in the VM, in PowerShell as administrator. For Windows 11, use `w11` instead of `w10`:

```powershell
mkdir C:\vgpu; copy D:\viogpudo\w10\amd64\vgpusrv.exe, D:\viogpudo\w10\amd64\viogpuap.exe C:\vgpu; C:\vgpu\vgpusrv.exe -i
```

Restart Windows afterward.

## Console or host in the VM

For the best performance and up to four screens, install the [Linux](/slipstream/host/linux/) or [Windows](/slipstream/host/windows/) host inside the VM. Use the console for installation, recovery, and VMs where you cannot install software.

VirtIO-GPU is recommended for hosts inside a VM too. These results are for dragging a window at 1080p in Fedora 44 with 4 CPUs and a limit of 165 FPS:

| Desktop | VirtIO-GPU | SPICE (`qxl`) |
| --- | --- | --- |
| KDE | 167 to 174 FPS | Not supported. 74 FPS with [`vgem`](/slipstream/host/linux-desktops/#kde-plasma) |
| GNOME | 170 to 172 FPS | 167 to 171 FPS |
| XFCE | 157 FPS | 153 FPS |

KDE does not support Standard VGA either. On Windows, the Slipstream virtual display replaces the VM's graphics card.

Through the console, a full-page Firefox animation in Fedora KDE with 4 CPUs reached 39 FPS. The limit was the VM's CPU, not the node.

## How it works

QEMU's D-Bus display lets another program on the same computer access a VM's screen, input, clipboard, and audio. Proxmox's QEMU package includes it. `slip-proxmox on` adds these options to `args` in the VM configuration:

```
-display dbus,p2p=yes,audiodev=slipaudio -audiodev dbus,id=slipaudio,…
```

`slip-host` runs as a service on the node. For each login, it checks the user's permission through the Proxmox API, then connects to the VM through its control socket in `/run/qemu-server`. While a viewer is connected, it also takes over the serial port of the VM's SPICE agent.

## Package

`slip-proxmox` is a separate package for Proxmox nodes. It cannot be installed together with `slip-host`. It contains the `slip-host` service, the `slip-proxmox` tool, and the PAM configuration. Set options in `/etc/default/slip-host`, as on [other Linux hosts](/slipstream/host/linux/#options).

Updating the package disconnects all viewers. Running VMs are not affected.

## Limitations

- Live migration ends the connection. Reconnect to the new node. This and multi-node clusters are not tested.
- Printers are not supported, so the setting is grayed out in the viewer. Folders and copied files cannot be sent, only single files. For printers, install the [Linux host](/slipstream/host/linux/) inside the VM and connect to it directly. Windows hosts do not support them yet.
- [USB devices](/slipstream/viewer/devices/#usb-devices) need one free slot for a USB controller, which is added to the VM while a device is attached. To turn them off, add `--no-usb` to `SLIP_OPTIONS`.
- Only one screen is supported.
- Tested on Proxmox VE 9.3 with a Fedora VM. The screen, mouse, microphone, clipboard, files, and USB devices were also tested with a Windows 11 VM. The package should also install on Proxmox VE 8.

## Other QEMU hosts

On a Linux host without Proxmox, add a VM by creating its QEMU control socket at `/etc/slip-host/machines/NAME.qmp`. Connect to it at `slip://HOST/NAME`. Start QEMU with these options:

```
-display dbus,p2p=yes,audiodev=slipaudio -audiodev dbus,id=slipaudio,out.frequency=48000
-chardev socket,id=slip,path=/etc/slip-host/machines/NAME.qmp,server=on,wait=off -mon chardev=slip,mode=control
```

A symbolic link to a socket in another location also works. Only root and members of the `libvirt` group can connect.
