# Research notes (2026-12-21 and 22)

## Decisions
- POC host: Fedora KDE Plasma on Wayland, own virtual desktop. Other desktops and mirroring later.
- Floor: 1920x1080 at 60 FPS with CPU-only rendering and encoding, mostly in VMs.
- Codec: x264 first, behind an interface that allows others. Transport: QUIC from the first version.
- Capture through xdg-desktop-portal (RemoteDesktop + ScreenCast), not KDE's private protocol directly.

## KWin capture test (KWin 6.8.4, Fedora 44 container, i7-12700K cores, llvmpipe)
| Cores | Window drag | Fast scroll | KWin CPU (of one core) |
|---|---|---|---|
| 4 | 60.0 FPS, max gap 18.8 ms | 60.0 FPS, max gap 18.9 ms | 61-69% |
| 2 | 60.0 FPS, max gap 20.4-22.9 ms | 59.9-60.0 FPS, max gap 21.1-24.9 ms | 59-67% |

- 4-second runs. Bare KWin, no Plasma shell, no encoder running, not a real VM.
- Idle sends no frames. Every frame carries damage rectangles.
- KWin needs a DRM render node. `vgem` (software) is enough; with no node it starts but draws nothing.
- QPainter mode cannot be captured ("Unsupported compositing type"). OpenGL on llvmpipe can.
- KWin supplied only 3 buffers whatever we asked for, so release them quickly.
- GStreamer's pipewiresrc reached only 24 FPS here. A direct PipeWire client reached 60. Cause not found.
- Unattended access: register an app ID with org.freedesktop.host.portal.Registry, then store
  kde-authorized / remote-desktop / <app id> = yes in the permission store. Input via ConnectToEIS works.
- The portal can also create a virtual display (source type 4). Creation tested, frame rate not.

## Horizon Linux client 2609 (strings and symbols only; viewer side, no disassembly, no code copied)
Observed names; the behaviour is inferred from them.
- VNC-derived protocol: VNCDecode*, CopyRect, Tight, frame stamps, update acks (HZNUpdateAck).
- BlastCodec: versioned; DCT_INTRA / DCT_INTER / DCT_BOOST; static and dynamic slices; resync request on error.
- Two-level block cache with optional compression (BlastX1Cache / BlastX2Cache).
- Decode: scan-ahead parser, async decode threads, scheduler with an interactive mode and optional video buffering.
- Transport: UDP with FEC and retransmission, bandwidth estimation, multiple transports, deferred acks, QoS marking.
- Cursor events can use a low-latency channel; mouse moves have a maximum latency setting.

## Rerunning the test
Build images in order as slip-kwin-probe, slip-kwin-bench (2, then 3 on top), slip-kwin-dev. Compile src/ in
slip-kwin-dev and put `pwc` and `fcb` beside cap.py, then: `bash rx.sh result 0,2,4,6 4 -e FCB=1`

## Blast server side, from public docs only
The Horizon agent is not available to us, so server behaviour comes from published documentation.
- Encoder CPU controller: on by default; lowers max FPS (floor 5) when average system CPU is high. Thresholds not published.
  https://docs.omnissa.com/Horizon-Remote-Desktop-Features-V2309/EnablingtheEncoderCPUControllerforBlast
- BlastCodec multi-threaded (multi-slice) encoding is on by default on Windows and Linux agents since 2206.
  https://docs.omnissa.com/Horizon-Remote-Desktop-Features-V2512/ActivatingorDeactivatingBlastCodecMulti-threadedEncoding/
- Build-to-lossless: lossy first image refined progressively; off by default because of CPU and bandwidth cost.
  https://docs.omnissa.com/Horizon-Remote-Desktop-Features-V2512/EnablingLosslessCompressionforBlast/
- Linux Wayland agent (read via a page summary): GNOME only, 8 vCPU / 16 GB minimum, PipeWire plus the omnkms kernel module.
  https://docs.omnissa.com/Desktops-and-Applications-in-Horizon-V2609/WaylandSupportforLinuxDesktops/

Our difference: when CPU is short, lower quality first and hold 60 FPS, rather than cutting FPS.

