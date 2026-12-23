---
title: Keys and mouse
description: Shortcuts, which keys reach the remote desktop, and playing games.
---

## The viewer's own shortcuts

| Keys | |
| --- | --- |
| Ctrl+Alt+Enter | Full screen on and off |
| Ctrl+Alt+M | Open the settings |
| Ctrl+Alt+G | Lock the mouse, or free it |

Everything else goes to the remote desktop.

## Keys that your own computer keeps

- **Ctrl+Alt+Del** always stays with the computer you sit at. Use the button on the bar to press it on the remote desktop.
- **The Windows key** goes to the remote desktop while a *Windows* viewer has the focus. In full screen, Alt+Tab does too.
- **On Linux and macOS** the window system decides which shortcuts it keeps for itself.

## Keyboard layouts

Keys are sent by their place on the keyboard, not by the letter on them. Set the remote desktop to the layout of the keyboard in front of you. Different layouts on the two sides have not been tested much.

## Games

Most programs want to know *where* the mouse is. Games want to know *how far it moved*, and hide the pointer. The viewer handles both:

1. When a program on the host hides the pointer, **click** in the picture. The mouse is locked, and the game gets its movements.
2. When the pointer shows again, for example in the game's menu, the mouse is free again.

**Ctrl+Alt+G** locks and frees it by hand at any time. Turn off **Lock the mouse in games** if a program hides the pointer and you do not want this.

The host has to know about it as well, which every 0.1 release does. This was tested with test programs more than with real games, so reports are welcome.
