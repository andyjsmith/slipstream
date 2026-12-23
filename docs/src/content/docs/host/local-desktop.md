---
title: The desktop at the computer
description: What happens on Linux when you connect to a computer where you are already logged in.
---

If you are logged in at a Linux computer and connect to it from elsewhere, you get the desktop that is open there, with all its windows. Windows' Remote Desktop does the same.

## What happens

1. The service checks your password and finds your open desktop.
2. It is **unlocked**, if it was locked.
3. The computer's own screens go **dark**, and its keyboards and mice **do nothing**. Nobody there can watch or interfere.
4. The desktop changes to the size of your viewer.
5. 15 seconds after you disconnect, the desktop is **locked**, and only then does it show on the computer's own screens again. The time is there so that a short break in the network changes nothing.

The desktop is also locked if the host crashes or is stopped.

**To take it back at the computer**, press **Ctrl+Alt+Del** there. The desktop is locked, the viewer is told, and you log in as usual.

## Where it works

| Desktop at the computer | |
| --- | --- |
| GNOME on Wayland | Yes, with up to four screens of any size |
| KDE Plasma on Wayland | Yes, the same. You may have to log out and in once after installing the host |
| Desktops on X11 | Yes, with limits. XFCE is tested |
| COSMIC, Sway, niri and other Wayland desktops | No. You get a new desktop next to it |

It has to be the session that is on the screen. One that waits behind another user's is not used.

**On X11:**

- The desktop needs a **screen lock that is running**, such as `xfce4-screensaver` or `light-locker`. Without one it cannot be locked, and it shows unlocked on the computer's screen after you leave. The log then says `the desktop could not be locked`.
- The size is the closest one that the monitor offers, not any size you like. Several monitors come as one picture.
- The screen is made black through the graphics card's color table. Virtual graphics cards ignore that, so the console of a *virtual machine* still shows the desktop.

:::caution
On GNOME and KDE, the unlocked desktop can be seen on the computer's own screen for about a second while the connection starts. If that matters, use `--local-desktop=ignore`.
:::

This was tested in virtual machines. Reports from computers with real monitors and graphics cards are welcome.

## Choosing something else

The administrator decides in `/etc/default/slip-host`:

```ini
SLIP_OPTIONS=--local-desktop=ignore
```

| Value | |
| --- | --- |
| `use` | Take over the open desktop, and start a new one if there is none. The default |
| `ignore` | Always start a new one, next to the one that is open |
| `only` | Take over the open one, and refuse the login if there is none |

Restart the service afterward with `sudo systemctl restart slip-host`.

With `ignore`, the second desktop is kept apart from the first. [Snaps and Flatpaks may not start in it](/slipstream/host/linux-desktops/#snaps-flatpaks-and-two-sessions-at-once).

If you first connected with no session at the computer, and then log in *at the computer* as well, you have two desktops. The viewer keeps showing the first one until you log out of it.
