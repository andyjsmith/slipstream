---
title: Protocol
description: Wire format reference for implementing a compatible client or host.
---

This page describes protocol version 12. Host and client must use the same protocol version. It increases only with incompatible changes, see [Compatibility](#compatibility). If this page and the code in [slip-proto](https://github.com/andyjsmith/slipstream/blob/main/crates/proto/src/lib.rs) differ, the code is authoritative.

To embed a remote desktop in an application, use [libslipstream](/slipstream/technical/library/) or the [browser client](/slipstream/technical/web/), which implement the protocol.

## Connection

- **Transport**: QUIC (RFC 9000) with datagrams (RFC 9221) on UDP port 47800, using TLS 1.3.
- **Certificate**: usually self-signed. The client identifies the host by the SHA-256 hash of the DER-encoded certificate. If the hash is unknown or changed, the client must ask the user or fail. The client must also verify the handshake signature. Proxmox nodes use their own certificate, and the Proxmox API returns its fingerprint at `/nodes/NODE/certificates/info`.
- **Keepalive**: each side sends data at least once per second. The connection times out after 5 seconds without data.
- **Address format**: `slip://HOST[:PORT][/MACHINE]`. `MACHINE` is a VM, identified by its ID on Proxmox.

### Version negotiation

Both sides offer these ALPN names, in this order:

| ALPN name | Meaning |
| --- | --- |
| `slip/12` | Protocol version 12 |
| `slip-version` | Fallback if there is no common version |

If `slip-version` is selected, the host closes the connection with code 6. The reason contains its protocol version and release, such as `9 0.6.0`. This mechanism stays the same in all protocol versions.

### Compatibility

New releases can add to the protocol without a new version. Clients and hosts must therefore follow these rules:

- **Unknown messages**: skip a `ServerMsg` or `ClientMsg` with an unknown number. Close a stream whose `Opening` is unknown.
- **Extra bytes**: ignore bytes at the end of a message, after the last field you know. They are fields from a newer release.
- **Missing fields**: if a message ends early, the missing fields are zero: false, no value, or an empty list.

New fields are only added at the end of messages, never inside structures that are part of a message or a list. The numbers of existing messages do not change. `Accepts` and `Offer` tell whether the other side supports a feature.

The version increases if older programs could not work with newer ones. This may still happen before version 1.0.

## Message encoding

Each message starts with its length as a 32-bit little-endian integer, at most 4 MiB. The message follows in [postcard format](https://postcard.jamesmunns.com/wire-format):

- `u8`, `i8`, and `bool` use one byte. Larger integers are LEB128 varints. Signed integers are zigzag-encoded first.
- Text and lists start with their length as a varint. Fixed-size arrays, such as 32-byte tokens, have no length.
- Structures contain their fields in order.
- Enumerations contain the variant number as a varint, counted from 0, followed by the variant's fields.
- Optional values start with a byte, 0 or 1, followed by the value if present.

## Streams

| Stream | Opened by | Contents |
| --- | --- | --- |
| One bidirectional stream | Client | `ClientHello`, followed by `ServerMsg` messages from the host |
| Any number of unidirectional streams | Client | `ClientMsg` messages. The viewer uses one for input and one for feedback |
| One unidirectional stream per frame | Host | `FrameHeader` with moved areas, video data, lossless pixels |
| One bidirectional stream per document, copied image, or group of files | Both | `Opening`, contents. See [Images and files](#images-and-files) and [Devices](#devices) |
| One bidirectional stream per USB device | Client | `Opening`, USB/IP traffic. See [Devices](#devices) |
| One bidirectional stream while a program films | Client | `Opening`, pictures. See [Devices](#devices) |
| Datagrams | Both | Audio, and the microphone from the client |

Each frame uses its own stream, so a lost packet does not delay other frames. Frames can arrive out of order. The client must order them by `seq` for each screen.

## Login

1. The client sends `ClientHello` with the protocol version, VM (or empty), credentials, supported codecs, settings, and requested screens. The credentials are a user name and password, or the token from a pairing key.
2. The host responds with one of these messages. It can send any number of `Wait` messages first, with a status text such as "Starting the desktop".
   - `Welcome`: login succeeded.
   - `Rejected`: login failed. The kind `Login` means the client can try again with other credentials.
   - `Handoff`: the client must reconnect to the user's host process.
3. After `Handoff`, the client closes the connection and reconnects **from the same local UDP port** to the same address. It must verify the new fingerprint from the `Handoff` message and log in with the included token.

A pairing key has 128 hexadecimal digits: the token, followed by the fingerprint.

On Proxmox, the password can also be a login ticket (`PVE:…`), or an API token secret with `user@realm!name` as the user name.

## Frames

Each frame stream contains a `FrameHeader`, `video_len` bytes of video, `stills_len` bytes of a still image, and compressed lossless pixels. The client draws them in this order, after the moved areas. The maximum total size is 64 MiB.

**Video.** H.264 High profile, 4:2:0, BT.709 limited range, as an Annex B byte stream. Keyframes include SPS and PPS. There are no B-frames, so each frame can be displayed as soon as it is decoded. A frame can also have no video. H.264 is currently the only codec. `ClientHello` and `Welcome` contain codec fields so that others can be added.

**Moved areas.** `moves` lists areas to copy within the displayed picture, for example when a window is dragged or a page is scrolled. The client must do this before it draws the rest of the frame. All areas are read from the picture as it was before the frame, so read all of them before writing any. An area can overlap its own source.

**Changed blocks.** The frame is divided into 16×16 pixel blocks, in row order. `changed` contains run lengths as LEB128 integers, alternating between unchanged and changed blocks and starting with unchanged. The client must copy only the changed blocks from the decoded video. Other blocks may already contain lossless pixels, and after a move the video still shows their old content. Do not draw them from the video.

**Still image.** A JPEG image with small changes. `stills` lists its blocks in the same format as `changed`, and no block is in both lists. The image contains these blocks one after the other, 64 in each row, without gaps. A block at the right or bottom edge of the screen can be smaller than 16×16. Its place in the image is still 16×16, and the rest is padding. The image must not use chroma subsampling, because decoders would blend the colors of unrelated blocks.

**Lossless pixels.** Contains the pixels of all areas in `tiles`, in order, row by row, as 8-bit BGRA. In each row, the first pixel is stored unchanged. Each following pixel is stored as the bytewise difference (modulo 256) from its left neighbor. The data for all areas is compressed together with zstd.

**Resizing.** The first frame after a size change is a keyframe.

**Acknowledgment.** The client sends `Ack` after it has decoded and displayed a frame. The host limits the number of unacknowledged frames, so this controls the frame rate. If the client cannot continue decoding, it sends `RequestKeyframe`.

The host sends no frames while the screen is unchanged.

## Input

| Message | Description |
| --- | --- |
| `MouseMove` | Absolute position on a screen, from 0 to 65535 on each axis. The viewer sends mouse movement at most 500 times per second |
| `MouseMotion` | Relative movement, for applications that hide the pointer. |
| `Wheel` | 120 units per notch. Positive values scroll down and right |
| `Key` | [Linux key code](https://github.com/torvalds/linux/blob/master/include/uapi/linux/input-event-codes.h) for the physical key. The remote desktop applies its keyboard layout |
| `Touch` | A finger on a touchscreen, numbered from 0 to 9. Positions are as in `MouseMove`. Desktops without touch support turn it into mouse clicks, dragging, and scrolling |
| `ReleaseAll` | Releases all keys, buttons, and fingers. Send it when the window loses focus |

## Settings and screens

The client always sends the sizes it would like in `Screens`. `fit` in `Settings` decides whether the host uses them: `Viewer` always does, `Host` never does, and `Auto` does unless the computer has a real monitor.

The client can send `Settings` and `Screens` at any time. The host does not confirm changes. The frames show the resulting size.

`bitrate_mbps` in `Settings` is 0 for automatic bandwidth, 4294967295 for no limit, or a fixed limit.

## Audio, cursor, and clipboard

- **Audio**: 48 kHz, 16-bit little-endian stereo. Each datagram has 964 bytes: a 32-bit little-endian counter and 240 interleaved samples per channel (5 ms). Lost datagrams are not retransmitted.
- **Cursor**: a BGRA image with premultiplied alpha, or no image if the cursor is hidden. The position is not sent.
- **Clipboard**: `Clipboard` contains text of up to 1 MiB, in both directions. Lines end with a line feed.

## Images and files

`Accepts` and `Offer` say whether the other side takes images and files. Do not send them otherwise.

Each copied image and each group of files uses its own bidirectional stream, with the lowest priority. The first message is `Opening`, and the contents follow until the end of the stream:

- **`Image`**: a PNG file of up to 64 MiB, for the clipboard.
- **`Files`**: a list of up to 20,000 files and folders, followed by the contents of all files in the same order, without gaps. `path` contains the names of the folders and the file, and `size` is empty for folders. A folder comes before its contents.
  - With `dropped`, the files are for the user's downloads. Only the client sends these.
  - Otherwise, they are for the clipboard, and limited to 512 MiB.

The other side answers with a result when it has everything: 0 for success, or 1 followed by a text. To cancel, reset the stream. A new copy replaces the previous one, even if that is still being sent.

The names come from the other side. Do not trust them: reject empty names, `.`, and `..`, and replace path separators and other characters that the system does not allow.

## Notices

`Notice` contains a text to show to the user once, for example why a copied file did not arrive.

## Warnings

The host can send `Warnings` about settings that make the desktop slow or limit it, for example the display type of a VM. `fix` is the command that changes the setting on the host, or empty. Each message replaces the previous list. A client can ignore them.

## Devices

The host sends `Accepts` after `Welcome`. The client sends `Offer` after that and after each change.

- **Microphone**: the host sends `Microphone` when a program starts or stops recording. The client sends audio datagrams in the same format as the host, only while recording.
- **Camera**: `camera` in `Offer` lists the sizes of the client's camera, at most 8, with the preferred one first. The host sends `Camera` with one of them when a program starts to film, and without a value when it stops. The client then opens a bidirectional stream and sends `Opening` with `Camera` and this size. Pictures follow, each as a JPEG file of up to 4 MiB, with its length in front as a 32-bit little-endian integer. The host answers each picture with one byte. The client keeps at most 4 pictures without an answer, and leaves out pictures when the network is slower.
- **Printing**: for each document, the host opens a bidirectional stream and sends `Opening` with `Print`, followed by a PDF file of up to 512 MiB until the end of the stream. The client answers with a result, as for [files](#images-and-files).
- **USB**: for each device, the client opens a bidirectional stream and sends `Opening` with `Usb`. The host answers with a result as above. After success, both directions carry the [USB/IP](https://docs.kernel.org/usb/usbip_protocol.html) messages that follow `OP_REP_IMPORT`. Closing the stream removes the device. For a VM, the host translates them to the usbredir protocol, which QEMU speaks.

## Close codes

| Code | Meaning | Client action |
| --- | --- | --- |
| 0 | Normal close | None |
| 1 | Rejected | See the `Rejected` message |
| 2 | Another client connected | Ask the user before reconnecting |
| 3 | Error | Reconnect |
| 4 | The user stopped sharing or logged out, or the VM was turned off | Ask the user before reconnecting |
| 5 | Access is no longer allowed | Show the reason and stop |
| 6 | No common protocol version. The reason contains the host's version, such as `9 0.6.0` | Show which side to update |

If the connection is lost without a close code, reconnect with the same credentials.

## Message reference

Fields are listed in the order they are sent. `[…]` is a list.

### ClientHello (client, sent once)

| Field | Type | Description |
| --- | --- | --- |
| `version` | u32 | 12 |
| `machine` | text | VM name or number, or empty |
| `auth` | 0 `Token`: 32 bytes. 1 `Password`: `user` text, `password` text | |
| `codecs` | [`Codec`] | 0 is H.264 |
| `settings` | `Settings` | `fps` u32, `quality` u8, `bitrate_mbps` u32, `exact` bool, `audio` bool, `mode` (0 `Speed`, 1 `LowCpu`, 2 `LowBandwidth`), `fit` (0 `Auto`, 1 `Viewer`, 2 `Host`) |
| `screens` | [`ScreenMode`] | `x` i32, `y` i32, `width` u32, `height` u32, `scale` u32 in percent. An empty list keeps the current screens |

### ServerMsg (host)

| No. | Message | Fields |
| --- | --- | --- |
| 0 | `Welcome` | `max_fps` u32, `codec`, `max_screens` u32, `host` text, `desktop` text |
| 1 | `Rejected` | `kind` (0 `Login`, 1 `Other`), `why` text |
| 2 | `Wait` | `text`, the status to show |
| 3 | `Handoff` | `token` 32 bytes, `fingerprint` 32 bytes |
| 4 | `Cursor` | Optional: `width` u32, `height` u32, `hot_x` u32, `hot_y` u32, `bgra` bytes |
| 5 | `Clipboard` | text |
| 6 | `Microphone` | bool, whether a program records. |
| 7 | `Accepts` | `microphone` bool, `printer` bool, `usb` bool, `images` bool, `files` bool, `drops` bool, `camera` bool |
| 8 | `Warnings` | [`Warning`]: `text` text, `fix` text |
| 9 | `Notice` | text |
| 10 | `Camera` | Optional `CameraMode`: `width` u32, `height` u32, `fps` u32 |

### ClientMsg (client)

| No. | Message | Fields |
| --- | --- | --- |
| 0 | `MouseMove` | `screen` u8, `x` u16, `y` u16 |
| 1 | `MouseButton` | `button` (0 left, 1 right, 2 middle, 3 back, 4 forward), `pressed` bool |
| 2 | `Wheel` | `dx` i32, `dy` i32 |
| 3 | `Key` | `code` u16, `pressed` bool |
| 4 | `ReleaseAll` | |
| 5 | `Ack` | `screen` u8, `seq` u64 |
| 6 | `RequestKeyframe` | `screen` u8 |
| 7 | `Settings` | See `ClientHello` |
| 8 | `Screens` | [`ScreenMode`] |
| 9 | `Clipboard` | text |
| 10 | `MouseMotion` | `dx` i32, `dy` i32. |
| 11 | `Offer` | `microphone` bool, `printer` bool, `images` bool, `files` bool, `camera` [`CameraMode`] |
| 12 | `Touch` | `screen` u8, `finger` u8, `phase` (0 down, 1 move, 2 up, 3 cancel), `x` u16, `y` u16 |

### Opening (first message on a stream for devices or files)

| No. | Message | Fields |
| --- | --- | --- |
| 0 | `Print` (host) | `title` text |
| 1 | `Usb` (client) | `speed` u32, `id` u32, both as in USB/IP: `id` is the bus number shifted left by 16 bits, plus the device number |
| 2 | `Image` | |
| 3 | `Files` | `dropped` bool, `list` [`File`]: `path` [text], `size` optional u64 |
| 4 | `Camera` (client) | `width` u32, `height` u32, `fps` u32 |

### FrameHeader (host, before each frame)

| Field | Type | Description |
| --- | --- | --- |
| `screen` | u8 | |
| `seq` | u64 | Frame number, counted from 0 for each screen |
| `keyframe` | bool | |
| `host_us` | u32 | Time from drawing to sending, in microseconds |
| `width`, `height` | u32 | |
| `moves` | [`Move`] | Moved areas: `to` (a `Tile`, see below), then `x` u32 and `y` u32 of the source |
| `video_len` | u32 | Size of the video data in bytes |
| `changed` | bytes | Changed blocks, see [Frames](#frames) |
| `stills_len` | u32 | Size of the still image in bytes, or 0 |
| `stills` | bytes | Blocks in the still image, see [Frames](#frames) |
| `tiles` | [`Tile`] | Lossless areas: `x` u32, `y` u32, `w` u32, `h` u32 |

### Limits

- Up to 4 screens
- Screen size from 320×200 to 7680×4320, even numbers only
- `scale` from 100 to 500 percent
