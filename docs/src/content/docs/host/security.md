---
title: Security
description: Encryption, authentication, privileges, and access restrictions.
---

:::caution
Slipstream has not had an independent security review. Use it on trusted networks or through a VPN. Do not expose its port to the internet.
:::

## Encryption

- All traffic uses QUIC with TLS 1.3. There is no unencrypted mode.
- The host uses a self-signed certificate. The viewer saves its SHA-256 fingerprint on the first connection and warns if it changes. [Verify the fingerprint](/slipstream/viewer/connecting/#verify-the-host) on the first connection, or pass it with `--fingerprint`. If you accept it without checking, an attacker on the network could intercept that connection and your password.
- The key exchange is not post-quantum secure.

## Authentication

- Passwords are checked by the operating system: PAM on Linux, Windows logon on Windows, and the Proxmox API on Proxmox. The host does not store passwords. The viewer can [save them](/slipstream/viewer/connecting/#saved-passwords) in the password store of the user's system.
- Each network address can try one password at a time, and each failed attempt takes at least 1.5 seconds. Slipstream does not lock accounts. On Linux, you can add `pam_faillock` to `/etc/pam.d/slipstream`.
- Accounts without a password are rejected. On Linux, `root` is also rejected.
- A pairing key gives access without an account. Treat it like a password. The Linux service does not accept pairing keys.
- Two-factor authentication is not supported.

## Privileges

**Linux.** The service runs as root because it opens user sessions, like `sshd`. It only handles the network and login. After login, a separate process running as the user takes over the connection and handles capture, encoding, input, and clipboard. Users cannot access each other's sessions.

**Virtual machines.** The process that shares a VM drops root privileges after it connects to the VM. A small helper with a few fixed commands keeps them, to attach a virtual mouse for games and to connect the VM's SPICE agent.

**Clipboard and files.** What is copied while a viewer is connected is sent to the other side right away. Files are read and written with the rights of the logged-in user, also on Windows. Received files cannot replace existing ones, and their names cannot lead to other folders.

**Devices.** The microphone, camera, printers, and USB devices are off until the user turns them on in the viewer. The viewer records and films only while a program on the host does, and shows that. On Linux, the system service plays the camera itself, so a user can add only a camera this way, and no other device. Documents are passed on only between the user's own session and their viewer. Attaching USB devices needs `--usb` on the host, because it lets a remote user load USB drivers in the host's kernel.

**Windows.** The host runs as SYSTEM, which is required to access the login screen and UAC prompts.

## Local sessions

When a viewer uses an [existing local session](/slipstream/host/local-desktop/) on Linux, the computer's monitors are off and its keyboards and mice are blocked. The session is locked before the monitors turn back on. There are two exceptions:

- On GNOME, the monitor can receive a single picture of the desktop when the viewer connects.
- X11 desktops without a running screen locker are not locked.

On Windows, physical monitors are off while a viewer is connected, if the virtual display is installed. Windows is locked before they turn back on. If it cannot be locked, for example because a policy forbids it, they stay off. The computer's keyboards and mice are not blocked.

## Restrict access

- Allow UDP port 47800 only from specific networks in the host's firewall.
- Use `--bind ADDRESS` to listen on one address only, such as a VPN address.
- On Linux, restrict accounts [with PAM](/slipstream/host/linux/#accounts-and-pam).
- On Windows, use `--no-login` to accept only the pairing key.
- Use `--no-clipboard` to disable clipboard sharing, `--no-files` for files, `--no-microphone` for the microphone, `--no-camera` for the camera, and `--no-printer` for the printer.

## Report a vulnerability

Do not describe the vulnerability in a public issue. Open an issue that only says you found one, without details, and ask for a private contact.
