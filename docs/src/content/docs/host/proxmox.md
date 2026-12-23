---
title: Proxmox
description: Showing the consoles of virtual machines straight from a Proxmox VE node.
---

Slipstream can show the screen of a virtual machine straight from the Proxmox node: from the boot menu on, for every system, with nothing installed in it and no network needed there. Proxmox's own console keeps working next to it.

## Setting it up

As root on each node:

```bash
apt install ./slip-proxmox_VERSION_amd64.deb
```

```bash
slip-proxmox on 101
```

Then shut the machine down and start it again. Restarting from inside is not enough, because QEMU itself has to start with the new options. `slip-proxmox status` lists what is ready and `slip-proxmox off 101` undoes it.

Connect with the viewer to `slip://NODE/101`, on UDP port 47800, or use [Proxima](https://github.com/andyjsmith/proxima) built with the library.

## Who may connect

Everybody whom Proxmox gives the right `VM.Console` for that machine, with the same account: `root@pam`, `ann@pve`, or an API token as `ann@pve!name` with its secret as the password. A plain `root` means `root@pam`. Programs can use a login ticket. Two-factor accounts need a ticket or a token, because there is no way to type a second factor.

The node shows the certificate of its web interface. The viewer asks on the first connection; compare with the fingerprint under *Node > Certificates* there. Ask for the machine on the node it runs on, since the others only answer with that node's name.

One viewer at a time has a machine. The next one takes over, and the first can take it back.

## Best settings for the machine

| Display | Pictures per second | Follows the window's size |
| --- | --- | --- |
| VirtIO-GPU (`virtio`) | up to the viewer's setting | yes, if the system has the driver |
| Standard VGA, and the other simple ones | 33 at most | no |
| VirGL (`virtio-gl`) | not possible: its pictures never leave the graphics card | |

```bash
qm set 101 --vga virtio,clipboard=vnc
```

- `clipboard=vnc` with `spice-vdagent` running in the machine shares copied text. The agent watches the X11 clipboard, so text copied in a Wayland program may stay inside.
- Sound needs nothing more: `slip-proxmox on` adds a sound card. With `--no-sound` it does not.
- The node encodes the video on its CPUs, only while somebody is watching and something moves.
- A machine that draws on its CPU is usually what limits the speed. We measured 39 FPS for a full-page Firefox animation in Fedora KDE with 4 CPUs, with an idle node.

For the smoothest desktop and up to four screens, install the [Linux](/slipstream/host/linux/) or [Windows](/slipstream/host/windows/) host *inside* the machine instead. The console is for everything else: installing, rescuing, and systems where nothing can be installed.

VirtIO-GPU is the display to choose for that too. Dragging a window at 1080p with a limit of 165 FPS, in Fedora 44 with 4 CPUs:

| Desktop | VirtIO-GPU | SPICE (`qxl`) |
| --- | --- | --- |
| KDE | 167 to 174 FPS | does not work: KWin needs `/dev/dri/renderD*`, which this card does not have. With `modprobe vgem` 74 |
| GNOME | 170 to 172 | 167 to 171 |
| XFCE | 157 | 153 |

KDE does not work with Standard VGA either, for the same reason. In Windows, the host's own display driver takes the place of the card's.

## How it works

QEMU has a built-in "D-Bus display" that hands its screen, input, clipboard and sound to another program on the same computer. Proxmox's own QEMU includes it, so nothing is patched. `slip-proxmox on` adds this to `args` in the machine's configuration, where only root may write:

```
-display dbus,p2p=yes,audiodev=slipaudio -audiodev dbus,id=slipaudio,…
```

`slip-host` runs on the node as a service. For each login it asks Proxmox's API whether the account may use the console, and only then connects to the machine through its control socket in `/run/qemu-server`. It listens on no other port and changes nothing about a running machine.

## The package

`slip-proxmox` is a package of its own for nodes and cannot be installed together with `slip-host`. It has the service `slip-host`, the tool `slip-proxmox` and the PAM rules, and no desktop parts. Options go into `/etc/default/slip-host` as on [other Linux hosts](/slipstream/host/linux/#options). If the Proxmox firewall is on, allow UDP port 47800 to the node.

Updating it closes the consoles that are open in Slipstream, and leaves the machines alone.

## Limits

- Live migration ends the picture. Connect to the new node afterward; that has not been tested, and neither have clusters of several nodes.
- No USB devices, shared folders or file transfer. SPICE has those.
- One screen.
- Tested on Proxmox VE 9.3 with a Fedora machine. The package should also install on Proxmox VE 8.

## Other QEMU hosts

On a computer without Proxmox, a control socket named `/etc/slip-host/machines/NAME.qmp` makes a machine reachable as `slip://HOST/NAME`. It is the socket of a QEMU that was started with options like these:

```
-display dbus,p2p=yes,audiodev=slipaudio -audiodev dbus,id=slipaudio,out.frequency=48000
-chardev socket,id=slip,path=/etc/slip-host/machines/NAME.qmp,server=on,wait=off -mon chardev=slip,mode=control
```

A link to a socket elsewhere works too. There it takes root, or a member of the group `libvirt`, to connect.
