---
title: The protocol
description: What goes over the network, for people who write another client or host.
---

What goes over the network, for people who write another client or host. It is version 5 and still changes: both sides must have the same protocol version, whatever release they are. The number goes up whenever a change would make the two sides misread each other. The definitions are in [slip-proto](https://github.com/andyjsmith/slipstream/blob/main/crates/proto/src/lib.rs), and the code there decides if this page and it disagree.

Most programs do not need this. [The library](/slipstream/technical/library/) does all of it.

## Connection

- QUIC (RFC 9000) with datagrams (RFC 9221), on UDP port 47800. TLS 1.3, with the ALPN name `slip/5`.
- Both sides offer `slip/5+motion` before it if they know `MouseMotion`. Everything else is the same, so either side can be older.
- Both sides also offer the ALPN name `slip-version`, after the others. They end up with it when they have no version in common. Then the host only closes the connection, with code 6 and its protocol and release as the reason, such as `5 0.1.0`. This stays the same in all versions. Hosts from before December 22, 2026 do not have it, and end the handshake with the TLS alert `no_application_protocol`.
- The host's certificate is usually self-signed. A client recognizes it by the SHA-256 of the certificate in DER form, and asks a person, or fails, when that is new or different. It must also check the handshake's signature. On Proxmox it is the node's own certificate, whose fingerprint Proxmox's API tells under `/nodes/NODE/certificates/info`.
- Both sides send something at least once a second, and give up after 5 seconds of silence.

An address is `slip://HOST[:PORT][/MACHINE]`, where the last part is a virtual machine, by its number on Proxmox.

## Messages

A message is its length as a 32-bit little-endian number, at most 4 MiB, followed by the value in [postcard's format](https://postcard.jamesmunns.com/wire-format). In short:

- `u8`, `i8` and `bool` are one byte. Larger numbers are LEB128 varints, the signed ones zigzag-encoded first.
- Texts and lists have their length in front, as a varint. Fixed arrays such as the 32-byte token do not.
- Structures are their fields in order. Enumerations are the number of the variant as a varint, counted from 0, then its fields. An option is a byte, 0 or 1, then the value.

## Streams

| Stream | Opened by | What it carries |
| --- | --- | --- |
| One in both directions | Client | `ClientHello`, then `ServerMsg` after `ServerMsg` back |
| One-way, as many as wanted | Client | `ClientMsg` after `ClientMsg`. The viewer uses one for input and one for feedback |
| One-way, one for each picture | Host | `FrameHeader`, video, exact pixels |
| Datagrams | Host | Sound |

A picture has a stream of its own so that a lost packet of one does not hold up what belongs to the next. They can arrive in the wrong order. The client puts them in order by `seq`, for each screen separately.

## Logging in

1. The client sends `ClientHello`: version, virtual machine (or empty), a user name with password or the secret from a pairing key, its codecs, settings, and the screens it would like.
2. The host answers `Welcome` (its name, kind of desktop, frame rate limit, number of screens), or `Rejected` with a reason. `Login` as the kind means that another password may work. Before either, there may be any number of `Wait` with a text such as "Starting the desktop".
3. Or it answers `Handoff`, with a token and a fingerprint. Then the client closes the connection and connects again, *from the same local UDP port* to the same address. The user's own desktop answers there, shows that fingerprint, and takes that token.

A pairing key is 128 hexadecimal digits: the token, then the fingerprint.

On Proxmox, the password may be a login ticket (`PVE:…`), or an API token's secret with `user@realm!name` as the user.

## Pictures

`FrameHeader` says which screen, its number, whether it is a keyframe, the size, how many bytes of video follow, which blocks changed, and a list of exact areas. The rest of the stream is `video_len` bytes of video, then the exact pixels. All of it together is at most 64 MiB.

- **Video** is H.264, the only codec so far. `ClientHello` lists what the client can decode, and `Welcome` says what the host sends, so there is room for others.
- The profile is High, 4:2:0, BT.709 with limited range, as an Annex B byte stream. Keyframes bring their SPS and PPS. There are no B-frames, so every picture can be shown as soon as it is decoded. A picture without video only has exact areas.
- **Changed blocks**: the picture is divided into blocks of 16×16 pixels, row by row. `changed` holds lengths of runs as LEB128 numbers, alternating between unchanged and changed, starting with unchanged. Only copy changed blocks out of the decoded picture. The others may already show exact pixels, which the video would make blurry again.
- **Exact pixels**: for all areas in `tiles`, one after the other and row by row, BGRA with 8 bits each. In each row, a pixel is stored as the difference (modulo 256) from its left neighbor, byte by byte, and the first as it is. All of it is compressed with zstd. The host sends these for parts of the picture that have come to rest.
- After a new size, the first picture is a keyframe.

The client answers each picture with `Ack` when it has been decoded and shown. The host keeps only a few pictures on the way, so this is what sets the pace on a slow line or a slow client. A client that cannot go on, for example after an error of its decoder, sends `RequestKeyframe`.

A still desktop sends nothing at all.

## Input

- `MouseMove` counts from 0 to 65535 across one screen, in both directions.
- `MouseMotion` moves the mouse by an amount, in the mouse's own steps, wherever the pointer is. Games that hide the pointer need this. Only send it if both sides settled on `slip/5+motion`; an older host takes it for a damaged message.
- `Wheel` has 120 units for a notch. Positive is down and right.
- `Key` is a [Linux key code](https://github.com/torvalds/linux/blob/master/include/uapi/linux/input-event-codes.h), which stands for a place on the keyboard and not for a letter. The keyboard layout is the desktop's business.
- `ReleaseAll` lets go of everything held. Send it when the window loses the focus.
- `bitrate_mbps` in `Settings` is 0 for a bandwidth that follows the network, which the host measures by itself. Other numbers are a fixed limit, and 4294967295 is none. Hosts from before December 23, 2026 take 0 for no limit.
- `Settings` and `Screens` can change at any time. The pictures say what came of it.

## The rest

- **Sound** is 48 kHz stereo with 16 bits, little-endian. A datagram is a 32-bit little-endian counter and 240 samples for each of both channels, taking turns: 5 ms, or 964 bytes. What is lost stays lost.
- **Cursor** is a picture with premultiplied alpha as BGRA, or nothing, which hides it. Its position is not sent, as the client knows where its own mouse is.
- **Clipboard** is text, in both directions.

## Closing

| Code | Meaning | What a client should do |
| --- | --- | --- |
| 0 | Done | |
| 1 | Refused | See `Rejected` |
| 2 | Another client took over | Ask before going back, or two clients fight over the desktop |
| 3 | An error | Connect again |
| 4 | Somebody stopped the sharing or logged out, or the machine was switched off | Ask |
| 5 | No longer allowed | Show the reason, stop |
| 6 | No protocol version in common. The reason is the host's version, such as `5 0.1.0` | Say which side to update |

If the connection simply dies, connect again with the same login.

## All messages

In the order of their numbers, with the fields in the order in which they are sent. `u32?` stands for an option, and `[…]` for a list.

**From the client, once: `ClientHello`**

| Field | Type | |
| --- | --- | --- |
| `version` | u32 | 5 |
| `machine` | text | A virtual machine, or empty |
| `auth` | 0 `Token`: 32 bytes. 1 `Password`: `user` text, `password` text | |
| `codecs` | [`Codec`] | 0 is H.264 |
| `settings` | `Settings` | `fps` u32, `quality` u8, `bitrate_mbps` u32, `exact` bool, `audio` bool |
| `screens` | [`ScreenMode`] | `x` i32, `y` i32, `width` u32, `height` u32, `scale` u32 in percent. An empty list keeps what is there |

**From the host: `ServerMsg`**

| No. | Message | Fields |
| --- | --- | --- |
| 0 | `Welcome` | `max_fps` u32, `codec`, `max_screens` u32, `host` text, `desktop` text |
| 1 | `Rejected` | `kind` (0 `Login`, 1 `Other`), `why` text |
| 2 | `Wait` | text to show |
| 3 | `Handoff` | `token` 32 bytes, `fingerprint` 32 bytes |
| 4 | `Cursor` | an option of: `width` u32, `height` u32, `hot_x` u32, `hot_y` u32, `bgra` bytes |
| 5 | `Clipboard` | text |

**From the client: `ClientMsg`**

| No. | Message | Fields |
| --- | --- | --- |
| 0 | `MouseMove` | `screen` u8, `x` u16, `y` u16 |
| 1 | `MouseButton` | `button` (0 left, 1 right, 2 middle, 3 back, 4 forward), `pressed` bool |
| 2 | `Wheel` | `dx` i32, `dy` i32 |
| 3 | `Key` | `code` u16, `pressed` bool |
| 4 | `ReleaseAll` | |
| 5 | `Ack` | `screen` u8, `seq` u64 |
| 6 | `RequestKeyframe` | `screen` u8 |
| 7 | `Settings` | as in `ClientHello` |
| 8 | `Screens` | [`ScreenMode`] |
| 9 | `Clipboard` | text |
| 10 | `MouseMotion` | `dx` i32, `dy` i32. Only with `slip/5+motion` |

**From the host, before each picture: `FrameHeader`**

| Field | Type | |
| --- | --- | --- |
| `screen` | u8 | |
| `seq` | u64 | Counts up from 0 on each screen |
| `keyframe` | bool | |
| `host_us` | u32 | Microseconds from the desktop drawing the picture to sending it |
| `width`, `height` | u32 | |
| `video_len` | u32 | Bytes of video that follow |
| `changed` | bytes | Runs of blocks, see above |
| `tiles` | [`Tile`] | `x` u32, `y` u32, `w` u32, `h` u32 |

**Limits.** Up to 4 screens, each from 320×200 to 7680×4320 with even numbers. `scale` is between 100 and 500 percent.
