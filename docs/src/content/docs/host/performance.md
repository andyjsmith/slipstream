---
title: Performance
description: Recommended VM settings, benchmarks and how to find bottlenecks.
---

## Recommended VM settings

| Setting | Value | Reason |
| --- | --- | --- |
| **CPUs** | 4 or more | Applications, desktop rendering and video encoding all use the CPU |
| **CPU type** | `host` (Proxmox and other QEMU/KVM hypervisors) | Generic CPU types hide AVX2, which makes rendering and encoding much slower |
| **Display** | VirtIO-GPU (Proxmox and other QEMU/KVM hypervisors) | Required for KDE. Not important for Windows with the virtual display |
| **Memory** | 4 GB or more | Enough for the desktop. Applications may need more |
| **Sound device** | Any (Windows only) | Linux hosts use a virtual output |

In Proxmox:

```bash
qm set 101 --cpu host --cores 4 --vga virtio
```

Shut down the VM and start it again to apply the changes. With the CPU type `host`, live migration only works between nodes with the same CPU model.

Slipstream does not use a GPU for video encoding. For game streaming, [other software](/slipstream/start/overview/#when-to-use-slipstream) is a better choice. If the host has a GPU, the desktop uses it for rendering, and Slipstream's software rendering optimizations are disabled.

## Comparison with RDP and VNC

All protocols shared the same session on the same VM, at 1920×1080, without a GPU. The numbers are frames that appeared on the viewer's screen, not frames that the host sent.

**Dragging a window.** Higher is better for FPS, lower is better for everything else.

| Host | Protocol | FPS | Delay behind the mouse | Bandwidth | CPU usage of the VM |
| --- | --- | --- | --- | --- | --- |
| Windows 10 | **Slipstream** | **110** | 28 ms | 30 Mbps | 58 % |
| | RDP | 32 | 13 ms | 7 Mbps | 36 % |
| | RDP, 60 FPS setting | 45 | 35 ms | 9 Mbps | 41 % |
| | VNC (TightVNC) | 27 | 55 ms | 38 Mbps | 62 % |
| Fedora 44, XFCE | **Slipstream** | **105** | 31 ms | 6 Mbps | 45 % |
| | RDP (xrdp) | 58 | 34 ms | 4 Mbps | 23 % |
| | VNC (TigerVNC) | 60 | 35 ms | 136 Mbps | 24 % |
| | VNC (TigerVNC), 240 FPS limit | 104 | 22 ms | 231 Mbps | 28 % |

**Full-screen video**, 1080p at 60 FPS. Every pixel changes in every frame. The video player also uses the VM's CPUs.

| Host | Protocol | FPS | Bandwidth | CPU usage of the VM |
| --- | --- | --- | --- | --- |
| Windows 10 | **Slipstream** | **42** | 4 Mbps | 89 % |
| | RDP | 28 | 29 Mbps | 80 % |
| | RDP, 60 FPS setting | 29 | 31 Mbps | 78 % |
| | VNC (TightVNC) | 12 | 52 Mbps | 89 % |
| Fedora 44, XFCE | **Slipstream** | **60** | 4 Mbps | 36 % |
| | RDP (xrdp) | 56 | 21 Mbps | 40 % |
| | VNC (TigerVNC) | 45 | 144 Mbps | 29 % |
| | VNC (TigerVNC), 240 FPS limit | 55 | 176 Mbps | 31 % |

What the numbers show:

- Slipstream has the highest frame rate for video. For dragging windows on Windows, it is more than twice as fast as RDP and VNC.
- TigerVNC with a raised limit drags windows as fast as Slipstream on Linux and with less delay, but needs almost 40 times the bandwidth. This works on a fast wired network only.
- Slipstream uses more CPU time than RDP and VNC while dragging, and more bandwidth than RDP.
- Windows RDP has the lowest delay behind the mouse in its default setting, at about 30 FPS.
- Results depend on the CPU. Compare the protocols with each other rather than with other computers.

### Test setup

| | |
| --- | --- |
| **Physical computer** | Intel Core i7-12700K, 32 GB of memory, Windows with WSL 2. The VMs ran in QEMU/KVM inside WSL 2 |
| **VM** | 4 CPUs (type `host`, using 8 hardware threads of the performance cores), 4 GB of memory (Windows: 5 GB), VirtIO-GPU, no 3D |
| **Viewer** | On the same computer, on 8 other hardware threads. X11 screen of 1920×1080 without a GPU, so decoding and drawing also used the CPU |
| **Network** | Virtual network between VM and viewer (VirtIO with vhost), not limited, less than 1 ms |
| **Windows** | Windows 10 Enterprise 22H2 (19045), standard desktop effects |
| **Linux** | Fedora 44, XFCE 4.20 on X11, compositing on |
| **Slipstream** | 0.1.0, quality 75, viewer limit 240 FPS, automatic bandwidth |
| **Windows RDP** | Built-in server, FreeRDP 3.34 client, H.264 (AVC420), LAN profile, all visual effects on. *60 FPS setting* is `DWMFRAMEINTERVAL=15` in the registry |
| **xrdp** | 0.10.7 with H.264 (x264), same client and settings as Windows RDP. A shorter `h264_frame_interval` made no clear difference |
| **TightVNC** | 2.8.87 server with standard settings |
| **TigerVNC** | 1.16.2 server and viewer. The standard limit is 60 FPS. The other row uses `-FrameRate 240` |

How it was measured:

- A program moved the mouse about 900 times per second and read one row of the viewer's screen about 2000 times per second. Each new position of the window's edge counts as one frame.
- *Delay behind the mouse* is the median time between the mouse being at a position and the window appearing there.
- In the video, a dark bar moves across the picture. Each new position counts as one frame.
- Each value is the median of 5 runs of 10 seconds. The protocols took turns.

Other protocols and clients were not measured. Microsoft's own RDP client may give different results than FreeRDP.

## Benchmarks

The following numbers show how fast each desktop can be. They were measured at 1080p on a VM with 4 CPUs (Intel i7-12700K) and no GPU, with a test client that receives the video without showing it.

**Dragging a file manager window**, limited to 165 FPS:

| Desktop | FPS |
| --- | --- |
| KDE Plasma | 170 |
| GNOME | 161 to 168 |
| XFCE | 157 |

**Full-page browser animation**, limited to 60 FPS: most Linux desktops reach 50 to 60 FPS. See the [desktop comparison](/slipstream/host/linux-desktops/#comparison). This test is more demanding because the browser redraws every pixel.

## Find the bottleneck

Start the host with `--stats`. It writes a line to the [log](/slipstream/host/troubleshooting/#logs) every second while the screen is changing:

```
drawn 61 sent 60 fps | encode ms avg 3.1 p95 4.0 | drawn to shown ms avg 12.4 p95 16.0 | video 14.2 exact 3.5 Mbps of 412
```

| Value | Meaning |
| --- | --- |
| **drawn** is low | The desktop or application renders slowly. Check CPU usage on the host and add CPUs if needed |
| **drawn** is high, **sent** is low | The viewer, its frame rate limit or the network is the bottleneck |
| **encode** is above 16 ms | The CPU cannot encode 60 FPS at this resolution. Reduce the resolution or add CPUs |
| **drawn to shown** is much higher than **encode** | The network or the viewer adds latency |
| The number after **of** | Measured network bandwidth in Mbps, if bandwidth is automatic |

## Multiple users

Idle desktops use no CPU time for encoding. Plan for two to four CPUs per active user. To limit CPU usage per user, set `--fps 60` and `--threads 2` in `SLIP_OPTIONS`.
