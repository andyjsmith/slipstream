---
title: How it works on Windows
description: The service, the display driver, capture and input on Windows.
---

## The service

The service *Slipstream* runs with the system's rights, but services live in a session without a screen. It therefore starts the host as a second process **in the session that is at the screen**, with the system's rights, and watches it:

- When another user's session comes to the screen, it ends the host there and starts one in the new session. The viewer reconnects by itself.
- When the host fails, it is started again, after longer and longer pauses.
- It presses Ctrl+Alt+Del on behalf of the host. Windows allows that only to services, and only if a policy says so. The service sets this policy for that moment and restores it.

The system's rights let the host follow Windows to the *secure desktop*, where the login screen and the prompts for administrator rights are.

## Capture and input

- **Pictures** come from Desktop Duplication, with the changed areas. Changes of the screen's mode, the lock screen and administrator prompts all end a duplication, and the host starts another.
- **Input** goes through `SendInput`, as scan codes.
- **Sound** is recorded from the default output with WASAPI's loopback.
- **Logins** use `LogonUser` as a login over the network.

## The display driver

`driver/` holds an *indirect display driver* (IddCx), which runs in user mode. A mistake in it cannot crash Windows.

It offers four monitors. The host controls it with a single request: screen number, width, height and refresh rate, where a width of 0 removes the screen. Only the system and administrators may send it. The driver takes the pictures that Windows gives it and drops them, because the host captures the desktop itself.

All four are connected from the start, whether used or not. Windows arranges its screens anew by its own ideas whenever one comes or goes, and changing the size of one that stays avoids that.

The host then arranges the desktop on these screens and turns the others off, and does so again when Windows changes its mind. Scaling is set in the way Windows' own Settings app does it, which is not documented.

### Signing

Windows wants the driver's catalog signed by a publisher that the computer trusts. The build script makes a certificate for one build, signs with it, and throws the private key away. The installer adds the certificate to the trusted publishers and roots, and the uninstaller removes it. Test mode is not needed, and Secure Boot can stay on, since this kind of driver runs in user mode.
