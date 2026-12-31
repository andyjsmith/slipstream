---
title: Command line
description: Viewer options for scripts and other programs.
---

```
slip-viewer [OPTIONS] [HOST]
```

`HOST` is an [address](/slipstream/viewer/connecting/#addresses), such as `slip://ann@myserver` or `slip://root@pam@node/101`. It can also be a [connection file](/slipstream/viewer/connecting/#connection-files), such as `myserver.slipstream`. Without it, the viewer opens the connect page.

## Connect without prompts

With a password file:

```bash
slip-viewer slip://ann@myserver --password-file secret.txt --accept-new
```

With a pairing key:

```bash
slip-viewer myserver --key KEY
```

With a password from another program:

```bash
get-password | slip-viewer slip://ann@myserver --password-file - --fingerprint HEX
```

Avoid `--password` in scripts, because other programs on the computer can read command lines. Use `--password-file` or the `SLIP_PASSWORD` variable.

## Options

| Option | Description |
| --- | --- |
| `-u`, `--user NAME` | Account on the host |
| `--password-file FILE` | Read the password from the first line of a file. `-` reads standard input |
| `--password TEXT` | Password. Also read from `SLIP_PASSWORD` |
| `--key KEY` | Pairing key from `slip-host --show-key`. Also read from `SLIP_KEY` |
| `--fingerprint HEX` | Only accept the host with this SHA-256 fingerprint. Colons are allowed |
| `--accept-new` | Accept unknown hosts without asking. The viewer still asks if a known host's fingerprint changed |
| `--mode MODE` | [Performance mode](/slipstream/viewer/settings/#performance-modes): `speed`, `low-cpu`, or `low-bandwidth` |
| `--fps N` | Maximum frame rate. 0 uses the host's limit |
| `--quality N` | Video quality, 1 to 100 |
| `--bitrate-mbps N` | Maximum bandwidth. 0 is automatic, 4294967295 is no limit |
| `--sound true\|false` | Play audio from the host |
| `--microphone true\|false` | Share the [microphone](/slipstream/viewer/devices/#microphone) |
| `--camera NAME\|any\|off` | Share the [camera](/slipstream/viewer/devices/#camera) with this name, or the first one with `any` |
| `--printing off\|printer\|open` | Print documents from the host on the default printer, or open them as PDF. See [Printers](/slipstream/viewer/devices/#printers) |
| `--usb BUSID` | Attach a [USB device](/slipstream/viewer/devices/#usb-devices), such as `1-4`. Can be repeated |
| `--size auto\|viewer\|host` | [Desktop size](/slipstream/viewer/settings/#desktop-size): match the window (`viewer`), or keep the desktop's own (`host`) |
| `--scale N` | Display scale in percent. 0 matches the local display, 1 keeps the remote setting |
| `--fullscreen` | Start in full screen |
| `--all-displays` | Use up to four monitors in full screen |
| `--register` | Linux only, for the AppImage: open connection files and `slip://` links with this program, and add it to the application menu |
| `--unregister` | Linux only: undo `--register` |
| `--stats` | Print statistics every second |

Options override the saved settings and those in a connection file.

To embed a remote desktop in your own program, use [libslipstream](/slipstream/technical/library/).
