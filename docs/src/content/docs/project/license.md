---
title: License
description: Licenses of the Slipstream components.
---

| Component | License |
| --- | --- |
| Viewer, protocol, network code, [libslipstream](/slipstream/technical/library/), and [browser client](/slipstream/technical/web/) | [MIT](https://github.com/andyjsmith/slipstream/blob/main/LICENSE-MIT) |
| Host, software rendering optimizations, `slip-session`, and the Windows display driver | [GPL-2.0-or-later](https://github.com/andyjsmith/slipstream/blob/main/LICENSE-GPL) |

The Windows installer of the host includes the unchanged installer of [usbip-win2](https://github.com/vadimgrn/usbip-win2), a separate program under the BSD 2-Clause license, and runs it only if you select it.

The host is licensed under the GPL because it contains the [x264](https://www.videolan.org/developers/x264.html) encoder. The shaders in `packaging/kwin-shaders` are adapted from KWin, which is also licensed under the GPL.

**Client applications.** Applications that connect to a host use only the MIT-licensed components. They can use any license, including commercial licenses.

**FFmpeg.** On Linux and macOS, the viewer and libslipstream contain FFmpeg's H.264 decoder, licensed under LGPL 2.1 or later. If you distribute them, include that license and state where to get the source. [`docker/ffmpeg.sh`](https://github.com/andyjsmith/slipstream/blob/main/docker/ffmpeg.sh) downloads and builds FFmpeg, and can be used to replace it with another version. On Windows, the operating system's decoder is used.

**NVIDIA.** The host contains NVIDIA's header file `nvEncodeAPI.h`, licensed under MIT. The encoder itself is part of NVIDIA's driver.

**H.264 patents.** H.264 is covered by patents in some countries. The licenses above cover copyright only and do not grant rights to third-party patents.
