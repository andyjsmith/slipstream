---
title: Video and pacing
description: Video encoding, moved areas, lossless updates, frame pacing, bandwidth control, and audio.
---

## Encoder

The host encodes on the GPU if it has one with an H.264 encoder, and otherwise on the CPU. In the low-bandwidth mode, it always uses the CPU unless `--encoder gpu` is set, because x264 needs less bandwidth there.

### On the CPU

The host uses [x264](https://www.videolan.org/developers/x264.html) with the preset `ultrafast` and the tuning `zerolatency`. Encoding a 1080p frame takes about 2 ms on four cores.

| Setting | Value | Reason |
| --- | --- | --- |
| Color | NV12, BT.709, limited range | Supported by hardware decoders |
| Threads | One slice per thread, up to 4 | Slices of a frame are encoded in parallel, without adding latency |
| Keyframes | On demand only | Sent for a new viewer, a new size, or on request. Periodic keyframes would cause bandwidth peaks |
| Rate control | CRF with a bitrate limit | Constant quality within the bandwidth limit. *Quality* 1 to 100 maps to CRF 40 to 10 |
| B-frames, lookahead | None | Both add latency |
| `mb_info` | One flag per 16×16 block | Lets x264 skip unchanged blocks |

In the low-bandwidth mode, the host uses the preset `fast` with a motion search of 64 pixels in each direction (`umh`). Newer codecs were also tested, with real-time settings at 1080p and 60 FPS on four CPU threads:

| Encoder | Dragged window | Scrolled page | Typing | Video | Time per frame |
| --- | --- | --- | --- | --- | --- |
| x264 `ultrafast` | 11.7 Mbps | 4.7 Mbps | 3.0 Mbps | 2.5 Mbps | 2.0 to 2.4 ms |
| x264 `fast`, wide motion search | 2.7 Mbps | 1.7 Mbps | 1.3 Mbps | 3.0 Mbps | 5.4 to 9.4 ms |
| AV1 (libaom, speed 7) | 6.6 Mbps | 2.6 Mbps | 1.0 Mbps | 0.7 Mbps | 6.1 to 10.5 ms |
| AV1 (SVT-AV1, preset 10) | 9.8 Mbps | 5.9 Mbps | 1.3 Mbps | 0.8 Mbps | 4.5 to 8.2 ms |

These are the encoders alone, without the host's own handling of moved areas. The quality was similar but not identical. In the video test, x264 `fast` had 4 to 5 dB more PSNR than AV1, so the real difference there is smaller.

On desktop content, x264 with a wide motion search needs about as little bandwidth as AV1, and often less. Every viewer and browser can decode it, usually in hardware. AV1 is better for films. The protocol supports adding it later.

### On the GPU

| GPU | Interface | Rate control |
| --- | --- | --- |
| NVIDIA, on Linux and Windows | NVENC, preset P3, ultra-low latency | Variable bitrate with a target quality |
| Intel and AMD, on Linux | VA-API | Constant quality, chosen by the host for each frame |
| Intel, on Windows | Media Foundation | Variable bitrate with an upper limit for the quality |

The driver libraries are loaded at runtime, so the host also starts on computers without them. If the GPU stops encoding, for example because its driver restarts, the host continues with x264.

- With VA-API, a frame that is larger than the network allows is encoded again with lower quality, up to three times. That takes a few milliseconds, which is less than the network would need for the larger frame.
- With Media Foundation, the encoder may use all the bandwidth there is, but no more quality than asked for. If the bandwidth changes by more than three to four times, it needs a new keyframe.
- Some GPUs have two encoders. The host prefers the regular one. On an Intel Iris Plus G7, the low-power one needed twice the bandwidth for a dragged window, at the same speed and quality.
- While the GPU encodes a frame, the host already prepares the next one.

Full-screen video at 1080p and 60 FPS on a laptop with a Core i7-1065G7 and Fedora 44 KDE, over Wi-Fi:

| Encoder | FPS | FPS with all CPU cores busy | CPU usage of the host |
| --- | --- | --- | --- |
| x264 | 60 | 36 | 113 % of a core |
| VA-API | 60 | 47 | 56 % of a core |

A full-screen animation on the same laptop with Windows 11, at 1920×1200 and 60 Hz, over Wi-Fi:

| Encoder | FPS | Bandwidth | CPU usage of the host |
| --- | --- | --- | --- |
| x264 | 52 to 58 | 42 to 46 Mbps | 40 % of a core |
| Media Foundation | 60 | 32 Mbps | 11 % of a core |

Windows 11 at 2560×1440 and 165 Hz on a Core i7-12700K with a GeForce RTX 4070 Ti SUPER, with a viewer on the same computer, at quality 90:

| Encoder | FPS, scrolled page | FPS, full-screen animation |
| --- | --- | --- |
| x264 | 88 | 105 |
| NVENC | 122 | 163 |

### Color conversion

Only changed blocks are converted from BGRA to NV12, on up to four cores. The conversion has AVX2 and SSE4.2 versions, selected at runtime, because many VMs do not expose AVX2.

## Still images

Encoders process the whole frame each time, even if only a few blocks changed. Small changes are therefore sent as a JPEG image that contains only the changed blocks. It is created on another thread while the host prepares the next frame.

A frame uses a still image if one of these applies:

- At most 32 blocks changed.
- At most one seventh of the screen changed, the network has enough bandwidth, and most of these blocks did not change in place in the previous frames. Videos and animations do that, and H.264 needs far less bandwidth for them. In the low-bandwidth mode, only the first rule applies.

Images always have full color resolution (4:4:4). This keeps colored text sharp. It is also necessary: blocks next to each other in the image can come from different parts of the screen, and with 4:2:0, decoders would blend their colors. The JPEG quality is 90 at the default quality of 75. Lossless updates later replace the image.

## Moved areas

When a window is dragged or a page is scrolled, most pixels only change their position. The host finds these areas and sends their old and new position instead of video. The viewer copies the pixels it already has. This saves CPU time and bandwidth, and the text stays as sharp as it was.

Most desktops do not report such movements, so the host compares pictures:

1. If at least 24 blocks changed, the host computes hashes of small pixel patterns in the previous and the new picture. It keeps about one in 32, selected by the hash value, so the same pattern is selected at any position.
2. Patterns that occur in both pictures vote for a distance. The three most common distances are used, for example when two areas scroll at once.
3. For each distance, the host compares every block with the previous picture. Only identical blocks are moved. All others are encoded.

If several pictures in a row contain no movement, such as a video, the host searches less often.

## Lossless updates

4:2:0 video stores color at half resolution, which makes text less sharp. When a block has not changed for 120 ms, the host sends it again without loss. After a large change (64 blocks or more at once), the host waits until there was no other large change for 250 ms, but at most 1 second. Otherwise it would send the background behind a moving window over and over. The time counts per pixel and moves along with moved areas, so the text in a window becomes exact while the window is still being dragged. Each pixel is stored as the difference from its left neighbor, and the data is compressed with zstd at its fastest level.

- Updates are sent in batches of 6 to 96 KB (compressed). A batch is limited to what the network can carry in 25 ms, so it does not delay video.
- One in-flight slot is always reserved for video.
- `FrameHeader.changed` lists the blocks that a video frame changed. The viewer copies only those, so lossless blocks elsewhere are kept.

## Pacing

The host encodes the next frame when all of these conditions are met:

- The screen changed.
- The number of unacknowledged frames is below the limit. The limit is four, or more if the round-trip time is longer than several frames.
- The frame interval set by the viewer's frame rate has passed.
- With automatic bandwidth, the network has at most about 30 ms of data left to deliver.

The frame contains the state of the screen at that moment, including all changes since the previous frame.

## Bandwidth

With the **Automatic** setting, the host measures bandwidth from normal traffic and sends no extra data.

**Measurement.** Each frame is sent as a burst of packets. The slowest link on the path spreads the packets out, and the spacing of the acknowledgments shows its speed. This works even if a frame uses only a fraction of the available bandwidth. The initial estimate is 40 Mbps.

**Control.**

- The encoder's bitrate limit is 80 % of the measured bandwidth, divided between active screens. The encoders apply new limits without a restart.
- If the limit is below 0.03 bits per pixel, the host reduces the frame rate, down to 10 FPS, to keep the image quality acceptable.
- A single frame can exceed its share so that large changes stay sharp, within a latency limit.

**Packet loss.** QUIC's default congestion control (CUBIC) treats each lost packet as a sign of congestion, but some networks lose packets without being congested. The host therefore keeps the congestion window at or above the measured bandwidth. QUIC retransmits lost packets, which takes one round trip. Both sides confirm packets within 2 ms instead of QUIC's usual 25 ms, so a lost packet at the end of a frame is also noticed quickly.

This was measured at 60 FPS and 10 Mbps, with a round trip of 4 ms. The times are from drawing on the host to display in the viewer:

| Lost packets | Average | 95% of frames within |
| --- | --- | --- |
| None | 11 ms | 13 ms |
| 1% | 13 ms | 16 ms |
| 3% | 14 ms | 21 ms |

Slipstream does not send redundant data to repair losses. On a local network, it could save only 1 to 2 ms on average, for about 15% more bandwidth.

With a fixed value, the host uses that limit and does not measure. With **No limit**, it uses its own `--bitrate-mbps` limit.

## Audio

Audio is uncompressed 48 kHz, 16-bit stereo, sent as QUIC datagrams of 5 ms each. It uses 1.5 Mbps and has no codec latency. Lost packets are not retransmitted. The viewer buffers 25 ms before playback and discards audio beyond 70 ms. After 100 ms of silence, the host stops sending audio.

## Viewer

| System | Decoding | Rendering |
| --- | --- | --- |
| Windows | Media Foundation, hardware accelerated if available | Direct3D 11 |
| Linux | FFmpeg with VA-API, CUDA, VDPAU, or software decoding | Vulkan or OpenGL through wgpu |
| macOS | FFmpeg with VideoToolbox | Metal through wgpu |

The cursor is not part of the video. The host sends its image when it changes, and the viewer uses it as the local window's cursor. Cursor movement is therefore not affected by network latency.
