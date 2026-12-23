---
title: Slipstream in other programs
description: Starting the viewer from other programs, or putting a remote desktop into your own window with libslipstream.
---

`libslipstream` puts a Slipstream desktop, or a virtual machine's own screen on Proxmox, into any program. It connects, logs in, decodes and plays sound. The program gets ready pictures to draw and passes on keys, mouse and clipboard texts.

There are three ways to use Slipstream from elsewhere:

| | What you write | Good for |
| --- | --- | --- |
| Start the viewer | One command | Management tools that open a window per machine |
| The C library | Drawing and input | Consoles inside your own window |
| The Rust crates | The same, with more choice | Rust programs, other decoders, headless tools |

## Starting the viewer

```
slip-viewer slip://ann@myserver --password-file - --accept-new
slip-viewer slip://root@pam@node/101 --password-file - --fingerprint HEX
```

The first line of the standard input is the password. On Proxmox that may also be a login ticket or the secret of an API token, so a program that is already logged in there needs no password. Never put a password on the command line: every program on the computer can read it there.

## The C library

A release has `libslipstream-VERSION-SYSTEM.tar.gz` with the library, the header [slipstream.h](https://github.com/andyjsmith/slipstream/blob/main/crates/capi/include/slipstream.h) and an example. To build it here:

```
cargo build --release -p slip-capi     # target/release/libslipstream.so or .dylib
scripts/windows.sh capi                # dist/slipstream.dll and what links to it
```

It needs FFmpeg's libavcodec at build time on Linux and macOS (`docker/ffmpeg.sh` makes a small one that ends up inside the library), and nothing on Windows.

The whole of it:

```c
static void on_event(void *user, const slip_event *e);     /* status, questions, cursor, clipboard */
static void on_picture(void *user, const slip_picture *p); /* copy p->changed out of p->pixels, ask for a redraw */

slip_options o = {
    .abi = SLIP_ABI, .address = "slip://node/101", .user = "root", .password = password,
    .settings = slip_default_settings(), .on_event = on_event, .on_picture = on_picture,
};
const char *why;
slip_client *c = slip_connect(&o, &why);
slip_mouse_move(c, 0, x, y);
slip_key_scancode(c, 0x1e, true);
slip_close(c);
```

[shot.c](https://github.com/andyjsmith/slipstream/blob/main/crates/capi/examples/shot.c) is a complete program that saves a picture and types.

Things to know:

- **Callbacks come from the library's threads.** Copy what you need and hand it to the thread that draws (`g_idle_add`, `PostMessage`, `QMetaObject::invokeMethod`). Do not call `slip_close` from a callback, and do not let one wait for the thread that closes.
- **Slow programs are fine.** The host waits until `on_picture` has returned before it sends much more. While a program is busy, frames are left out instead of piling up.
- **`changed` says what to copy.** Usually that is a small part of the picture. After a change of size it is everything.
- **Questions.** `SLIP_TRUST` and `SLIP_LOGIN` wait for `slip_trust` and `slip_login`. A host nobody has seen before is a question unless `accept_new` is set. One whose identity has *changed* always is, so show that one to a person. With `fingerprint` nothing is asked and nothing else accepted.
- **The connection comes back by itself** after `SLIP_LOST`. Only after `SLIP_ENDED` it does not.
- **Resizing.** Call `slip_change_screens` when your window has its new size, best a moment after the last change. Desktops that cannot change keep their size, so always draw what `on_picture` brings, scaled to fit.
- **Keys go by place, not by letter.** Pass the key's scan code. The keyboard layout is the remote system's business.
- **Games** hide the pointer, which arrives as a `SLIP_CURSOR` without a picture, and want movements instead of places. Lock your pointer then and call `slip_mouse_motion`, if `slip_takes_motion` says that the host is new enough. The viewer does so on the first click, until the pointer shows again.
- **Cursor.** `SLIP_CURSOR` brings its shape. Draw it as your window's own pointer, which feels faster than any picture of it.

The library is under the MIT license, unlike the host, so programs under any license can use it. On Linux and macOS it contains FFmpeg's decoder, which is under the LGPL 2.1 or later: whoever passes the library on has to include that license, and say where the source is (`docker/ffmpeg.sh`). On Windows there is no FFmpeg in it.

## The Rust crates

| Crate | |
| --- | --- |
| `slip-proto` | The messages, picture tiles and sound packets. No input or output |
| `slip-net` | QUIC: dialing, recognizing hosts, logging in, receiving frames |
| `slip-client` | What the viewer and the C library share: reconnecting, questions, decoding, sound |

`slip-client::link::start` runs a whole connection and reports events. `slip-client::canvas::Canvas` turns frames into BGRA pictures. The [probe](https://github.com/andyjsmith/slipstream/blob/main/crates/probe/src/main.rs) is a small program that uses `slip-net` alone.

The crates are not on crates.io, and their interfaces may still change. What goes over the network is in [the protocol](/slipstream/technical/protocol/).
