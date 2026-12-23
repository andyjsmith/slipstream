---
title: Security
description: How connections are protected, who gets in, and what the host runs as.
---

Slipstream is young, and nobody outside the project has reviewed its security. Use it on networks you trust, or through a VPN, and do not open its port to the internet.

## The connection

- Everything goes through QUIC with TLS 1.3. There is no unencrypted mode.
- The host proves who it is with a certificate it made itself. The viewer remembers its SHA-256 fingerprint at the first connection and warns if it ever changes. [Compare it](/slipstream/viewer/connecting/#the-first-connection) that first time, or give it to the viewer with `--fingerprint`. If you just accept it, somebody in between at that very moment could learn the password.
- The key exchange is not post-quantum. Traffic recorded today could be read once large quantum computers exist.

## Logging in

- Passwords are checked by the system: PAM on Linux, Windows' own login on Windows, Proxmox's API on Proxmox. Slipstream stores none.
- Attempts are looked at one at a time, and a wrong one takes at least 1.5 seconds. There is no lockout beyond what the system does itself. On Linux, `pam_faillock` works through `/etc/pam.d/slipstream`.
- Empty passwords are refused, and so is `root` on Linux.
- A pairing key gives access without an account. The Linux service does not accept any. Treat a key like a password.
- There are no second factors. PAM modules that ask for a code do not work.

## What runs with which rights

**Linux.** The service runs as root, because it opens sessions for users, as `sshd` does. It handles the network, up to and including the login, and never touches a desktop. Everything after that belongs to a process that runs as the user: capture, encoding, input, clipboard, and the connection itself, which the service hands over. One user's desktop cannot be reached through another user's process.

For virtual machines, the process that shows a machine gives up root's rights as soon as it is connected to it. A small helper that understands three words stays behind to plug in a mouse for games.

**Windows.** The host runs with the system's rights, because only those reach the login screen and the prompts for administrator rights.

## The desktop at the computer

When a viewer [takes over a desktop](/slipstream/host/local-desktop/) at a Linux computer, the screens there are dark and the keyboards and mice are held. The desktop is locked before it shows again. There are two gaps: about a second at the start on GNOME and KDE, and X11 desktops without a screen lock.

On Windows, the monitors are off while the service runs.

## Limiting who can reach a host

- Allow UDP port 47800 only from the networks you need, in the host's firewall.
- `--bind ADDRESS` makes it listen on one address only, such as that of a VPN.
- On Linux, restrict accounts [through PAM](/slipstream/host/linux/#accounts-and-pam).
- On Windows, `--no-login` turns off accounts and leaves the pairing key.
- `--no-clipboard` keeps copied text from crossing over.

## Reporting a weakness

Please do not describe it in a public issue. Open one that only says you found something, without details, and ask for a private way to send them.
