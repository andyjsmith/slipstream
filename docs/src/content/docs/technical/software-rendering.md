---
title: Software rendering
description: How Slipstream speeds up desktops on hosts without a GPU.
---

Modern desktops render with OpenGL. Without a GPU, Mesa's `llvmpipe` driver runs OpenGL on the CPU. It has a fast path for simple copying and blending, which covers most desktop rendering. The desktops tested here did not meet its conditions. Slipstream changes how they render so that they do. The result looks the same.

These optimizations only apply to window managers in Slipstream sessions that use software rendering. They do not modify system files, and they are not used for [existing local sessions](/slipstream/host/local-desktop/).

| Desktop | Test | Before | After |
| --- | --- | --- | --- |
| KDE | Full-page animation in Firefox | 27 FPS | 57 FPS |
| KDE | Dragging a window | 56 FPS | 199 FPS |
| GNOME | Full-page animation in Firefox | 49 FPS | 59 FPS |
| GNOME | Dragging a window | 75 FPS | 161 to 168 FPS |
| Cinnamon | Full-page animation in Firefox | 29 FPS | 50 to 54 FPS |
| COSMIC | Full-page animation in Firefox | 42 FPS | 55 FPS |
| COSMIC | CPU usage when idle | 109 % | 5 % |
| niri | Full-page animation in Firefox | 34 FPS | 39 FPS |

Measured at 1080p with 4 CPUs, at different times and with different software versions. The [desktop comparison](/slipstream/host/linux-desktops/#comparison) has newer results with a faster test program.

## Refresh rate

Desktops draw on a fixed schedule, the refresh rate. A frame that is not ready in time waits for the next turn. If the viewer allows 120 FPS or more, virtual screens on GNOME, KDE (from KWin 6.8), and X11 desktops run at twice the viewer's frame rate, up to 480 Hz, so a late frame waits half as long. From 50 to 119 FPS, they run a third faster, such as 80 Hz for 60 FPS. In a full-page Firefox animation at 60 FPS, this increased the frame rate from 51 to about 60 on GNOME. Below 50 FPS and in the [low CPU mode](/slipstream/viewer/settings/#performance-modes), they run at the viewer's frame rate, so the desktop does not draw frames that nobody sees.

## Mesa's fast path

Mesa detects shaders that only copy a texture by how the texture coordinates are built. It recognizes coordinates assembled from separate values, but not a coordinate pair that is used directly. Slipstream swaps the two coordinates in the vertex shader and swaps them back in the fragment shader. The output is identical, and Mesa detects the shader.

These also prevent the fast path:

- A depth or stencil buffer, even if it is unused
- A per-vertex color, even if it is the same for all vertices
- Writing to `gl_FragColor`, which represents all eight possible OpenGL ES outputs

## KDE

Mesa can replace shaders by source hash (`MESA_SHADER_READ_PATH`) and save the shaders it receives (`MESA_SHADER_DUMP_PATH`). The session uses this to replace KWin's copy shaders. The package includes replacements for KWin 6.6 and 6.8. After a KWin update, new shaders are saved during the first session and replaced from the next session on. They are stored in `~/.cache/slip-host/kwin-shaders`.

The session also sets `KWIN_NO_TIMER_QUERY=1`, because KWin's render timing prevents the fast path.

KWin draws every frame twice: once for its virtual output, which nobody sees, and once for screen sharing. The session loads `libslip_kwin_gl.so` into KWin with `LD_PRELOAD`, which skips the first. While dragging a window, this reduced KWin's CPU usage from 222 % to 136 % of a core in our test. If anything reads the skipped picture, the library turns itself off.

## GNOME

The session loads `libslip_gnome_gl.so` into `gnome-shell` with `LD_PRELOAD`. The library:

- Rewrites the texture coordinates in Cogl's shaders.
- Attaches the depth and stencil buffer only while depth or stencil testing is enabled.
- Creates a second version of each shader program with a single color, and uses it when all vertices have the same color.
- Copies the finished screen for screen recording. Without a GPU, GNOME would otherwise render the whole desktop again for each recorded frame. GNOME 50.7 changed how it records the screen, so it needs Slipstream host 0.5.0 or later for this.

## Cinnamon

Cinnamon's window manager, Muffin, is a fork of Mutter, so it uses the same library. The library also fixes two rendering problems. Muffin should skip areas that are covered by windows, but:

- The group that contains the wallpaper and desktop recalculates the covered areas without the windows above it.
- The function that limits wallpaper drawing to visible areas is never called, and there are two overlapping wallpapers.

As a result, Muffin draws three full-screen layers that are not visible. The library passes the covered areas to the inner group. This reduced CPU usage from 140 % to 22 % in our test.

## COSMIC and niri

COSMIC and niri use the Smithay library. `libslip_smithay_gl.so` rewrites Smithay's shaders and removes the depth buffer.

When nested in a window, COSMIC also redraws continuously and reports the whole screen as changed, about 180 times per second. The library skips frames without changes.

## Sway, labwc, and Budgie

These desktops use wlroots, which has a CPU renderer called `pixman`. The session selects it with `WLR_RENDERER=pixman`.

## Viewer

The Linux viewer also works without a GPU, such as in a VM. On X11, it then passes only the changed parts of the picture to the X server, through shared memory. Mesa would send the whole window through a socket for every frame.

## Disable the optimizations

If a desktop is not drawn correctly, disable the libraries by setting paths that do not exist. For all users, set these variables in `/etc/environment` or `/etc/security/pam_env.conf`:

```ini
SLIP_GNOME_GL=/none
SLIP_KWIN_GL=/none
SLIP_SMITHAY_GL=/none
```

If this fixes the problem, please [report it](https://github.com/andyjsmith/slipstream/issues).
