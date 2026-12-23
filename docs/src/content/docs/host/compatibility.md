---
title: Compatibility
description: Tested distributions, desktops, display managers, hypervisors and viewers.
tableOfContents:
  maxHeadingLevel: 3
---

This page lists what has been tested, and the result. For requirements and known issues, see [Linux desktops](/slipstream/host/linux-desktops/) and [Windows](/slipstream/host/windows/).

| Symbol | Meaning |
| --- | --- |
| ✅ | Tested, works |
| ⚠️ | Tested, works with the limitation given |
| ❌ | Tested, does not work |
| ? | Not tested |

All Linux tests ran in virtual machines without a GPU. Each test logged in from a viewer at 1920x1080, checked the picture, and used the mouse or keyboard.

- **New session**: the viewer logs in and Slipstream starts a virtual session.
- **Local session**: the user is already logged in at the computer, and the viewer [takes over that session](/slipstream/host/local-desktop/).

## Linux distributions

| Distribution | Desktop | Session type | Display manager | New session | Local session |
| --- | --- | --- | --- | --- | --- |
| **Fedora 44** | GNOME 50 | Wayland | GDM | ✅ | ✅ |
| | KDE Plasma 6 | Wayland | GDM | ✅ | ✅ |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| | MATE, Cinnamon, LXDE, LXQt | X11 | None | ✅ | ? |
| | Budgie, Sway, labwc, COSMIC, niri | Nested Wayland | None | ⚠️ One screen | Not supported |
| **Fedora 43** | GNOME 49 | Wayland | GDM | ✅ | ✅ |
| | KDE Plasma 6 | Wayland | SDDM | ✅ | ✅ |
| **AlmaLinux 10** | GNOME 47 | Wayland | GDM | ✅ | ✅ |
| **Ubuntu 26.04** | GNOME 50 | Wayland | GDM | ✅ | ? |
| | KDE Plasma 6 | Wayland | SDDM | ✅ | ✅ [1] |
| **Ubuntu 24.04** | GNOME 46 | Wayland | GDM | ✅ [1] | ✅ [1] |
| | KDE Plasma 5.27 | X11 | SDDM | ✅ [1] | ❌ On Wayland. ? on X11 |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| **Ubuntu 22.04** | XFCE | X11 | LightDM | ✅ | ✅ |
| | KDE Plasma 5.24 | X11 | SDDM | ✅ [1] | ❌ On Wayland. ? on X11 |
| **Debian 13** | GNOME 48 | Wayland | GDM | ✅ | ✅ |
| | KDE Plasma 6.3 | Wayland | SDDM | ✅ [1] | ✅ |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| **Debian 12** | GNOME 43 | Wayland | GDM | ❌ | ❌ |
| | KDE Plasma 5.27 | X11 | SDDM | ✅ [1] | ❌ On Wayland. ? on X11 |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| **openSUSE Tumbleweed** | KDE Plasma 6 | Wayland | None | ✅ [1] | ? |
| | XFCE | X11 | LightDM | ✅ [1] | ✅ [1] |

[1] Needs a build newer than release 0.1.0.

GNOME needs version 45 or newer, and KDE on Wayland needs Plasma 6. Older versions have no interface for keyboard and mouse input. On systems with Plasma 5, Slipstream starts Plasma on X11 instead.

Other distributions, including Arch Linux, RHEL 9, Linux Mint and Alpine, are not tested. There are no packages for Arch Linux and Alpine.

## Frame rate by desktop

Measured on Fedora 44 at 1080p in a VM with 4 CPUs and no GPU. For other measurements and for a comparison with RDP and VNC, see [Performance](/slipstream/host/performance/).

| Desktop | Session type | Browser animation, viewer limited to 60 FPS |
| --- | --- | --- |
| MATE | X11 | 60 FPS |
| LXDE, LXQt | X11 | 60 FPS |
| XFCE | X11 | 59 FPS |
| Budgie, Sway | Nested Wayland | 59 FPS |
| labwc | Nested Wayland | 56 FPS |
| GNOME | Wayland | 55 FPS |
| COSMIC | Nested Wayland | 54 to 55 FPS |
| Cinnamon | X11 | 50 to 54 FPS |
| KDE Plasma | Wayland | 51 FPS |
| niri | Nested Wayland | 37 to 39 FPS |

## Windows hosts

| Version | Result |
| --- | --- |
| Windows 11 | ✅ |
| Windows 10 | ✅ |
| Windows Server | ? |
| Windows on Arm | Not supported |

## Hypervisors

The host runs inside the VM, so most hypervisors work without any setup. The exception is KDE on Wayland, which needs a virtual graphics card with a render node.

| Hypervisor | Virtual graphics card | GNOME | KDE Plasma (Wayland) | XFCE | Windows 10 |
| --- | --- | --- | --- | --- | --- |
| **Proxmox VE, QEMU/KVM** | VirtIO-GPU | ✅ | ✅ | ✅ | ✅ |
| | SPICE (QXL), standard VGA | ✅ | ⚠️ Needs [`vgem`](/slipstream/host/linux-desktops/#kde-plasma), slower | ✅ | ? |
| **VMware Workstation 26** | Default (SVGA II) | ✅ | ✅ | ✅ | ✅ |
| **VirtualBox 7.2** | VMSVGA | ✅ | ✅ | ✅ | ✅ |
| **VMware ESXi, vSphere** | Default (SVGA II) | ? | ? | ? | ? |
| **Hyper-V** | Default | ? | ? | ? | ? |

- The VMware and VirtualBox tests used Debian 13 and Windows 10, without 3D acceleration.
- ESXi uses the same virtual graphics card as VMware Workstation, so it is likely to work.
- Frame rates were not compared between hypervisors.

[VM consoles](/slipstream/host/proxmox/), which do not need the host inside the VM, are only available on Proxmox VE. They are tested on Proxmox VE 9.3.

## Viewers

| System | Result |
| --- | --- |
| Windows 11 | ✅ |
| Windows 10 | ? |
| Linux on X11 | ✅ Fedora 44 |
| Linux on Wayland | ? |
| macOS 12 or newer | ? Builds, but has not been run |
