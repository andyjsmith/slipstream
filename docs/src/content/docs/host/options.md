---
title: Host options
description: Reference for all slip-host command line options.
---

On Linux, set service options with `SLIP_OPTIONS` in `/etc/default/slip-host`. On Windows, pass them after `--install-service`. Run `slip-host --help` to see the options for your version.

## Limits and features

| Option | Default | Description |
| --- | --- | --- |
| `--fps N` | 240 | Maximum frame rate, 1 to 240 |
| `--bitrate-mbps N` | 500 | Maximum bandwidth, 1 to 2000 |
| `--encoder auto\|gpu\|cpu` | `auto` | Where to [encode video](/slipstream/technical/video/#encoder). `auto` uses the GPU if possible, except in the low-bandwidth mode. `gpu` includes that mode. `cpu` always uses x264 |
| `--threads N` | CPUs − 1, up to 4 | Threads per screen for encoding on the CPU, 1 to 16. Values above 4 reduce quality with little speed gain |
| `--max-in-flight N` | 4 | Maximum number of unacknowledged frames |
| `--fixed-size` | off | Do not resize the desktop to match the viewer, whatever the viewer asks for |
| `--no-audio` | off | Disable audio |
| `--no-clipboard` | off | Disable clipboard sharing |
| `--no-files` | off | Do not send or receive files, neither copied nor dropped on the viewer |
| `--no-camera` | off | Do not offer the viewer's camera to programs |
| `--stats` | off | Log statistics every second |

## Network and login

| Option | Default | Description |
| --- | --- | --- |
| `--bind ADDRESS` | `0.0.0.0` | Address to listen on. The default is all IPv4 addresses |
| `--port N` | 47800 | UDP port. See [Change the port](#change-the-port) |
| `--config-dir FOLDER` | See below | Folder for the certificate and keys |
| `--show-key` | | Print the fingerprint and pairing key, then exit. As root or administrator, prints the service's |
| `--no-login` | off | Accept only the pairing key. Not available for the Linux service |

Default folders for the certificate and keys:

| Host | Folder |
| --- | --- |
| Linux service (package) | `/var/lib/slip-host` |
| Windows service | `C:\ProgramData\Slipstream` |
| Linux, started manually | `~/.config/slip-host` |
| Windows, started manually | `%APPDATA%\slip-host` |

The folder contains `host.crt`, `host.key` and `token`. Keep `host.key` and `token` secret. To keep the same fingerprint after reinstalling a host, back up and restore this folder.

### Change the port

This example uses port 5000.

**Linux**: add the port to `SLIP_OPTIONS` in `/etc/default/slip-host`:

```ini
SLIP_OPTIONS=--port 5000
```

Then restart the service, which ends all sessions, and open UDP port 5000 in the firewall if one is enabled:

```bash
sudo systemctl restart slip-host
```

**Windows**: run this command as administrator. Include any other options you use, because it replaces all of them. The firewall rule of the installer allows every port.

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --install-service --port 5000
```

**Viewer**: add the port to the address, such as `myserver:5000`. This also works in links (`slip://myserver:5000`), in connection files, and for VMs on a Proxmox node (`node:5000/101`).

## Linux only

| Option | Description |
| --- | --- |
| `--service` | Run as the system service |
| `--local-desktop use\|ignore\|only` | How to handle [existing local sessions](/slipstream/host/local-desktop/). Default: `use`. Service only |
| `--no-microphone` | Do not offer the viewer's microphone to programs |
| `--no-printer` | Do not offer the viewer's printer to programs |
| `--usb` | Let viewers attach [USB devices](/slipstream/viewer/devices/#usb-devices). Service only |
| `--no-usb` | Do not let viewers attach USB devices to VMs. Proxmox and other QEMU hosts only |
| `--qemu SOCKET` | Share a VM through the control socket of a QEMU process with a D-Bus display |

## Windows only

These options require administrator rights. The installer uses them automatically.

| Option | Description |
| --- | --- |
| `--local-monitors auto\|on\|off` | Whether to lock Windows and turn the [physical monitors](/slipstream/host/windows/#virtual-display) back on when no viewer is connected. `auto` does so if there are any. Default: `auto`. Service only |
| `--local-sound` | Keep playing sound at the computer while its monitors are off for a viewer. By default, its speakers are muted during that time. Service only |
| `--install-service` | Install the service or change its options. All other options are passed to the host |
| `--remove-service` | Stop and remove the service |
| `--install-display FOLDER` | Install the virtual display driver from a folder |
| `--remove-display` | Remove the virtual display driver |
