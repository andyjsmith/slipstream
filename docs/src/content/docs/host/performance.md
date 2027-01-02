---
title: Performance
description: Recommended VM settings, benchmarks, and how to find bottlenecks.
---

## Recommended VM settings

| Setting | Value | Reason |
| --- | --- | --- |
| **CPUs** | 4 or more | Applications, desktop rendering, and video encoding all use the CPU |
| **CPU type** | `host` (Proxmox and other QEMU/KVM hypervisors) | Generic CPU types hide AVX2, which makes rendering and encoding much slower |
| **Display** | VirtIO-GPU (Proxmox and other QEMU/KVM hypervisors) | Required for KDE. Not important for Windows with the virtual display |
| **Memory** | 4 GB or more | Enough for the desktop. Applications may need more |
| **Sound device** | Any (Windows only) | Linux hosts use a virtual output |

In Proxmox:

```bash
qm set 101 --cpu host --cores 4 --vga virtio
```

Shut down the VM and start it again to apply the changes. With the CPU type `host`, live migration only works between nodes with the same CPU model.

## Hosts with a GPU

If the host has a GPU, the desktop uses it for rendering, and Slipstream uses it for [video encoding](/slipstream/technical/video/#on-the-gpu). This halves the CPU usage of the host, and frame rates stay higher while programs use the CPU.

| GPU | Linux | Windows |
| --- | --- | --- |
| NVIDIA | Yes, with NVIDIA's driver | Yes |
| Intel | Yes, with a VA-API driver | Yes, with Intel's driver |
| AMD | Yes, with a VA-API driver | No, uses the CPU |

On Linux, `vainfo` lists what the driver supports. It needs an `EncSlice` or `EncSliceLP` entry for `VAProfileH264High`. Install the driver if it is missing:

- **Debian and Ubuntu**: `va-driver-all`, which the packages for Linux hosts and [Proxmox nodes](/slipstream/host/proxmox/) recommend.
- **Fedora with an Intel GPU**: `intel-media-driver` from [RPM Fusion](https://rpmfusion.org/), if `libva-intel-media-driver` has no H.264.
- **Fedora with an AMD GPU**: `mesa-va-drivers-freeworld` from RPM Fusion. Fedora's own driver has no H.264.

The host's log shows the choice, as `encoding on the graphics card` or `encoding on the processor`. To encode on the CPU, use [`--encoder cpu`](/slipstream/host/options/#limits-and-features).

## Comparison with RDP and VNC

For each host, all protocols ran on the same VM with the same desktop, at 1920×1080, without a GPU. The numbers are frames that appeared on the viewer's screen, not frames that the host sent.

**Dragging a window.** Higher is better for FPS, lower is better for everything else.

| Host | Protocol | FPS | Delay behind the mouse | Bandwidth | CPU usage of the VM |
| --- | --- | --- | --- | --- | --- |
| Windows 11 | **Slipstream** | **195** | 13 ms | 52 Mbps | 86 % |
| | RDP | 63 | 17 ms | 14 Mbps | 52 % |
| | VNC (TightVNC) | 21 | 67 ms | 34 Mbps | 64 % |
| Fedora 44, GNOME | **Slipstream** | **163** | 8 ms | 19 Mbps | 43 % |
| | RDP (GNOME Remote Desktop) | 56 | 23 ms | 91 Mbps | 56 % |
| | VNC (TigerVNC) | 43 | 28 ms | 99 Mbps | 62 % |
| Fedora 44, KDE Plasma | **Slipstream** | **188** | 10 ms | 35 Mbps | 70 % |
| | RDP (KRDP) | 39 | 41 ms | 7 Mbps | 66 % |
| | VNC (TigerVNC) | 34 | 38 ms | 81 Mbps | 70 % |
| Fedora 44, XFCE | **Slipstream** | **191** | 12 ms | 19 Mbps | 52 % |
| | RDP (xrdp) | 58 | 34 ms | 4 Mbps | 23 % |
| | VNC (TigerVNC) | 103 | 22 ms | 229 Mbps | 28 % |
| | VNC (TightVNC) | 463 | 3 ms | 9 Mbps | 33 % |

**Full-screen video**, 1080p at 60 FPS. Every pixel changes in every frame. The video player also uses the VM's CPUs.

| Host | Protocol | FPS | Bandwidth | CPU usage of the VM |
| --- | --- | --- | --- | --- |
| Windows 11 | **Slipstream** | **50** | 15 Mbps | 99 % |
| | RDP | 34 | 31 Mbps | 96 % |
| | VNC (TightVNC) | 9 | 33 Mbps | 94 % |
| Fedora 44, GNOME | **Slipstream** | **60** | 3 Mbps | 44 % |
| | RDP (GNOME Remote Desktop) | 54 | 110 Mbps | 73 % |
| | VNC (TigerVNC) | 46 | 150 Mbps | 57 % |
| Fedora 44, KDE Plasma | **Slipstream** | **60** | 3 Mbps | 44 % |
| | RDP (KRDP) | 39 | 20 Mbps | 64 % |
| | VNC (TigerVNC) | 56 | 181 Mbps | 64 % |
| Fedora 44, XFCE | **Slipstream** | **60** | 3 Mbps | 39 % |
| | RDP (xrdp) | 56 | 21 Mbps | 40 % |
| | VNC (TigerVNC) | 55 | 176 Mbps | 31 % |
| | VNC (TightVNC) | 32 | 152 Mbps | 35 % |

RDP on Windows and both VNC servers on Linux need extra configuration to reach these frame rates, see [Test setup](#test-setup). VNC also needs a network that is fast enough for its bandwidth.

xrdp and TightVNC need X11, which GNOME 50 and KDE Plasma 6.8 on Fedora 44 no longer offer.

What the numbers show:

- On Windows, GNOME, and KDE, Slipstream has the highest frame rate, both for dragging windows and for video, and the shortest delay behind the mouse.
- For dragging windows, Slipstream reaches about 3 times the frame rate of RDP on Windows and GNOME, and 5 times on KDE.
- On XFCE, TightVNC drags windows faster than Slipstream and with less delay. It runs XFCE without shadows and transparency, so it only tells the viewer to move the window. Its video is much slower.
- On Windows and XFCE, Slipstream uses more CPU time than RDP and VNC while dragging. The [low CPU mode](/slipstream/viewer/settings/#performance-modes) reduces this.
- Results depend on the CPU. Compare the protocols with each other rather than with other computers.

### Test setup

| | |
| --- | --- |
| **Physical computer** | Intel Core i7-12700K, 32 GB of memory, Windows with WSL 2. The VMs ran in QEMU/KVM inside WSL 2 |
| **VM** | 4 CPUs (type `host`, using 8 hardware threads of the performance cores), 4 GB of memory (Windows: 4.5 GB), VirtIO-GPU, no 3D |
| **Viewer** | On the same computer, on 8 other hardware threads. X11 screen of 1920×1080 without a GPU, so decoding and drawing also used the CPU |
| **Network** | Virtual network between VM and viewer (VirtIO with vhost), not limited, less than 1 ms |
| **Windows** | Windows 11 Enterprise 24H2 (26100), standard desktop effects. Windows Update and the search index were off |
| **Linux** | Fedora 44: GNOME 50 and KDE Plasma 6.8.4 on Wayland, XFCE 4.20 on X11 with compositing on (TightVNC: off, not supported by the server) |
| **Slipstream** | 0.6.0. Quality 75, viewer limit 240 FPS, automatic bandwidth |
| **Windows RDP** | Built-in server, FreeRDP 3.34 client, H.264 (AVC420), LAN profile, all visual effects on. `DWMFRAMEINTERVAL=15` in the registry of the VM raises the limit from 30 to 60 FPS |
| **xrdp** | 0.10.7 with H.264 (x264), same client and settings as Windows RDP. A shorter `h264_frame_interval` made no clear difference |
| **GNOME Remote Desktop** | 50.2, headless session, same client and settings as Windows RDP. Without a GPU, it chose RemoteFX Progressive instead of H.264 |
| **KRDP** | 6.8.4 with Fedora's OpenH264, standard quality, same client and settings as Windows RDP |
| **TightVNC on Windows** | 2.8.87 server with standard settings |
| **TightVNC on Linux** | 1.3.10 server, the last one for Linux. The server option `-deferupdate 1` raises the frame rate from 24 to 463 FPS for dragging, and from 14 to 32 FPS for video |
| **TigerVNC** | 1.16.2 server and viewer. `Xvnc` on XFCE, `w0vncserver` on GNOME and KDE. The server option `-FrameRate 240` raises the limit from 60 to 240 FPS. The viewer option `-PointerEventInterval=0` sends every mouse movement at once. This viewer also connected to TightVNC |

How it was measured:

- A program moved the mouse about 900 times per second and read one row of the viewer's screen about 2000 times per second. Each new position of the window's edge counts as one frame.
- *Delay behind the mouse* is the median time between the mouse being at a position and the window appearing there.
- On Windows, the session was disconnected from the computer's own screen before each RDP run, because RDP stops at the *Welcome* screen of this Windows version otherwise. Three RDP runs stopped there all the same and were repeated.
- In the video, a dark bar moves across the picture. Each new position counts as one frame.
- Each value is the median of 5 or more runs of 10 seconds.
- Slipstream was measured after the other protocols, on newly installed VMs with the same settings, computer, and test programs. As a check, RDP on Windows ran again on the new VM. It reached 63 FPS while dragging with a delay of 16 ms, and 32 FPS in the video. The table shows its earlier results.
- On KDE, one of 8 Slipstream runs reached only 81 FPS while dragging. The others reached 178 to 194 FPS.

Other protocols and clients were not measured. Microsoft's own RDP client may give different results than FreeRDP.

## Frame rate by desktop

Frames per second that reach the viewer, at 1080p on a VM with 4 CPUs and no GPU.

These numbers are from Slipstream 0.2.0 and cannot be compared with the comparison above. This test counts the frames that the host delivers to a test client, which does not show them, and the windows were moved in a different way.

| Desktop | Session type | Scrolling text | Dragging a window |
| --- | --- | --- | --- |
| LXDE | X11 | 225 | 226 |
| LXQt | X11 | 224 | 226 |
| Sway | Nested Wayland | 211 | Not measured |
| Budgie | Nested Wayland | 210 | 214 |
| labwc | Nested Wayland | 209 | 221 |
| GNOME | Wayland | 197 | 189 |
| MATE | X11 | 191 | 192 |
| KDE Plasma | Wayland | 188 | 205 |
| XFCE | X11 | 160 | 186 |
| Cinnamon | X11 | 141 | 168 |
| niri | Nested Wayland | 130 | Not measured |
| COSMIC | Nested Wayland | 46 | 36 |

- **Scrolling text**: a small native program scrolls a page of text in a 1200×700 window and redraws it as often as the desktop allows.
- **Dragging a window**: a terminal window is moved in circles.
- **Setup**: Fedora 44, Slipstream 0.2.0, 4 CPUs of an Intel i7-12700K. The viewer is limited to 240 FPS.
- Each value is the median of 3 runs of 6 seconds. Results of the same desktop differed by up to 30 % between test rounds.

COSMIC draws rounded corners, shadows, and window borders with OpenGL effects that are slow without a GPU.

Programs can be slower than the desktop. Firefox draws a full-page animation with 50 to 60 FPS on these VMs, because it also has to draw every pixel on the CPU.

## Find the bottleneck

Start the host with `--stats`. It writes a line to the [log](/slipstream/host/troubleshooting/#logs) every second while the screen is changing:

```
drawn 61 sent 60 fps | encode ms avg 3.1 p95 4.0 | drawn to shown ms avg 12.4 p95 16.0 | video 14.2 exact 3.5 Mbps of 412
```

| Value | Meaning |
| --- | --- |
| **drawn** is low | The desktop or application renders slowly. Check CPU usage on the host and add CPUs if needed |
| **drawn** is high, **sent** is low | The viewer, its frame rate limit, or the network is the bottleneck |
| **encode** is above 16 ms | The CPU cannot encode 60 FPS at this resolution. Reduce the resolution or add CPUs |
| **drawn to shown** is much higher than **encode** | The network or the viewer adds latency |
| The number after **of** | Measured network bandwidth in Mbps, if bandwidth is automatic |

## Multiple users

Idle desktops use no CPU time for encoding. Plan for two to four CPUs per active user. To limit CPU usage per user, set `--fps 60` and `--threads 2` in `SLIP_OPTIONS`.
