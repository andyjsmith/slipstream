---
title: Host troubleshooting
description: Log locations, error messages, and solutions.
---

## Logs

### Linux

The service log contains logins and login errors:

```bash
journalctl -u slip-host -e
```

Each user's session has its own log while the service is running. Replace `1000` with the user ID from `id -u NAME`:

```bash
sudo cat /run/slipstream/1000/log
```

On a Proxmox node, each VM has its own log. Replace `101` with the VM ID:

```bash
cat /run/slipstream/machine-101/log
```

Logs from desktop components, such as `kwin` and `gnome-shell`, are available while the session is running:

```bash
sudo sh -c 'ls /run/user/1000/slip-session.*/logs/ /tmp/slip-session.*/logs/'
```

### Windows

Open `C:\ProgramData\Slipstream\host.log` as administrator.

## "It did not start"

The viewer shows the last line of the session log. Common messages:

| Message | Solution |
| --- | --- |
| `no desktop is installed` | Install a desktop environment, such as XFCE |
| `unknown desktop '…'` | Correct the name in `/etc/slip-host/desktop` or `~/.config/slip-host/desktop`. See [valid names](/slipstream/host/linux/#choose-the-desktop-environment) |
| `Xvfb is needed for X11 desktops`, or the same for `xauth` | Install the [required packages](/slipstream/host/linux/#requirements) |
| `KDE cannot share its screen with this graphics card` | On Proxmox and other QEMU/KVM hypervisors, set the VM's display to VirtIO-GPU. Otherwise, see [KDE Plasma](/slipstream/host/linux-desktops/#kde-plasma) |
| `KDE cannot share its screen, because … may not use the graphics device` | Run the command shown in the message, then log out and back in |
| `it takes too long` | The desktop did not start within 60 seconds. Check that the host has enough memory |
| `the session ended at once` | On Fedora, run `sudo semodule -l \| grep slip` to check that the SELinux module is loaded. If it is missing, reinstall the package |

"You have no desktop open at the computer that can be shared" means that the host uses [`--local-desktop=only`](/slipstream/host/local-desktop/#configuration) and you have no local session.

## Login errors

- **"This account cannot have a desktop"**: `root` is not allowed. Use another account.
- **"This account is locked or its password has expired"**: check `journalctl` for the PAM error. Accounts without a valid shell may also be rejected.
- **"Wrong user name or password" with the correct password**: a PAM module may require a second factor, which is not supported.

## A new session starts instead of the local one

- The desktop may not be [supported](/slipstream/host/local-desktop/#supported-desktops). The service log then contains `the desktop that user … has open at the computer is of a kind that cannot be shared`.
- The local session must be active on the screen, not behind another user's session.
- If you already have a Slipstream session, the viewer connects to it first. Log out of it to use the local session.

## Monitor, keyboard, or mouse do not work at the host

- **The monitor stays off after the viewer disconnects**: wait 20 seconds, then press a key.
- **The monitor stays black on X11**: run this command from a text console (Ctrl+Alt+F3) or over SSH. Replace `:0` with your display number.

  ```bash
  DISPLAY=:0 slip-host --show-screen
  ```

- **The keyboard and mouse do not respond**: a viewer is connected. Press Ctrl+Alt+Del to take the session back.
- **The monitor stays off on Windows after the viewer disconnects**: wait 20 seconds, then move the mouse. If it is still off, check `host.log` for `the computer's own monitors stay off`. `net stop Slipstream` turns the monitor back on.

## Low frame rate on a Windows computer with an NVIDIA graphics card

Some versions of NVIDIA's driver do not let the virtual display use the graphics card. Windows then draws the virtual screens on the processor. The desktop and videos still reach 60 FPS, but games and 3D programs can be slower. With `--stats`, the log of the host shows `opening the graphics card failed with 0x8007000e` shortly after the first viewer connects.

Restart the computer, or install another version of NVIDIA's driver. The virtual display tries the graphics card again after each restart.

## The mouse and keyboard do nothing on a Windows computer

If `C:\ProgramData\Slipstream\host.log` contains `Windows does not take keys and mouse events from programs anymore`, Windows itself has stopped accepting input from every program, not only from Slipstream. The mouse and keyboard at the computer still work. Restart the computer.

## The Windows virtual display is missing

The installer shows a message if Windows rejects the driver, for example because of a company policy. The host works without it, but is slower in VMs. To retry, run this command as administrator:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --install-display "C:\Program Files\Slipstream\host\display"
```

## Test a host from the command line

`slip-probe` connects to a host, prints statistics and can save a screenshot. It must be [built from source](/slipstream/technical/building/).

```bash
SLIP_PASSWORD=… slip-probe myserver --user ann --fingerprint HEX --seconds 5 --shot picture.ppm
```
