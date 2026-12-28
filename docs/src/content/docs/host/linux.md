---
title: Linux hosts
description: Install, configure, update, and remove the Linux host.
---

## Install

Download the package from [Releases](https://github.com/andyjsmith/slipstream/releases).

```bash
# Fedora
sudo dnf install ./slip-host-*.rpm
```

```bash
# Debian and Ubuntu
sudo apt install ./slip-host_*.deb
```

The package installs and starts the `slip-host` service. Any user with an account on the host can then connect. If a firewall is enabled, open **UDP port 47800**:

```bash
sudo firewall-cmd --permanent --add-port=47800/udp && sudo firewall-cmd --reload
```

```bash
sudo ufw allow 47800/udp
```

### Requirements

- A distribution for x86-64 or arm64 with systemd and PAM. See the [tested distributions](/slipstream/host/compatibility/). The packages are built on Fedora 44 and Debian 12.
- At least one desktop environment.
- PipeWire and WirePlumber, for audio and for screen capture on GNOME and KDE. The package installs them as dependencies.
- Xvfb and xauth, for all desktops except GNOME and KDE. The package recommends them. If your system does not install recommended packages, install them manually:

```bash
# Fedora
sudo dnf install xorg-x11-server-Xvfb xauth
```

```bash
# Debian and Ubuntu
sudo apt install xvfb xauth
```

- KDE also requires a graphics device with a render node. See [KDE Plasma](/slipstream/host/linux-desktops/#kde-plasma).

## Sessions

When a user connects, the service selects a session in this order:

1. **The user's running Slipstream session.** Sessions keep running after the viewer disconnects.
2. **The user's local session**, if they are logged in at the computer. See [Existing local sessions](/slipstream/host/local-desktop/).
3. **A new virtual session**, sized to match the viewer.

Each user has their own session, so several users can work on one host at the same time.

### Choose the desktop environment

A new session uses the first installed desktop in this order: KDE, GNOME, XFCE, MATE, COSMIC, LXQt, LXDE, Cinnamon, then any other desktop in `/usr/share/xsessions` and `/usr/share/wayland-sessions`.

To set a different default for all users:

```bash
sudo mkdir -p /etc/slip-host && echo xfce | sudo tee /etc/slip-host/desktop
```

Users can override it in `~/.config/slip-host/desktop`.

Valid names are `kde`, `gnome`, `xfce`, `mate`, `lxde`, `lxqt`, `cinnamon`, `cosmic`, `sway`, `labwc`, `niri`, and the name of any `.desktop` file in the two folders above, without the extension. The change applies to new sessions only.

### Autostart programs

New sessions start the user's autostart programs, from `~/.config/autostart` and `/etc/xdg/autostart`. If the user already has another desktop open on the host, KDE and GNOME sessions do not start them a second time.

### End a session

Log out of the desktop to end the session. You can also run this command in a terminal inside the session:

```bash
pkill -u "$USER" -x slip-host
```

To end the sessions of all users, restart the service:

```bash
sudo systemctl restart slip-host
```

## Options

Set service options in `/etc/default/slip-host`:

```ini
SLIP_OPTIONS=--fps 120 --bitrate-mbps 200
```

Restart the service to apply them. This **ends all Slipstream sessions**.

Common options:

| Option | Description |
| --- | --- |
| `--fps N` | Maximum frame rate, up to 240 |
| `--bitrate-mbps N` | Maximum bandwidth. Default: 500 |
| `--port N`, `--bind ADDRESS` | Listening [port](/slipstream/host/options/#change-the-port) and address. Default: port 47800 on all IPv4 addresses |
| `--local-desktop use\|ignore\|only` | How to handle [existing local sessions](/slipstream/host/local-desktop/) |
| `--threads N` | Encoder threads per screen. Default: number of CPUs minus one, up to 4 |
| `--no-audio`, `--no-clipboard`, `--no-files` | Disable audio, clipboard sharing, or [files](/slipstream/viewer/devices/#send-files) |

See [Host options](/slipstream/host/options/) for the full list.

## Installed files

| File | Purpose |
| --- | --- |
| `/usr/bin/slip-host` | Host and service |
| `/usr/bin/slip-session` | Script that starts virtual sessions |
| `/usr/lib/slip-host/*.so` | [Rendering optimizations](/slipstream/technical/software-rendering/) for hosts without a GPU. Loaded only into window managers in Slipstream sessions |
| `/usr/share/slip-host/kwin-shaders/` | Rendering optimizations for KDE |
| `slip-host.service` | systemd service |
| `/etc/pam.d/slipstream` | PAM configuration, based on your distribution's defaults |
| `/usr/share/polkit-1/rules.d/60-slip-host.rules` | polkit rule, see below |
| `/usr/share/applications/io.github.slipstream.Host.desktop` | Allows the host to use KWin's screencast protocol. Hidden from menus |
| SELinux module `slip-host` (Fedora) | SELinux policy, see below |
| `/var/lib/slip-host/` | Host certificate and keys. Readable by root only |
| `/run/slipstream/UID/` | Socket and log for each user's session |

**polkit.** Desktops perform some privileged actions at startup, such as creating color profiles and refreshing package lists. In a remote session, polkit asks for an administrator password for each one. The rule allows these specific actions for remote sessions.

**SELinux.** Fedora's default policy does not allow a service to start a session as another user. The module adds this permission. SELinux stays in enforcing mode.

## Accounts and PAM

Logins use the PAM service `slipstream`. Locked and expired accounts are rejected, and `/etc/nologin`, limits, and environment files apply. To change the rules, edit `/etc/pam.d/slipstream`. Package updates keep your changes.

For example, to allow only members of the group `remote`, add this line before the other `account` lines:

```
account  required  pam_succeed_if.so user ingroup remote
```

Two-factor modules that ask for a code are not supported.

## Update

Install the newer package the same way. The service restarts, which **ends all Slipstream sessions**. Local sessions that were in use remotely are locked, not ended.

## Uninstall

```bash
# Fedora
sudo dnf remove slip-host
```

```bash
# Debian and Ubuntu
sudo apt purge slip-host
```

The host's certificate in `/var/lib/slip-host` may remain. If you delete it and reinstall, viewers show a fingerprint warning.

## Run without the service

You can also run the host as a normal user:

```bash
# Start a virtual session and share it
slip-session --desktop xfce --port 47801
```

```bash
# Share the current session (GNOME, KDE, or X11)
slip-host --port 47801
```

```bash
# Show the pairing key. Connect with: slip-viewer HOST:47801 --key KEY
slip-host --show-key
```

A host started this way shares one session. It accepts the password of the user who started it, or the pairing key. KDE shows a permission dialog when you share the current session.

`slip-session` reads these environment variables:

| Variable | Description |
| --- | --- |
| `SLIP_SIZE=1920x1080` | Initial size, until a viewer connects. Not used on GNOME |
| `SLIP_MAX_SIZE=7680x4320` | Maximum combined size of all screens on X11 |
| `SLIP_APP="foot"` | Run this program instead of the desktop's panels |
| `SLIP_SOFTWARE_GL=1` | Force software rendering |
| `SLIP_ISOLATED=1` | Isolate the session from the user's own services |
