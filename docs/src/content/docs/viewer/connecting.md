---
title: Connecting
description: Address formats, login, host verification, and disconnects.
---

## Addresses

| Address | Connects to |
| --- | --- |
| `myserver` | A host by name, on the default port 47800 |
| `192.168.1.20` | A host by IP address |
| `myserver:5000` | A host on [another port](/slipstream/host/options/#change-the-port) |
| `ann@myserver` | A host with the user name filled in (command line and links only) |
| `node/101` | Virtual machine 101 on a Proxmox node |

Each address can start with `slip://`. To open `slip://` links with the viewer, see [Open files and links](#open-files-and-links).

## Login

Log in with an account on the host.

- **Linux**: a system user name and password. `root` is not allowed.
- **Windows**: a local user, `DOMAIN\user`, `user@domain`, or the email address of a Microsoft account. Use the account's password. PINs do not work.
- **Proxmox**: `root@pam`, `ann@pve`, or an API token. See [Proxmox](/slipstream/host/proxmox/#access).

Accounts without a password cannot log in.

Windows hosts and hosts started manually also accept a **pairing key** instead of an account. Pass it with `--key` on the [command line](/slipstream/viewer/command-line/). The Linux service does not accept pairing keys.

The viewer saves the addresses and user names you have used. To remove an entry, select the **×** next to it. This also deletes the saved password, unless another VM on the same host is still in the list.

### Saved passwords

Select **Save password** to log in without typing the password next time. The viewer saves it after a successful login, in the password store of your system:

| System | Password store |
| --- | --- |
| Windows | Credential Manager |
| macOS | Keychain |
| KDE | KWallet |
| Other Linux desktops | Any program with the Secret Service interface, such as GNOME Keyring or KeePassXC |

If the store is locked, your system asks for its password. If Linux has no password store, which is common with window managers such as Sway, the viewer shows a message and does not save the password.

All VMs on a Proxmox node share one saved password for each user name.

To delete a saved password, clear **Save password** and connect. Passwords from the command line are not saved.

## Connection files

A connection file contains an address, a user name, and [settings](/slipstream/viewer/settings/), such as quality and monitors. It never contains a password.

- **Save**: select **Save connection...** on the connect page. This saves the address, the user name, and your [defaults](/slipstream/viewer/settings/#your-defaults). To save other settings, open the file, connect, change them, and select **Save changes**.
- **Connect**: double-click the file, or pass it on the [command line](/slipstream/viewer/command-line/). If the password is saved on this computer, the viewer connects without asking.
- **Edit**: select **Open connection...** on the connect page, or open the file in a text editor.

While you use a connection file, changes to settings do not affect your defaults. They are lost when you close the viewer, unless you select **Save changes** in the settings.

Connection files are text files with the extension `.slipstream`. Only `address` is required. Your defaults apply to everything that is not in the file:

```ini
address = myserver
user = ann
quality = 90
fps = 120
full_screen = true
all_displays = true
```

The other names are the same as in `settings.txt`, see [Configuration files](/slipstream/viewer/settings/#configuration-files).

:::caution
Only open connection files from people you trust. A file can turn on the microphone, camera, clipboard, and printing. The viewer lists these before the first connection to an unknown host.
:::

### Open files and links

The Windows installer, the macOS app, and the Linux packages register the viewer for connection files and `slip://` links. If you use the AppImage, run it once with `--register`:

```bash
./slip-viewer-*.AppImage --register
```

This also adds the viewer to the application menu. Run it again if you move the AppImage. To undo it, use `--unregister`.

## Verify the host

Each host has a self-signed certificate. The viewer identifies the host by the certificate's SHA-256 fingerprint and shows it on the first connection:

![The first connection dialog, showing the host's fingerprint](../../../assets/trust.png)

To verify the fingerprint, compare it with the one shown on the host.

**Linux** (installed from a package):

```bash
sudo slip-host --show-key
```

**Windows**, in a terminal run as administrator:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --show-key
```

The command prints the fingerprint first, followed by the pairing key. Keep the pairing key secret, because it grants access to Windows hosts.

:::caution
Run the command with `sudo` or as administrator. Otherwise it prints the fingerprint for a manually started host, which is different from the service's.
:::

**Proxmox**: compare the fingerprint with the one under *Node > Certificates* in the web interface.

The viewer shows a warning if a known host's fingerprint changes. This is expected after the host is reinstalled. Otherwise, do not enter your password.

## Disconnects

| Cause | What happens |
| --- | --- |
| Network failure | The viewer reconnects automatically, without asking for the password |
| Another viewer connected | The viewer asks before it reconnects |
| Sharing was stopped on the host, or you logged out | The viewer shows the reason and asks before it reconnects |
| You closed the viewer | Depends on the host, see below |

After you close the viewer:

- A desktop session started by Slipstream keeps running. You return to it the next time you connect.
- An existing local session on Linux is [locked](/slipstream/host/local-desktop/).
- A Windows session is left unchanged. Press Win+L before you disconnect to lock it.
