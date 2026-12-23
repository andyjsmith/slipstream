---
title: Drawing without a graphics card
description: Why desktops were slow on a CPU, and what Slipstream changes about it.
---

Modern desktops draw with OpenGL. Without a graphics card, Mesa's `llvmpipe` does that on the CPU, and it can be quick: it has a fast path for plain copying and blending, which is nearly everything a desktop does. That path is picky, however, and none of the desktops used it. Slipstream brings them onto it without changing the picture.

This applies only where the CPU draws, and only to the window managers in Slipstream's own desktops. Nothing on the system is replaced, and a [desktop taken over](/slipstream/host/local-desktop/) from the computer is left as it is.

| Desktop | Before | After | |
| --- | --- | --- | --- |
| KDE | 27 | 57 | FPS, full-page animation |
| KDE | 56 | 82, later 170 | FPS, dragging a window |
| GNOME | 49 | 59 | FPS, full-page animation |
| GNOME | 75 | 161 to 168 | FPS, dragging a window |
| Cinnamon | 29 | 50 to 54 | FPS, full-page animation |
| COSMIC | 42 | 55 | FPS, full-page animation |
| COSMIC, idle | 109 % | 5 % | of a CPU |
| niri | 34 | 39 | FPS, full-page animation |

The numbers are from different days and versions; browsers have become slower since on some. All are from 4 CPUs at 1080p.

## The fast path

Mesa recognizes a shader that only copies a texture by the form of its coordinates. It looks for a pair *put together from single values*, and overlooks one that is used just as it came. Swapping the two coordinates in the vertex shader and swapping them back in the fragment shader has no effect on the picture, but gives Mesa the form it looks for.

Three more things keep a program off the fast path:

- a depth or stencil buffer, even if unused,
- a color that comes with every pixel, even if it is the same everywhere,
- writing to an output that stands for all eight OpenGL ES may have.

## KDE

Mesa can replace shaders by the hash of their source (`MESA_SHADER_READ_PATH`) and write down those it gets (`MESA_SHADER_DUMP_PATH`). The session gives it KWin's copying shaders in the other form. The package has those of KWin 6.6 and 6.8. After an update of KWin, new ones are written down during the first session and are faster from the next one on. They are kept in `~/.cache/slip-host/kwin-shaders`.

`KWIN_NO_TIMER_QUERY=1` turns off KWin's timing of its own drawing, which also rules out the fast path.

## GNOME

`libslip_gnome_gl.so` is loaded into `gnome-shell` with `LD_PRELOAD`. It

- rewrites the coordinates in Cogl's shaders,
- attaches the depth and stencil buffer only while depth or stencil testing is on,
- gives each program a twin that takes one color for everything, and uses it when all corners have the same,
- copies the finished screen for a recording. GNOME draws the whole desktop a second time for every recorded picture, unless there is a graphics card.

## Cinnamon

Cinnamon's window manager, Muffin, is a relative of GNOME's, and the same library covers it. It has two problems of its own. Muffin works out which parts are hidden behind windows and leaves them out, but

- the group with the wallpaper and the desktop works that out again for itself alone, and so forgets the windows above it,
- the function that cuts the wallpaper to what is visible is never called, and there are two wallpapers on top of each other.

A graphics card hardly notices. A CPU draws three layers as large as the screen for nothing. The library passes on what the outer group found.

## COSMIC and niri

Both are built on Smithay. `libslip_smithay_gl.so` rewrites its shaders and gives its window no depth buffer. COSMIC, when it runs as a window, also redrew in an endless loop and sent "everything changed" when nothing had: 180 full pictures a second. The library leaves out those without changes.

## Sway, labwc and Budgie

These are built on wlroots, which has a renderer for the CPU, `pixman`. The session selects it with `WLR_RENDERER=pixman`.

## Turning it off

If a desktop looks wrong and you suspect these changes, point the session at files that do not exist. For all users, in `/etc/environment` or `/etc/security/pam_env.conf`:

```ini
SLIP_GNOME_GL=/none
SLIP_SMITHAY_GL=/none
```

Please [report it](https://github.com/andyjsmith/slipstream/issues) if that helps.
