---
title: Keyboard and mouse
description: Keyboard shortcuts, reserved keys, keyboard layouts, and mouse locking for games.
---

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+Alt+Enter | Toggle full screen |
| Ctrl+Alt+M | Open the settings |
| Ctrl+Alt+G | Lock or release the mouse |

The viewer sends all other keys to the remote desktop, except those your operating system reserves.

## Reserved keys

- **Ctrl+Alt+Del** is always handled by your local computer. Use the **Ctrl+Alt+Del** button on the toolbar instead.
- **Windows key**: the Windows viewer sends it to the remote desktop while the viewer has focus.
- **Alt+Tab**: the Windows viewer sends it to the remote desktop in full screen only.
- **Linux and macOS**: the desktop environment determines which shortcuts it reserves.

## Keyboard layouts

The viewer sends key positions, not characters. Set the remote desktop to the same layout as your local keyboard. Using different layouts has had little testing.

## Games

Most applications use absolute mouse positions. Many games hide the pointer and need relative movement instead.

1. When an application on the host hides the pointer, click in the viewer. The viewer locks the mouse and sends relative movement.
2. When the application shows the pointer again, the viewer releases the mouse.

Press **Ctrl+Alt+G** to lock or release the mouse manually. To turn off automatic locking, turn off **Lock the mouse in games** in the settings.

This feature was tested with test programs. It has had little testing with real games.