## Horizon Linux agent 2603: desktop integration only
Scope: file list plus KDE, Wayland and display lines in the install and session shell scripts.
The encoder and protocol binaries were not examined. Nothing copied.
- Setup is X11-based: it configures Xorg and has a setting to turn Wayland off in GDM. No Wayland capture setup found.
- This version contains no file named omnkms.
- KDE handling targets KDE 4 and Plasma 5 on X11. Nothing found for Plasma 6 or KWin on Wayland.
- Session concerns worth covering ourselves: match display scaling to the client, clean logout,
  and "switch user" / "new session" on the lock screen, which make little sense in a remote session.

## First working stream (2026-12-21)

- Works end to end: Plasma 6 in a container → PipeWire → x264 → QUIC → Windows viewer, with mouse, wheel and keyboard.
- Drag test on full Plasma at 1920x1080, 17 one-second samples each: 8 CPUs, 60 FPS in all of them (longest gap 25 ms).
  4 CPUs: 53–60 FPS, longest gap 37 ms. The host sent every frame KWin drew, so the loss is in drawing.
- Without the Plasma shell, 4 CPUs held 60 FPS. Encoding averages 1.5–2 ms, viewer decode and display 0.7 ms.
- x264's `b_vfr_input` delays output by one frame. Keep it off.
- KWin crashes if `KDE_FULL_SESSION` and `KDE_SESSION_VERSION` are both set without the Plasma packages,
  and needs `libglvnd-gles` installed.
- The portal accepts an app ID only if the program in its `.desktop` file's `Exec` line exists.
- Windows delayed the viewer by 15–50 ms at normal priority; high priority without power throttling fixed it.

## Real VMs and four desktops (2026-12-21)

Proxmox VMs with 4 CPUs, 4 GiB, no 3D and no AVX2 visible; Ubuntu 26.04; 1920x1080 at a 60 FPS setting.

| Desktop | Dragging a window | Everything on screen changing |
| --- | --- | --- |
| KDE (KWin 6.6.7) | 60–65 FPS | 59 FPS (terminal) |
| XFCE | 60 FPS, 17% of the CPU | 60 FPS (Firefox) |
| MATE | 60 FPS, 17% of the CPU | not measured |
| GNOME 50 | 48–65 FPS, limited by its drawing | 50 FPS (Firefox) |

- KWin before 6.8 starts the wait for the next frame after drawing the last, so 60 Hz gave 40 FPS. The host runs the
  screen at 2.5 times the wanted rate and paces the stream. KWin also fixes a stream's top rate when it starts.
- After a size change, KWin 6.6 moves a running stream itself and ends it if asked for a size. KWin 6.8 waits to be asked.
- KWin allocates from the first render node. Without 3D that needs `CREATE_DUMB`, which the kernel refuses on render
  nodes. KWin then never finishes a frame, so programs waiting for one freeze, although sharing still works. Giving it
  the card's main node under the render node's name fixes it. Doing that for KWin alone, in a user namespace, stops it
  from identifying clients; the whole session has to be inside.
- Snaps need the user's systemd and only reach sockets named like `/run/user/UID/wayland-7`.
- D-Bus is not told when systemd fails to start a service, and holds callers for two minutes. So nothing may wake the
  portal before the session is announced.
- GNOME crashes on exit if PipeWire stops first.
- Resizing takes about 100 ms on KWin 6.6, 360 ms on 6.8, 60–95 ms on GNOME and 25 ms on X11.
- Xvfb's clock ticks at 60 Hz unless started with `-fakescreenfps`, and XFCE's window manager draws once per tick. With
  240, dragging a window on XFCE went from 60 to 148 FPS at a setting of 165 (4 CPUs), and stayed at 60.0 at a setting
  of 60. The screen mode now states the viewer's rate as well, for programs that go by it. Not measured on MATE.
- Firefox froze in the demo container only. WSL's graphics device is a "faux" one, for which KWin 6.8 allocates only from
  `/dev/udmabuf`, and WSL's kernel has none. KWin then completes no frame, tells programs that every frame was at time
  zero, and Firefox stops drawing. `docker/no-udmabuf.c` works around it in the demo image. The same Fedora 44 image
  without the workaround is fine on a VM with a virtio card. A full-page Firefox animation now runs at 37-40 FPS in the
  container, limited by KWin drawing on the CPU.
