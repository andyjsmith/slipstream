---
title: License
description: Which parts of Slipstream are under which license, and what that means for programs that use it.
---

| Part | License |
| --- | --- |
| The viewer, the protocol, the network code and [the library](/slipstream/technical/library/) for other programs | [MIT](https://github.com/andyjsmith/slipstream/blob/main/LICENSE-MIT) |
| The host, its speed-ups for desktops, `slip-session` and the Windows display driver | [GPL-2.0-or-later](https://github.com/andyjsmith/slipstream/blob/main/LICENSE-GPL) |

The host is under the GPL because it contains the encoder [x264](https://www.videolan.org/developers/x264.html). The shaders in `packaging/kwin-shaders` are adapted from KWin, which is under the GPL too.

**Programs that connect to a host** are not affected by that. They use the parts under MIT, and can have any license, also a commercial one.

**FFmpeg.** On Linux and macOS, the viewer and the library contain FFmpeg's H.264 decoder, under the LGPL 2.1 or later. Whoever passes them on has to include that license and say where the source is. [`docker/ffmpeg.sh`](https://github.com/andyjsmith/slipstream/blob/main/docker/ffmpeg.sh) downloads and builds it, so that anyone can put in another version. On Windows, the system's own decoder is used.

**H.264** is covered by patents in some countries. The licenses above are about copyright and give no rights to those.
