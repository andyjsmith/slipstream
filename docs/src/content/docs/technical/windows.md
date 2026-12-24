---
title: Windows internals
description: The Windows service, capture, input, and the display driver.
---

## Service

The *Slipstream* service runs as SYSTEM in session 0, which has no desktop. It starts the host as a separate SYSTEM process **in the active console session** and monitors it:

- When another user's session becomes active, the service stops the host and starts a new one in that session. The viewer reconnects automatically.
- If the host fails, the service restarts it with increasing delays.
- The service sends Ctrl+Alt+Del for the host. Windows only allows services to do this, and only if a policy permits it. The service sets the policy temporarily and then restores it.

Running as SYSTEM gives the host access to the secure desktop, which shows the login screen and UAC prompts.

## Capture and input

- **Screen**: Desktop Duplication, including the list of changed areas. Display mode changes, the lock screen, and UAC prompts end a duplication session, and the host then creates a new one.
- **Input**: `SendInput` with scan codes.
- **Audio**: WASAPI loopback capture of the default output device.
- **Login**: `LogonUser` with a network logon.

## Display driver

`driver/` contains an indirect display driver (IddCx). It runs in user mode, so a driver error cannot crash Windows.

The driver provides four monitors. The host controls it with a single request that contains the screen number, width, height, and refresh rate. A width of 0 turns the screen off. The refresh rate is always at least 60 Hz, because Windows does not switch from 60 Hz to a lower rate. For lower frame rates, the host only captures less often. Only SYSTEM and administrators can send this request. The driver discards the frames it receives, because the host captures the desktop with Desktop Duplication.

All four monitors are always connected, even when unused. Windows rearranges its displays when a monitor is connected or removed. Resizing connected monitors avoids this.

The host sets the display layout and disables unused monitors. If Windows changes the layout, the host applies it again. Display scaling uses the same undocumented API as the Windows Settings app.

### Signing

Windows requires the driver catalog to be signed by a trusted publisher. The build script creates a certificate, signs the catalog, and deletes the private key. The installer adds the certificate to the trusted publishers and root certificates, and the uninstaller removes it. Test mode is not required, and Secure Boot can stay enabled, because the driver runs in user mode.
