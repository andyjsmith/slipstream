---
title: Connecting
description: Addresses, logging in, checking the host's identity, and what happens when a connection ends.
---

## Addresses

| You type | You get |
| --- | --- |
| `myserver` | The computer with that name, on the usual port 47800 |
| `192.168.1.20` | The same by address |
| `myserver:5000` | Another port |
| `ann@myserver` | With the user name filled in (command line and links) |
| `node/101` | Virtual machine 101 on a Proxmox node |

All of them can have `slip://` in front. Such links open the viewer from other programs once it is installed on Windows. On Linux, the AppImage does not register itself for links.

## Logging in

Use an account of the computer you connect to.

- **Linux**: the user name and password of the system. `root` cannot have a desktop.
- **Windows**: a local user, `DOMAIN\user`, `user@domain`, or the mail address of a Microsoft account. The account needs a password; a PIN does not work.
- **Proxmox**: `root@pam`, `ann@pve`, or an API token. See [Proxmox](/slipstream/host/proxmox/#who-may-connect).

An account without a password cannot log in. After a wrong password the host waits a moment before it answers, which slows down guessing.

A **pairing key** works instead of an account on Windows hosts and on hosts started by hand. It goes on the [command line](/slipstream/viewer/command-line/) with `--key`. The Linux service only takes accounts, because it has to know whose desktop to open.

The viewer remembers the computers you used and the user name, never the password. The **×** next to a computer forgets it.

## The first connection

Every host has a certificate it made itself. The viewer recognizes it by its *fingerprint*, and shows that the first time you connect:

![The question about a computer that was not used before, with its fingerprint](../../../assets/trust.png)

If you trust the network, choose **Connect**. To be sure that nobody sits in between, compare the fingerprint with what the host says.

**Linux host, installed from a package:**

```bash
sudo slip-host --show-key
```

**Windows host**, in a terminal run as administrator:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --show-key
```

Both print the identity just as the viewer shows it, and below it the pairing key. The key gives access to a Windows host, so do not send that part to anyone.

:::caution
Without `sudo` or administrator rights, the command prints the identity of a host that you would start by hand. The service has a different one.
:::

**Proxmox node:** the fingerprint is that of the web interface, under *Node > Certificates*.

If a host suddenly identifies itself differently, the viewer warns in red. That is normal after the computer was reinstalled. If it was not, do not type your password.

## When a connection ends

- **The network was gone.** The viewer says "Connection lost" and connects again by itself, without asking for the password.
- **Another viewer took over.** A desktop has one viewer at a time. The viewer asks before it takes the desktop back.
- **Somebody stopped it on the host.** The viewer shows the reason and asks. Examples are GNOME's stop button, a virtual machine that was switched off, or Ctrl+Alt+Del at a computer whose desktop you had taken over.
- **You closed the viewer.** A desktop that was started for you keeps running with everything open in it, and you find it again next time. A desktop taken over from the computer itself is [locked](/slipstream/host/local-desktop/). Windows leaves things as they are, so lock it with Win+L if you want it locked.
