---
title: Windows hosts
description: Install and configure the Windows host, including access rules, and the virtual display.
---

## Install

Run `slip-host-…-setup.exe` on Windows 10 or 11 (x86-64) and select the components:

| Component | Description |
| --- | --- |
| **Slipstream host** | The host, and a firewall rule that allows UDP connections to it on private and domain networks |
| **Allow on public networks** | Extends the firewall rule to public networks. Windows classifies new networks as public, including VM networks. Clear this option if the computer is connected to a real public network |
| **Virtual display** | Display driver for any resolution and multiple screens. Much faster in VMs |
| **USB, microphone, and camera** | Off by default. Lets the host use the USB devices, the microphone, and the camera of the viewer. Installs the driver [usbip-win2](/slipstream/viewer/devices/#driver-for-windows-hosts) |
| **Start with Windows** | Installs a service that starts with Windows and shares the login screen |

The installer is not signed yet. If Windows shows a warning, select **More info**, then **Run anyway**.

### Silent install

Run the installer as administrator with `/S`. Use `/D` to set the install folder, and `/USB` to include USB, microphone, and camera passthrough.

```bat
slip-host-0.10.0-setup.exe /S
```

## Session sharing

The Windows host shares the **console session**: the desktop of the user logged in at the computer, the login screen, the lock screen, and UAC prompts. It does not create separate sessions for multiple users.

If no user is logged in, enter your password twice: once in the viewer, and once on the Windows login screen.

## Access

- **Administrators** can always connect.
- **Other users** can connect only while no other user is logged in. They are disconnected when another user logs in.

Supported accounts are local accounts (`ann`), domain accounts (`CORP\ann` or `ann@corp.example`), and Microsoft accounts (email address). Accounts without a password and Windows PINs do not work.

You can also connect with a **pairing key**, which gives full access to the console session. To show it, run this command as administrator:

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --show-key
```

## Virtual display

The virtual display driver adds up to four software screens of any size. It is much faster than the emulated graphics cards in VMs.

:::note[Physical monitors]
Physical monitors are off while a viewer is connected. When you close the viewer, the host locks Windows and turns the monitors back on within a few seconds. If the connection breaks, it waits 15 seconds first, in case you reconnect. The host then opens the sign-in screen. The next viewer has to sign in there.

The computer's speakers are muted while its monitors are off, and only the viewer plays the sound. When the viewer disconnects, the volume goes back to what it was. To hear the sound at the computer too, use the service option [`--local-sound`](/slipstream/host/options/).

VMs have no physical monitors. The VM's console, such as the one in Proxmox, shows the desktop until the first viewer connects. After that it stays dark, and the session stays unlocked for the next viewer. To change either behavior, use the service option [`--local-monitors`](/slipstream/host/options/).
:::

### Driver certificate

Windows only loads drivers signed by a trusted publisher. Slipstream does not have a Microsoft signature, so the installer adds its own certificate to the computer's trusted publishers and root certificates.

Each build creates a new certificate and deletes its private key after signing the driver. The certificate cannot be used to sign anything else. Uninstalling the host removes it.

### Without the virtual display

If you do not install the virtual display, the host shares the main screen at the resolutions Windows offers. The monitor stays on and shows what the viewer sees. It gets its own resolution back when the viewer disconnects. In a VM, the emulated graphics card limits the frame rate to 15 to 37 FPS.

## Change options

Run `--install-service` as administrator with the new options. This replaces all previous options and restarts the service. Installing an update keeps them.

```bat
"C:\Program Files\Slipstream\host\slip-host.exe" --install-service --fps 120 --bitrate-mbps 200
```

See [Host options](/slipstream/host/options/) for the full list. To use another port, see [Change the port](/slipstream/host/options/#change-the-port). To accept only the pairing key, use `--no-login`.

## Notes

- **Audio** requires a sound device. Many VMs do not have one. In Proxmox, add *Intel HD Audio*.
- **Ctrl+Alt+Del** from the viewer requires the service.
- **Log file**: `C:\ProgramData\Slipstream\host.log`, readable by administrators only.
- **VM graphics**: with the virtual display, any emulated graphics card works, including VirtIO-GPU, standard VGA, and QXL.

## Update

Run the newer installer. It replaces the installed version.

## Uninstall

Uninstall **Slipstream host** under *Settings > Apps*. This removes the service, display driver, certificate, and firewall rule. The host's certificate, keys, and log remain in `C:\ProgramData\Slipstream`. Delete the folder if you no longer need them.
