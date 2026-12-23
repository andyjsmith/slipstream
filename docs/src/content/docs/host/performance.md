---
title: Performance
description: Setting up virtual machines for a smooth desktop, and what limits the speed.
---

## Virtual machines

| | Recommended | Why |
| --- | --- | --- |
| **CPUs** | 4 or more | The desktop draws on them, programs use them, and the video is encoded on them |
| **CPU type** | `host` | The generic types hide AVX2 from the machine, which makes drawing and encoding a good deal slower |
| **Display** | VirtIO-GPU | KDE requires it. For Windows with the virtual display it does not matter |
| **Memory** | 4 GB | For the desktop; more if programs need it |
| **Sound** | Any sound device, for Windows only | Linux gets one from Slipstream |

In Proxmox:

```bash
qm set 101 --cpu host --cores 4 --vga virtio
```

The machine has to be shut down and started again for this. With `host` as the CPU type, a machine can only move live between nodes with the same kind of processor.

Slipstream does not use a graphics card for encoding. If the machine has one that Linux can draw with, the desktop itself becomes faster, and the workarounds for drawing on the CPU stay off.

## What to expect

Measured at 1080p on a virtual machine with 4 CPUs of an Intel i7-12700K and no graphics card.

**Dragging a file manager's window**, with the viewer set to 165 FPS:

| Desktop | FPS |
| --- | --- |
| KDE Plasma | 170 |
| GNOME | 161 to 168 |
| XFCE | 157 |
| Windows 10 (limit 240) | 236 |

**A full-page animation in a browser**, with the viewer set to 60 FPS, is much harder, because the browser draws every pixel anew. Most Linux desktops keep up with 50 to 60 FPS; [this table](/slipstream/host/linux-desktops/#at-a-glance) has each of them. Windows 10 and 11 reach 57 to 60.

## What limits the speed

Start the host with `--stats` to see where the time goes. It writes a line to the [log](/slipstream/host/troubleshooting/#logs) every second while something moves:

```
drawn 61 sent 60 fps | encode ms avg 3.1 p95 4.0 | drawn to shown ms avg 12.4 p95 16.0 | video 14.2 exact 3.5 Mbps of 412
```

| What you see | What it means |
| --- | --- |
| **drawn** is low | The desktop or the program does not draw more. Look at the CPU use on the host. More CPUs help, or a lighter program |
| **drawn** is high, **sent** is low | The viewer, its frame rate setting or the network holds it back |
| **encode** is above 16 ms | The CPU cannot encode 60 frames a second in this size. Use a smaller window or more CPUs |
| **drawn to shown** is much more than **encode** | Time is lost on the network or in the viewer |
| The number after **of** | What the network can carry, as measured, while the bandwidth is automatic |

## Many users on one host

Each desktop costs nothing extra while it stands still, apart from its programs' memory. Count on two to four CPUs for everyone who is working with moving pictures at the same moment. `--fps 60` and `--threads 2` in `SLIP_OPTIONS` keep one user from taking the CPUs of the others.
