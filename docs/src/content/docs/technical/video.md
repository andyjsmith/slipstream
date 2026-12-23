---
title: Video and pacing
description: How pictures are encoded, how exact pixels work, and how the bandwidth follows the network.
---

## The encoder

[x264](https://www.videolan.org/developers/x264.html), with the preset `ultrafast` and the tuning `zerolatency`. It was chosen for its speed on ordinary CPUs: about 2 milliseconds for a 1080p picture on four cores.

| Setting | Value | Why |
| --- | --- | --- |
| Color | NV12, BT.709, limited range | What decoders in graphics cards take |
| Threads | One slice for each, up to 4 | Slices of one frame are encoded at the same time, so threads add no delay |
| Keyframes | Only when needed | For a new viewer or size, or when the viewer asks. Regular ones would be peaks in bandwidth for nothing |
| Rate control | CRF with a limit | Constant quality, as long as the bandwidth allows. *Quality* 1 to 100 becomes CRF 40 to 10 |
| B-frames, lookahead | None | Both hold frames back |
| `mb_info` | One flag for each 16×16 block | Unchanged blocks are skipped without looking at them |

The conversion from BGRA to NV12 is done only for changed blocks. It has versions for AVX2 and SSE4.2, chosen while running, because many virtual machines hide AVX2.

Newer codecs were tried. At 1080p on four cores, AV1 (libaom) needed a half to a fifth of the bandwidth and VP9 60 to 80 %, but they took 7 to 9 and 5 to 7 milliseconds for a frame. The protocol has room for them.

## Exact pixels

Video at 4:2:0 stores color at half the resolution, which is visible on text. So a block that has not changed for 120 milliseconds is sent again without loss: each pixel is stored as the difference from its left neighbor, and the result is compressed with zstd at its fastest level.

- Exact pixels go in batches. A batch is no larger than what the network takes in a fortieth of a second (between 6 and 96 KB, compressed), so that video never waits long behind one.
- One slot is always kept free for video.
- `FrameHeader.changed` tells the viewer which blocks a video frame really changed. Only those are copied, so exact pixels elsewhere stay exact.

## Pacing

The host encodes the next frame when all of these are true:

- something changed,
- the viewer has confirmed enough earlier frames: at most four are on the way, and more only where the round trip takes several frames' time,
- the time for the next frame has come, by the frame rate the viewer chose,
- with automatic bandwidth, the network is done with what it was given, give or take 30 milliseconds.

It then encodes what the desktop looks like *at that moment*. Everything that changed since the last frame goes into one.

## Bandwidth

With the setting **Automatic**, the host measures the link from the ordinary traffic, without sending anything extra.

**Measuring.** A frame leaves in one go, as a burst of packets. A slow link stretches the burst, so the confirmations come back as far apart as the slowest part of the way made them. Every frame therefore tells the speed of the link, even one that uses only a fraction of it. A link is taken for 40 Mbps until something is known.

**Using it.**

- The encoder's limit is 80 % of the measured speed, shared between the screens that show something. x264 takes a new limit without starting over.
- If that would leave less than 0.03 bits for each pixel, the frame rate goes down, to 10 at least. Fewer but better frames look nicer.
- A single frame may use more than its share, so that big changes stay sharp, but not so much that it takes long to arrive.

**Loss.** QUIC's usual congestion control (CUBIC) takes every lost packet for a sign of a full link. Some links just lose a few. The window therefore never goes below what the link was measured to carry. Lost packets are repaired by QUIC, at the cost of a round trip.

With a fixed number in the viewer, that number is the limit and nothing is measured. With **No limit** it is the host's own `--bitrate-mbps`.

## Sound

Sound is plain 48 kHz stereo with 16 bits, in packets of 5 milliseconds as QUIC datagrams. That is 1.5 Mbps, costs no CPU, and adds no delay for a codec. Lost packets are not sent again. The viewer collects 25 milliseconds before it starts to play, and drops what exceeds 70. After a tenth of a second of silence nothing is sent.

## In the viewer

| System | Decoding | Drawing |
| --- | --- | --- |
| Windows | Media Foundation, on the graphics card where possible | Direct3D 11 |
| Linux | FFmpeg with VA-API, CUDA or VDPAU, or on the CPU | Vulkan or OpenGL, through wgpu |
| macOS | FFmpeg with VideoToolbox | Metal, through wgpu |

The cursor is not part of the picture. Its shape is sent when it changes, and the viewer shows it as its window's own pointer. It moves without any delay, whatever the network does.