- KDE is not slower in WSL than elsewhere: the Firefox animation runs at 38-40 FPS on a VM with 4 CPUs too (KWin 6.6.7,
  2.5 CPUs busy in KWin). Blur is off there already. GNOME reaches 56 FPS with the same page.

## Windows host (2026-12-21)

Windows 11 VM with 4 CPUs and the Red Hat QXL display driver (10.0.0.21000), a window moving at 1080p to 1306p:

| Way of reading the screen | FPS | Time per read |
| --- | --- | --- |
| Desktop Duplication, MapDesktopSurface | 16 | 32 ms |
| Desktop Duplication, copy to a staging texture | 14 | 39 ms |
| Desktop Duplication as a signal, then BitBlt | 19 | 54 ms |
| DwmFlush, then BitBlt | 14 | 55 ms |

- Raising the GPU priority of the thread and process changes nothing. The CPU is 84% idle meanwhile, so the reads wait for
  something: the display driver.
- On the same VM, the Virtual Display Driver (an indirect display, drawn by WARP on the CPU) takes 0.4 ms per read. Dragging
  a window through the whole chain went from 15-37 FPS to 60.0 at a setting of 60 and 164.3 at 165, 5 ms after drawing.
- The driver's monitor never arrives when sizes times rates give about 100 modes (104 fail, 78 work). Its pipe command to
  reload does not work; restarting the device does, in about 0.4 s.
- With small changes on screen a read takes exactly one refresh (15.7 ms).

## Where GNOME and KDE spend their time without a GPU (4 CPUs, 1080p, one VM running at a time)
| Desktop | Firefox animation | Compositor CPU |
|---|---|---|
| GNOME 50 | 59.8 FPS (Firefox itself stops at 60) | 1.75 cores |
| KWin 6.6.7 | 38-40 FPS | 2.5 cores |

- XFCE has no OpenGL compositor in the way: 148 FPS dragging a window at a limit of 165. GNOME drags at about 65.
- 85-88% of KWin's time is Mesa's software renderer copying pictures, in two passes: 54% into its screen's buffer, 33% from
  there into the stream. Both take Mesa's general path, with four samples blended per pixel, at about 80 ms of CPU time for
  half a screen. KWin draws no extra frames: Firefox commits 30, 30 are sent.
- Tried on KWin, without a real gain: the screen's refresh rate (none), AVX2 instead of SSE (10%), nearest sampling with
  `LP_PERF=no_linear` (8%, and it would make scaled content blocky). 8 CPUs instead of 4 gave 46 instead of 30 FPS.
- Fewer Mesa threads make GNOME slower (54.5 instead of 59.8 FPS with two).
- KWin's software painter (`KWIN_COMPOSE=Q`) cannot share a screen: "Unsupported compositing type".
- The costly colour conversion shader KWin compiles is not the one in use. Slow graphics memory is not it either.
- The cause, found later: Mesa's software renderer has a fast path for plain copies (`lp_linear`), but recognises texture
  coordinates only when a shader builds them from single values, `vec2(a.x, a.y)`, and not when it passes the vector on.
  Timing queries, and a depth or stencil buffer that is attached but unused, rule it out as well.
- For KWin, Mesa's own `MESA_SHADER_READ_PATH` swaps in shaders of the other form, by the hash of their source, and an
  environment variable turns off the queries: 27 to 57 FPS. A KWin with other shaders falls back to the slow path, so
  `packaging/kwin-shaders` needs new files then. GNOME builds its shaders as it goes, so `crates/gnome-gl` rewrites them
  inside GNOME Shell: 49 to 59 FPS.
- The better place for this is Mesa, which would then help every compositor without a GPU. Not reported there yet.

## Dragging windows on GNOME and KDE

The tests above mostly used a 60 FPS setting and Firefox. At 165, dragging a file manager showed what was wrong
(Fedora 44, 4 CPUs, 1080p; time is from drawn to sent at a setting of 60):

