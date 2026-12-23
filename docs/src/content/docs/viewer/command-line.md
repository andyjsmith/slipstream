---
title: Command line
description: Starting the viewer from scripts and other programs.
---

```
slip-viewer [OPTIONS] [HOST]
```

`HOST` is an [address](/slipstream/viewer/connecting/#addresses), such as `slip://ann@myserver` or `slip://root@pam@node/101`. Without it the viewer opens its connect page.

## Connecting without questions

```bash
slip-viewer slip://ann@myserver --password-file secret.txt --accept-new
```

```bash
slip-viewer myserver --key KEY
```

With the password from another program:

```bash
get-password | slip-viewer slip://ann@myserver --password-file - --fingerprint HEX
```

Do not use `--password` in scripts. Every program on the computer can read another one's command line. The variable `SLIP_PASSWORD` or a file is safer.

## Options

| Option | |
| --- | --- |
| `-u`, `--user NAME` | Account on the host |
| `--password-file FILE` | Read the password from the first line of a file, or of the standard input for `-` |
| `--password TEXT` | The password itself. Also from `SLIP_PASSWORD` |
| `--key KEY` | A pairing key from `slip-host --show-key` instead of an account. Also from `SLIP_KEY` |
| `--fingerprint HEX` | Accept only the host with this SHA-256 fingerprint, and do not ask. Colons are fine |
| `--accept-new` | Do not ask about hosts that were never used before. One that has *changed* is still asked about |
| `--fps N` | Most frames a second; 0 takes the host's limit |
| `--quality N` | 1 to 100 |
| `--bitrate-mbps N` | Most bandwidth; 0 is automatic and 4294967295 is no limit |
| `--sound true\|false` | |
| `--auto-resize true\|false` | Fit the remote desktop to the window |
| `--scale N` | Size of things in percent; 0 is like this display, 1 leaves it to the desktop |
| `--fullscreen` | Start in full screen |
| `--all-displays` | Use several displays in full screen, up to four |
| `--stats` | Print speed and timing once a second |

Settings given here start from the remembered ones. To show a remote desktop inside your own program, use [the library](/slipstream/technical/library/).
