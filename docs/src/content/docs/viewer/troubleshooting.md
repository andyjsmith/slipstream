---
title: Problems with the viewer
description: What messages mean and what to do about a slow or odd picture.
---

## It does not connect

**No answer, or it takes long and gives up.** The viewer reaches nothing on UDP port 47800. Check that:

- the host is running (`systemctl status slip-host` on Linux, the service *Slipstream host* on Windows),
- the port is open in the host's firewall and in any firewall between the two, for **UDP**; an open TCP port does not help,
- the name leads to the right address. Try the address itself.

**"Wrong user name or password."** The account has to exist on the *host*. On Windows, a PIN is not a password. An account without a password is always refused.

**"This account is locked or its password has expired."** Log in at the computer itself once and change the password there.

**"Another user is logged in at this computer."** On Windows, only administrators can connect while somebody else is logged in.

**The viewer names two versions.** Host and viewer speak different protocol versions. Update the one it tells you to.

**"This is not the same computer as before."** See [The first connection](/slipstream/viewer/connecting/#the-first-connection).

**"It did not start: …"** The host let you in, but the desktop failed. The rest of the message is the last line of its log. The administrator finds more in [Problems with the host](/slipstream/host/troubleshooting/).

## The picture is slow

First see where the time goes. Start the viewer with `--stats`, or look at the speed on the bar while something moves.

- **Only a program is slow, while windows move smoothly.** That program draws slowly. Without a graphics card on the host, videos and animated pages in a browser take most of the CPU. See [Performance](/slipstream/host/performance/).
- **Everything is slow.** Look at the CPU use on the host. A virtual machine needs about four CPUs for 60 frames a second at 1080p.
- **It is limited to 60.** That is the default of the **Frame rate** setting.
- **It gets blurry or slows down in a VPN or over Wi-Fi.** Set **Bandwidth** to Automatic if you had chosen a number.
- **The settings say "decoded on the CPU".** The viewer found no video decoder on your graphics card. At high resolutions that costs speed; update the graphics driver.

## The picture is odd

- **Blurry for a moment, then sharp**: that is how it works. Raise **Quality** if it bothers you.
- **Always blurry**: turn on **Sharpen still areas to exact pixels**, and **Fit the desktop to this window** so that nothing is scaled.
- **Everything is tiny or huge**: change **Text size**. On X11 desktops, change the scale in the desktop's own settings.

## Sound, clipboard and keys

- **No sound**: check **Play sound**, then that the output on the host is *Slipstream* (Linux) or any sound device at all (Windows virtual machines often have none).
- **Copying does not work**: only text is shared. In a Proxmox console it needs an [agent in the machine](/slipstream/host/proxmox/#best-settings-for-the-machine).
- **Wrong letters**: see [Keyboard layouts](/slipstream/viewer/keys-and-mouse/#keyboard-layouts).

## Reporting a problem

Open an [issue](https://github.com/andyjsmith/slipstream/issues) with the systems on both sides, the desktop on the host, what you did, and the [host's log](/slipstream/host/troubleshooting/#logs). Check the log for names you do not want to publish.
