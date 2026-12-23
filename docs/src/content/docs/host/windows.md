---
title: Windows hosts
description: Installing the host on Windows, who may log in, the virtual display, and automatic installation.
---

## Install

Run `slip-host-…-setup.exe` on 64-bit Windows 10 or 11. It asks which components you want:

| Component | |
| --- | --- |
| **Slipstream host** | The program, and a firewall rule for UDP port 47800 on private and domain networks |
| **Reachable on public networks too** | Extends that rule. Windows treats new networks as public, also those of virtual machines, so leave this on unless the computer really is on a public network |
| **Virtual display** | Any screen size, several screens, and much faster in virtual machines |
| **Service** | Starts with Windows and shows the login screen too |

The installers are not signed yet. Windows warns about an unknown publisher: *More info*, then *Run anyway*.

### Automatic installation

The installer runs without questions with `/S`, and `/D` sets the folder. It needs administrator rights.

```bat
slip-host-0.1.0-setup.exe /S
```

## What a viewer sees

A Windows host shares **what is on the computer's screen**: the desktop of whoever is logged in there, the login screen if nobody is, the lock screen, and the prompts for administrator rights. It does not start separate desktops for several people, which Windows itself reserves for its server editions.

Someone who connects to a computer where nobody is logged in types their password twice: once in the viewer, to be let in, and once on Windows' login screen.

## Who may log in

- **Administrators**, always.
- **Everybody else** only while nobody else is logged in at the computer. They are cut off as soon as another user logs in.

Accounts can be local (`ann`), from a domain (`CORP\ann` or `ann@corp.example`) or Microsoft accounts (the mail address). Windows does not allow accounts without a password to log in over the network, and a PIN is not a password.

A **pairing key** also works, for programs or people without an account. It gives full access to what is on the screen. In a terminal run as administrator:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --show-key
```

## The virtual display

The host comes with a display driver of its own. It adds up to four screens that exist only in software, take any size at once, and are drawn many times faster than those of the emulated graphics cards in virtual machines.

**Real monitors are off while the service runs**, and come back when it stops.

:::caution[Computers with somebody in front of them]
The monitors stay off even when no viewer is connected. For now, the Windows host suits virtual machines and computers that nobody sits at. To use the monitors, stop the service:

```bat
net stop Slipstream
```
:::

**The certificate.** Windows only loads drivers signed by somebody it trusts. A signature from Microsoft takes a company and a paid certificate, which this project does not have. The installer therefore adds a certificate to those the computer trusts. Each build of Slipstream makes a new one and throws its private key away right after signing the driver, so nothing else can ever be signed with it. Uninstalling removes it.

If you do not want that, leave out *Virtual display*. The host then shares the main screen in the sizes Windows offers. In a virtual machine, the emulated graphics card limits this to 15 to 37 FPS.

## Changing options

The service gets its options when it is installed. To change them, run this as administrator with the ones you want. It replaces the earlier ones and restarts the service:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --install-service --fps 120 --bitrate-mbps 200
```

See [the reference](/slipstream/host/options/). With `--no-login`, only the pairing key works.

## Good to know

- **Sound** needs a sound device in Windows. Many virtual machines have none; add one, for example *Intel HD Audio* in Proxmox. Windows then plays into it and the host records that.
- **Ctrl+Alt+Del** from the viewer's bar needs the service.
- **The log** is `C:\ProgramData\Slipstream\host.log`. Only administrators can open the folder.
- **Virtual machines** need no special graphics card with the virtual display. VirtIO-GPU, standard VGA and QXL all work.

## Updating and removing

Install the newer version over the old one. To remove it, use *Settings > Apps > Slipstream host*. That takes away the service, the display driver, its certificate and the firewall rule. The identity and the log in `C:\ProgramData\Slipstream` stay; delete the folder if you do not need them.
