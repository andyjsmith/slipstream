---
title: libslipstream
description: Embed a remote desktop in another application, or start the viewer from it.
---

There are four ways to integrate Slipstream into another application:

| Method | You implement | Use for |
| --- | --- | --- |
| Start the viewer | A command | Management tools that open one window per host |
| C library (`libslipstream`) | Rendering and input | Remote desktops embedded in your own window |
| Rust crates | Rendering and input | Rust applications, custom decoders, command-line tools |
| [Browser client](/slipstream/technical/web/) | A web server | Remote desktops in web applications |

All of them support Slipstream hosts and VM consoles on Proxmox.

## Start the viewer

```
slip-viewer slip://ann@myserver --password-file - --accept-new
slip-viewer slip://root@pam@node/101 --password-file - --fingerprint HEX
```

With `--password-file -`, the viewer reads the password from the first line of standard input. On Proxmox, this can also be a login ticket or an API token secret. Do not pass passwords on the command line, because other programs can read it.

See [Command line](/slipstream/viewer/command-line/) for all options.

## C library

The library handles the connection, login, video decoding, and audio playback. Your application draws the decoded picture and forwards input, the clipboard, and files.

Each release includes `libslipstream-VERSION-SYSTEM.tar.gz` with the library, the header [slipstream.h](https://github.com/andyjsmith/slipstream/blob/main/crates/capi/include/slipstream.h) and an example. To build it from source:

```
cargo build --release -p slip-capi     # target/release/libslipstream.so or .dylib
scripts/windows.sh capi                # dist/slipstream.dll and import library
```

Linux and macOS builds require FFmpeg's libavcodec. `docker/ffmpeg.sh` builds a minimal static version. Windows builds do not need FFmpeg.

### Example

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

[shot.c](https://github.com/andyjsmith/slipstream/blob/main/crates/capi/examples/shot.c) is a complete example that saves a screenshot and sends key presses.

### Usage notes

- **Threads.** Callbacks run on the library's threads. Copy the data you need and pass it to your UI thread, for example with `g_idle_add`, `PostMessage`, or `QMetaObject::invokeMethod`. Do not call `slip_close` from a callback, and do not block a callback on the thread that calls `slip_close`.
- **Flow control.** The host sends few new frames until `on_picture` returns. If your application is slow, frames are skipped instead of queued.
- **Changed areas.** `changed` lists the areas to copy from the picture. After a resize, it covers the whole picture.
- **Host verification.** Respond to `SLIP_TRUST` with `slip_trust`. This event occurs for unknown hosts, unless `accept_new` is set, and always when a known host's fingerprint changed. Always show changed fingerprints to the user. If you set `fingerprint`, only that host is accepted and the event does not occur.
- **Login.** Respond to `SLIP_LOGIN` with `slip_login`.
- **Reconnecting.** After `SLIP_LOST`, the library reconnects automatically. After `SLIP_ENDED`, it does not.
- **Resizing.** Call `slip_change_screens` after your window was resized, with a short delay. Some desktops cannot be resized, and computers with a real monitor keep their resolution unless `size` is `SLIP_SIZE_VIEWER`. So always scale the picture from `on_picture` to your window.
- **Keyboard.** Send scan codes, not characters. The remote system applies its own keyboard layout.
- **Clipboard.** `SLIP_CLIPBOARD`, `SLIP_COPIED_IMAGE`, and `SLIP_COPIED_FILES` report what was copied on the remote desktop. Send what was copied locally with `slip_clipboard`, `slip_copy_image`, and `slip_copy_files`. The flags in `SLIP_ACCEPTS` say what the host supports. Copied files are already on the local computer when the event occurs.
- **Files.** `slip_send_files` sends files to the remote user's `Downloads` folder. `SLIP_TRANSFER` reports the progress, `SLIP_TRANSFER_ENDED` the result, and `slip_cancel_transfer` cancels.
- **Cursor.** `SLIP_CURSOR` contains the cursor image. Set it as your window's cursor for the lowest latency.
- **Relative mouse.** When a game hides the pointer, `SLIP_CURSOR` has no image. If `slip_takes_motion` returns true, lock the local pointer and send movement with `slip_mouse_motion`. The viewer does this on the first click and releases the pointer when the cursor is shown again.

### License

The library is licensed under MIT and can be used in applications with any license. On Linux and macOS, it contains FFmpeg's H.264 decoder, which is licensed under LGPL 2.1 or later. If you distribute the library, include that license and state where to get the source (`docker/ffmpeg.sh`). The Windows library does not contain FFmpeg.

## Rust crates

| Crate | Contents |
| --- | --- |
| `slip-proto` | Protocol messages, lossless tiles, and audio packets. Does no I/O |
| `slip-net` | QUIC transport: connecting, host verification, login, and receiving frames |
| `slip-client` | Code shared by the viewer and the C library: reconnecting, prompts, decoding, and audio |

`slip-client::link::start` runs a complete connection and reports events. `slip-client::canvas::Canvas` converts frames to BGRA pictures. The [probe](https://github.com/andyjsmith/slipstream/blob/main/crates/probe/src/main.rs) is a small example that uses `slip-net` directly.

The crates are not published on crates.io, and their APIs may change. For the wire format, see [Protocol](/slipstream/technical/protocol/).
