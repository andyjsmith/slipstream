---
title: Problems with the host
description: Where the logs are, what the messages mean, and what to do about them.
---

## Logs

**Linux.** There are two. The service says who logged in and why somebody was refused:

```bash
journalctl -u slip-host -e
```

Each user's desktop has a log of its own, as long as the service runs. `1000` is the user's number, from `id -u NAME`:

```bash
sudo cat /run/slipstream/1000/log
```

The logs of the parts of a desktop, such as `kwin` or `gnome-shell`, are in a folder that exists while the desktop runs:

```bash
sudo sh -c 'ls /run/user/1000/slip-session.*/logs/ /tmp/slip-session.*/logs/'
```

**Windows.** `C:\ProgramData\Slipstream\host.log`, in an editor or terminal run as administrator.

## "It did not start"

The viewer shows the last line of the desktop's log. Some common ones:

| Message | What to do |
| --- | --- |
| `no desktop is installed` | Install one, such as XFCE |
| `unknown desktop '…'` | The name in `/etc/slip-host/desktop` or `~/.config/slip-host/desktop` is wrong. See [the names](/slipstream/host/linux/#choosing-the-desktop) |
| `Xvfb is needed for X11 desktops`, the same for `xauth` | Install [these packages](/slipstream/host/linux/#what-it-needs) |
| `KDE cannot share its screen with this graphics card` | Set the machine's display to VirtIO-GPU, or see [KDE Plasma](/slipstream/host/linux-desktops/#kde-plasma) |
| `KDE cannot share its screen, because … may not use the graphics device` | Run the command it shows, then log out and in |
| `it takes too long` | The desktop did not answer within 60 seconds. The machine may be out of memory |
| `the session ended at once` | On Fedora, check that the SELinux module is loaded: `sudo semodule -l \| grep slip`. If not, install the package again |

"You have no desktop open at the computer that can be shared" means that the host is set to [`--local-desktop=only`](/slipstream/host/local-desktop/#choosing-something-else).

## Logins are refused

- "This account cannot have a desktop": that is `root`. Use an ordinary account.
- "This account is locked or its password has expired": see `journalctl` for PAM's reason. An account without a valid shell may also be refused.
- With the right password, "Wrong user name or password" can come from a PAM module that asks for a second factor, which is not supported.

## A new desktop starts instead of the open one

The service log says `the desktop that user … has open at the computer is of a kind that cannot be shared` if it found one it cannot use. [This table](/slipstream/host/local-desktop/#where-it-works) says which it can. It also has to be on the screen at that moment, not behind another user's.

If a Slipstream desktop was already running for that user, the viewer goes to that one. Log out of it first.

## The computer's own screen

**It stays dark after the viewer left.** Wait 20 seconds, then press a key; GNOME switches the monitor off when it is locked.

**It stays black on X11** after something went wrong. In a text console (Ctrl+Alt+F3) or over SSH, with the number of the display at the end:

```bash
DISPLAY=:0 slip-host --show-screen
```

**Keyboard and mouse do nothing.** Somebody is connected. Ctrl+Alt+Del takes the desktop back.

**Windows: the monitor is off.** That is [how it works for now](/slipstream/host/windows/#the-virtual-display). `net stop Slipstream` brings it back.

## Windows: the virtual display is missing

The installer says so if the driver was refused. Company policies can forbid it. The host still works without it, slower in virtual machines. To try again as administrator:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --install-display "C:\Program Files\Slipstream\host\display"
```

## Trying a host without a viewer's window

`slip-probe`, built [from source](/slipstream/technical/building/), connects, measures and can save a picture:

```bash
SLIP_PASSWORD=… slip-probe myserver --user ann --fingerprint HEX --seconds 5 --shot picture.ppm
```
