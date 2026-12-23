---
title: Linux hosts
description: Installing, configuring, updating and removing the host on Linux.
---

## Install

Get the package from [Releases](https://github.com/andyjsmith/slipstream/releases).

```bash
# Fedora
sudo dnf install ./slip-host-*.rpm
```

```bash
# Debian and Ubuntu
sudo apt install ./slip-host_*.deb
```

This installs and starts the service `slip-host`. Anyone with an account on the computer can now log in from a viewer. If a firewall is active, open **UDP port 47800**:

```bash
sudo firewall-cmd --permanent --add-port=47800/udp && sudo firewall-cmd --reload
```

```bash
sudo ufw allow 47800/udp
```

### What it needs

- An x86-64 distribution with systemd and PAM. Fedora 44 and Ubuntu 26.04 are tested. The packages are built on Fedora 44 and Debian 12.
- At least one desktop installed. A server without one can get a small one, such as XFCE.
- PipeWire and WirePlumber, for sound and for the picture on GNOME and KDE. The package brings them.
- Xvfb and xauth for every desktop but GNOME and KDE. The package recommends them. If your system skips recommended packages, install them yourself:

```bash
# Fedora
sudo dnf install xorg-x11-server-Xvfb xauth
```

```bash
# Debian and Ubuntu
sudo apt install xvfb xauth
```

- KDE also needs a graphics device that programs may render with. See [KDE Plasma](/slipstream/host/linux-desktops/#kde-plasma).

## Which desktop people get

When somebody logs in from a viewer, the service looks for these, in this order:

1. **A Slipstream desktop of theirs that is still running.** It keeps running after the viewer leaves, with everything open in it.
2. **The desktop they have open at the computer itself.** It is taken over, and locked when they leave. See [The desktop at the computer](/slipstream/host/local-desktop/).
3. **A new desktop**, without a monitor, of the size the viewer wants.

Every user has a desktop of their own, so several people can work on one host at the same time. Each needs enough CPU and memory.

### Choosing the desktop

A new desktop is the first of these that is installed: KDE, GNOME, XFCE, MATE, COSMIC, LXQt, LXDE, Cinnamon, then whatever else is in `/usr/share/xsessions` and `/usr/share/wayland-sessions`.

To choose another one for everybody, put its name into a file:

```bash
sudo mkdir -p /etc/slip-host && echo xfce | sudo tee /etc/slip-host/desktop
```

Each user can do the same in `~/.config/slip-host/desktop`, which wins. The names are `kde`, `gnome`, `xfce`, `mate`, `lxde`, `lxqt`, `cinnamon`, `cosmic`, `sway`, `labwc`, `niri`, or the name of any other file in those two folders without `.desktop`. The change applies to the next desktop that starts, not to one that is running.

### Ending a desktop

Log out inside it. Until then it stays, also overnight. **GNOME** cannot log out of a desktop without a monitor; there, run this in a terminal inside it:

```bash
pkill -u "$USER" -x slip-host
```

Restarting the service ends the desktops of all users:

```bash
sudo systemctl restart slip-host
```

## Options

Options for the service go into `/etc/default/slip-host`:

```ini
SLIP_OPTIONS=--fps 120 --bitrate-mbps 200
```

Then restart the service, which **closes all Slipstream desktops**. The useful ones:

| Option | |
| --- | --- |
| `--fps N` | Highest frame rate a viewer may ask for, up to 240 |
| `--bitrate-mbps N` | Highest bandwidth a viewer may ask for. 500 by default |
| `--port N`, `--bind ADDRESS` | Where to listen. By default port 47800 on all IPv4 addresses |
| `--local-desktop use\|ignore\|only` | Whether to take over a desktop that is open at the computer |
| `--threads N` | Encoder threads for each screen. By default one less than there are CPUs, at most 4 |
| `--no-audio`, `--no-clipboard` | Leave these out |

All of them are in [the reference](/slipstream/host/options/).

## What the package changes on the system

| File | What it is for |
| --- | --- |
| `/usr/bin/slip-host` | The host and its service |
| `/usr/bin/slip-session` | The script that starts a desktop without a monitor |
| `/usr/lib/slip-host/*.so` | [Make some desktops faster](/slipstream/technical/software-rendering/) on a CPU. Loaded into their window managers only, and only in Slipstream's own desktops |
| `/usr/share/slip-host/kwin-shaders/` | The same for KDE |
| `slip-host.service` | The systemd service |
| `/etc/pam.d/slipstream` | Who may log in, and what happens then. Based on the rules of your distribution |
| `/usr/share/polkit-1/rules.d/60-slip-host.rules` | See below |
| `/usr/share/applications/io.github.slipstream.Host.desktop` | Lets KWin give the host virtual screens. It does not show up in menus |
| SELinux module `slip-host` (Fedora) | See below |
| `/var/lib/slip-host/` | The host's certificate and keys. Only root can read it |
| `/run/slipstream/UID/` | A socket and the log of each user's desktop, while the service runs |

**Polkit.** Desktops do some things on their own as they start, such as setting up color profiles and refreshing the list of packages. In a session that is not at the computer itself, polkit would ask for an administrator's password each time. The rule allows exactly those actions to sessions that are not local.

**SELinux.** Fedora's policy does not let an ordinary service start a session as another user, so logins would end at once. The module adds that single permission. It stays in enforcing mode, and nothing has to be turned off.

## Accounts and PAM

Logins go through PAM with the service name `slipstream`. Locked and expired accounts are refused, `/etc/nologin` is respected, and limits and environment files apply as with other logins. Edit `/etc/pam.d/slipstream` to change the rules; package updates keep your version.

For example, to allow only the group `remote`, add this line before the other `account` lines:

```
account  required  pam_succeed_if.so user ingroup remote
```

PAM gets the password as the answer to every hidden question, so second factors that ask for a code do not work.

## Updating

Install the newer package the same way. The service restarts with it, and that **closes the Slipstream desktops that are open**. A desktop that was taken over from the computer is only locked.

## Removing

```bash
# Fedora
sudo dnf remove slip-host
```

```bash
# Debian and Ubuntu
sudo apt purge slip-host
```

The identity in `/var/lib/slip-host` may stay behind. Delete the folder if you do not want it anymore; viewers will then see a new identity after another installation.

## Without the service

To share something without installing the service, as your own user:

```bash
# Start a desktop without a monitor and share it
slip-session --desktop xfce --port 47801
```

```bash
# Share the desktop you are in right now, on GNOME, KDE or X11
slip-host --port 47801
```

```bash
# The key for the viewer: slip-viewer HOST:47801 --key KEY
slip-host --show-key
```

Such a host serves one desktop, and lets in its own user by password or anyone with the pairing key. KDE asks for permission in a dialog when you share the desktop you are in.

`slip-session` has a few settings of its own, as variables:

| Variable | |
| --- | --- |
| `SLIP_SIZE=1920x1080` | Size until a viewer asks for another. Not for GNOME |
| `SLIP_MAX_SIZE=7680x4320` | Largest size of all screens together on X11 |
| `SLIP_APP="foot"` | Run this program instead of the desktop's panels |
| `SLIP_SOFTWARE_GL=1` | Draw on the CPU even if there is a graphics card |
| `SLIP_ISOLATED=1` | Stay apart from the user's own services |