| Desktop | Before | After | Time before | Time after |
|---|---|---|---|---|
| GNOME 50.6 | 75 FPS | 161–168 FPS | 17.5 ms | 7.6 ms |
| KWin 6.8.4 | 109 FPS | 152–171 FPS | 14.2 ms | 7.2 ms |
| XFCE | 157 FPS | (unchanged) | 3.6 ms | |

On Ubuntu 26.04 without AVX2: KWin 6.6.7 went from 86 to 136 FPS, GNOME 50.1 from a picture every 12.7 ms to every 5.4 ms.

- Neither was out of CPU time. For each picture that goes into plain memory, both make a new surface as large as the screen,
  clear it, draw the whole desktop on it a second time, read it and throw it away. That was 70–80% of their main thread.
- KWin does better with DMA-BUF: it draws only what changed, right into buffers that stay. The host now asks for that
  (linear layout) where the CPU draws, and maps the buffers. KWin finishes drawing before it hands them over.
- Some devices hand out memory that is very slow to read, as in WSL. The host measures this and goes back to plain memory.
  `SLIP_PLAIN_MEMORY=1` does so from the start.
- GNOME offers DMA-BUF only with a graphics card. There it copies its finished screen instead of drawing it again, and
  `crates/gnome-gl/src/record.rs` does the same for plain memory. GNOME already keeps the pointer out of that screen.
- Checked: the same picture to the pixel as before, and no remains after dragging. On KDE also after changes of size.

## Other Wayland desktops

- COSMIC, Sway, labwc, niri and Budgie run as a window of a virtual X11 screen. That needs nothing from each of them, and
  gives input, sizes and the clipboard at once. A full-page animation reaches 60 FPS on Sway and Budgie.
- COSMIC and niri are built on Smithay, which misses Mesa's fast path for the same reasons as KWin: a depth buffer, and
  coordinates passed on as they are. Also, `gl_FragColor` in OpenGL ES means eight outputs, and the fast path takes one.
- In a window, COSMIC draws in an endless loop. When nothing changed it shows the whole picture again: 182 copies of the screen
  a second, which kept Xvfb at 91% of a CPU on an idle desktop. `crates/smithay-gl` leaves these out: 42 to 55 FPS, and 5% of
  a CPU when idle.

## Cinnamon

- Not heavy at all, but its window manager Muffin (6.6.3) draws what nobody can see. The wallpaper and desktop icons are a group
  inside the group of windows (`compositor.c`). When this inner group is painted, `meta_window_group_paint` works out anew what is
  hidden, without the windows above it, and overwrites the right result of the outer group.
- `meta_x11_background_actor_set_visible_region` would cut the wallpaper to its visible part, but nothing calls it. There are two
  wallpapers on top of each other, for fading, and both are always drawn. Opaque parts of windows are blended all the same.
- So each frame had five layers as large as the screen. `crates/gnome-gl/src/muffin.rs` brings that down to two: 29 to 50–54
  FPS, and Cinnamon from 140% of a CPU to 22%. With several overlapping windows the picture is the same to the pixel.
- Mesa checks how a second picture's coordinates are interpolated under the wrong number once two pairs share one input.
  `centroid` keeps them apart. None of this has been reported to Cinnamon, COSMIC or Mesa yet.

## QEMU's D-Bus display (QEMU 11.1, Proxmox VE 9.3)

- `-display dbus,p2p=yes` needs no bus. The control socket's `add_client` takes one end of a socket pair, and the other end
  speaks D-Bus. The picture is shared memory; changed areas come as calls that QEMU waits for.
- Proxmox's own QEMU includes it, and it works next to VNC and SPICE.
- QEMU looks at simple graphics cards every 30 ms, so 33 FPS is the most. VirtIO-GPU reports each picture instead.
- VirtIO-GPU takes the size of the viewer's window, once the guest's driver is there. VirGL's pictures come as GPU buffers,
  which a node without a GPU cannot read.
- The clipboard goes through QEMU's `vdagent` character device, which `clipboard=vnc` adds on Proxmox.

## Traps in this setup

- A privileged container that runs systemd changes the *host's* list of `binfmt_misc` interpreters, because there is one
  per kernel. In WSL that ends the starting of Windows programs. Mask `systemd-binfmt.service` and
  `proc-sys-fs-binfmt_misc.automount` in such images.

