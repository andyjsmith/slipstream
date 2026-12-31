---
title: Viewer troubleshooting
description: Connection errors, slow or blurry video, and problems with audio, clipboard, and keyboard.
---

## Connection errors

**No answer or timeout.** The viewer cannot reach UDP port 47800 on the host. Check that:

- The host is running. On Linux, run `systemctl status slip-host`. On Windows, check the service *Slipstream host*.
- Firewalls allow **UDP** port 47800. Opening the TCP port is not enough.
- The address contains the port if the host uses another one, such as `myserver:5000`.
- The host name resolves to the correct address. Try the IP address.

**"Wrong user name or password."** Use an account that exists on the host. Windows PINs and accounts without a password do not work.

**"This account is locked or its password has expired."** Log in on the host directly and change the password.

**"Another user is logged in at this computer."** On Windows, only administrators can connect while another user is logged in.

**Version mismatch.** The host and viewer use different protocol versions. Update the side named in the message.

**"This is not the same computer as before."** The host's fingerprint changed. See [Verify the host](/slipstream/viewer/connecting/#verify-the-host).

**"It did not start: …"** Login succeeded, but the desktop session failed to start. See [Host troubleshooting](/slipstream/host/troubleshooting/).

## Slow video

Start the viewer with `--stats`, or check the statistics on the toolbar while something is moving.

| Symptom | Cause and solution |
| --- | --- |
| One application is slow, but moving windows is smooth | The application renders slowly. Video playback and web animations need a lot of CPU time on a host without a GPU. See [Performance](/slipstream/host/performance/) |
| Everything is slow | Check CPU usage on the host. A virtual machine needs about four CPUs for 60 FPS at 1080p |
| Limited to 60 FPS | 60 is the default. Change **Frame rate** in the settings |
| Slow or blurry over VPN or Wi-Fi | Set **Bandwidth** to **Automatic** |
| **Hardware decoding** is grayed out in the settings | The viewer found no hardware video decoder. Update your graphics driver |

## Image quality

- **Blurry while moving, then sharp**: this is normal. Raise **Quality** to reduce it.
- **Always blurry**: turn on **Sharpen still areas to exact pixels** and set **Desktop size** to **Always resize**.
- **Text too small or too large**: change **Text size**. On X11 desktops, change the scale in the desktop's own settings.

## Audio, clipboard, and keyboard

- **No sound**: check that **Sound** is on. On a Linux host, select the output device *Slipstream*. On a Windows VM, check that the VM has a sound device.
- **Clipboard does not work**: copied files are limited to 512 MB, and images to 64 MB. On Proxmox, the VM needs a [guest agent](/slipstream/host/proxmox/#recommended-vm-settings).
- **Wrong characters**: see [Keyboard layouts](/slipstream/viewer/keys-and-mouse/#keyboard-layouts).

## Report a problem

Open an [issue](https://github.com/andyjsmith/slipstream/issues). Include both operating systems, the desktop environment on the host, the steps to reproduce the problem, and the [host log](/slipstream/host/troubleshooting/#logs). Remove private information from the log first.
