---
title: Performance
description: Recommended VM settings, benchmarks and how to find bottlenecks.
---

## Recommended VM settings

| Setting | Value | Reason |
| --- | --- | --- |
| **CPUs** | 4 or more | Applications, desktop rendering and video encoding all use the CPU |
| **CPU type** | `host` | Generic CPU types hide AVX2, which makes rendering and encoding much slower |
| **Display** | VirtIO-GPU | Required for KDE. Not important for Windows with the virtual display |
| **Memory** | 4 GB or more | Enough for the desktop. Applications may need more |
| **Sound device** | Any (Windows only) | Linux hosts use a virtual output |

In Proxmox:

```bash
qm set 101 --cpu host --cores 4 --vga virtio
```

Shut down the VM and start it again to apply the changes. With the CPU type `host`, live migration only works between nodes with the same CPU model.

Slipstream does not use a GPU for video encoding. If the host has a GPU, the desktop uses it for rendering, and Slipstream's software rendering optimizations are disabled.

## Benchmarks

Measured at 1080p on a VM with 4 CPUs (Intel i7-12700K) and no GPU.

**Dragging a file manager window**, with the viewer limited to 165 FPS:

| Desktop | FPS |
| --- | --- |
| KDE Plasma | 170 |
| GNOME | 161 to 168 |
| XFCE | 157 |
| Windows 10 (limit: 240) | 236 |

**Full-page browser animation**, with the viewer limited to 60 FPS: most Linux desktops reach 50 to 60 FPS. See the [desktop comparison](/slipstream/host/linux-desktops/#comparison). Windows 10 and 11 reach 57 to 60 FPS. This test is more demanding because the browser redraws every pixel.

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
