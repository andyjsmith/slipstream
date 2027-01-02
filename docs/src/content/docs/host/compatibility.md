---
title: Compatibility
description: Tested distributions, desktops, display managers, hypervisors, and viewers.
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

All Linux tests ran in virtual machines without a GPU. All rows are x86-64 unless marked arm64. Each test logged in from a viewer at 1920x1080, checked the picture, and used the mouse or keyboard.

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
| | KDE Plasma 6 | Wayland | SDDM | ✅ | ✅ |
| **Ubuntu 24.04** | GNOME 46 | Wayland | GDM | ✅ | ✅ |
| | KDE Plasma 5.27 | X11 | SDDM | ✅ | ❌ On Wayland. ? on X11 |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| **Ubuntu 24.04 (arm64)** | XFCE, MATE | X11 | None | ✅ | ? |
| **Ubuntu 22.04** | XFCE | X11 | LightDM | ✅ | ✅ |
| | KDE Plasma 5.24 | X11 | SDDM | ✅ | ❌ On Wayland. ? on X11 |
| **Debian 13** | GNOME 48 | Wayland | GDM | ✅ | ✅ |
| | KDE Plasma 6.3 | Wayland | SDDM | ✅ | ✅ |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| **Debian 12** | GNOME 43 | Wayland | GDM | ✅ | ✅ |
| | KDE Plasma 5.27 | X11 | SDDM | ✅ | ❌ On Wayland. ? on X11 |
| | XFCE | X11 | LightDM | ✅ | ✅ |
| **openSUSE Tumbleweed** | KDE Plasma 6 | Wayland | None | ✅ | ? |
| | XFCE | X11 | LightDM | ✅ | ✅ |

KDE on Wayland needs Plasma 6, because older versions have no interface for keyboard and mouse input. On systems with Plasma 5, Slipstream starts Plasma on X11 instead.

Other distributions, including Arch Linux, RHEL 9, Linux Mint, and Alpine, are not tested. There are no packages for Arch Linux and Alpine.

## Frame rate by desktop

Every tested desktop except COSMIC is well above 60 FPS at 1080p on 4 CPUs without a GPU. See [Performance](/slipstream/host/performance/#frame-rate-by-desktop) for the numbers.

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
| Windows 11 on Arm | ? Starts, but has not been used |
| Windows 10 | ? |
| Linux on X11 | ✅ Fedora 44 |
| Linux on Wayland | ? |
| Linux on arm64 | ? Builds, but has not been run |
| macOS 12 or newer | ? Video, sound, and links work on macOS 15 with an Intel processor. Keyboard, mouse, and Apple silicon have not been tried |
