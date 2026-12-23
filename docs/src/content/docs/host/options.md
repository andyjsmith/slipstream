---
title: Host options
description: Every option of slip-host, with its default and where it applies.
---

On Linux, options for the service go into `SLIP_OPTIONS` in `/etc/default/slip-host`. On Windows, they follow `--install-service`. `slip-host --help` prints the list for the version you have.

## Limits and features

| Option | Default | |
| --- | --- | --- |
| `--fps N` | 240 | Highest frame rate any viewer may ask for, from 1 to 240 |
| `--bitrate-mbps N` | 500 | Highest bandwidth any viewer may ask for, from 1 to 2000 |
| `--threads N` | CPUs − 1, at most 4 | Encoder threads for each screen, from 1 to 16. More than 4 cost quality and gain little |
| `--max-in-flight N` | 4 | How many frames a viewer may be behind before new ones are held back |
| `--fixed-size` | off | Keep the desktop's size, whatever the viewer asks for |
| `--no-audio` | off | Do not offer a sound output |
| `--no-clipboard` | off | Do not share the clipboard |
| `--stats` | off | Log speed and bandwidth once a second |

## Network and logins

| Option | Default | |
| --- | --- | --- |
| `--bind ADDRESS` | `0.0.0.0` | Address to listen on. The default is every IPv4 address |
| `--port N` | 47800 | UDP port |
| `--config-dir FOLDER` | see below | Where the certificate and the pairing token are kept |
| `--show-key` | | Print the identity and the pairing key, and exit. With administrator rights, those of the service |
| `--no-login` | off | Let viewers in only with the pairing key. Not for the Linux service, which takes only accounts |

The identity is in:

| Host | Folder |
| --- | --- |
| Linux service from a package | `/var/lib/slip-host` |
| Windows service | `C:\ProgramData\Slipstream` |
| Started by hand on Linux | `~/.config/slip-host` |
| Started by hand on Windows | `%APPDATA%\slip-host` |

Copy the folder to keep the same identity when you set up a computer anew. It has `host.crt`, `host.key` and `token`. The last two are secret.

## Linux only

| Option | |
| --- | --- |
| `--service` | Run as the system's service |
| `--local-desktop use\|ignore\|only` | What to do when the user has a desktop open [at the computer itself](/slipstream/host/local-desktop/). `use` by default. Only for the service |
| `--qemu SOCKET` | Share a virtual machine instead of a desktop, through the control socket of a QEMU with a D-Bus display |

## Windows only

| Option | |
| --- | --- |
| `--install-service` | Install the service, or change its options. All further options are for the host it starts |
| `--remove-service` | Stop and remove the service |
| `--install-display FOLDER` | Install the virtual display from this folder |
| `--remove-display` | Remove the virtual display |

All four need administrator rights. The installer uses them itself.
