---
title: Existing local sessions
description: Connect to a Linux computer where you are already logged in.
---

If you are already logged in at a Linux computer, connecting to it opens that session with all its windows. This works like Remote Desktop on Windows.

## Behavior

When you connect:

1. The host checks your password and finds your local session.
2. It unlocks the session if it is locked.
3. It turns off the computer's monitors and blocks its keyboards and mice.
4. The desktop keeps the resolution of the main monitor, unless the viewer's [**Desktop size**](/slipstream/viewer/settings/#desktop-size) says otherwise. In a VM, it is resized to match the viewer.

When you close the viewer, the host locks the session and turns the monitors back on within a few seconds. If the connection breaks, it waits 15 seconds first, in case you reconnect. The session is also locked if the host stops or crashes.

To take the session back at the computer, press **Ctrl+Alt+Del** on its keyboard. The remote connection ends, the session is locked, and you can log in as usual.

## Supported desktops

| Desktop | Supported |
| --- | --- |
| GNOME on Wayland | Yes, up to four screens of any size |
| KDE Plasma on Wayland | Yes, up to four screens of any size. You may need to log out and back in after installing the host |
| X11 desktops | Yes, with limitations. Tested with XFCE |
| COSMIC, Sway, niri, and other Wayland desktops | No. A new session starts instead |

The session must be active on the screen. Sessions in the background, for example behind another user's session, are not used.

### X11 limitations

- A **screen locker must be running**, such as `xfce4-screensaver` or `light-locker`. Without one, the session stays unlocked on the computer's monitor after you disconnect, and the log contains `the desktop could not be locked`.
- The resolution is the closest one that the monitor supports. Multiple monitors are shown as one picture.
- Monitors are turned black with gamma settings. Virtual graphics cards ignore these, so the desktop stays visible in a VM's console.

:::note
The monitors turn off before the session is unlocked. GNOME can still send a single picture of the desktop to the monitor when you connect. In our test it lasted 40 ms, and most monitors need longer than that to turn on. To rule it out, use `--local-desktop=ignore`.
:::

With a physical monitor and a GPU, this feature has only been tested on a laptop with Fedora 44 KDE. All other tests ran in virtual machines.

## Configuration

Set the behavior in `/etc/default/slip-host`:

```ini
SLIP_OPTIONS=--local-desktop=ignore
```

| Value | Behavior |
| --- | --- |
| `use` | Use the local session if there is one. Otherwise start a new session. Default |
| `ignore` | Always start a new session |
| `only` | Use the local session. Reject the login if there is none |

Then restart the service:

```bash
sudo systemctl restart slip-host
```

With `ignore`, the new session is isolated from the local one. [Snaps and Flatpaks may not start in it](/slipstream/host/linux-desktops/#multiple-sessions-for-one-user).

If you log in at the computer while a Slipstream session of yours is running, you have two sessions. The viewer connects to the Slipstream session until you log out of it.
