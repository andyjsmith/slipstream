#!/bin/bash
# Builds the FFmpeg the viewer uses on Linux and macOS: static, small, and with only the H.264 decoder.
# Usage: ffmpeg.sh PREFIX   then set PKG_CONFIG_PATH=PREFIX/lib/pkgconfig SLIP_STATIC_FFMPEG=1
# With CROSS="..." it builds for another system, with these options of FFmpeg's configure, and decodes on the CPU only
# unless they say more.
# With NO_VAAPI=1 it decodes on the CPU only on Linux, for programs that must also start on systems without libva.
set -euo pipefail
V=8.0.1; P=${1:?where to install}
[ -e "$P/lib/libavcodec.a" ] && [ -e "$P/COPYING.LGPLv2.1" ] && exit
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; cd "$T"
curl -fsSL --retry 5 --retry-all-errors -o x.tar.xz "https://ffmpeg.org/releases/ffmpeg-$V.tar.xz" && tar xJf x.tar.xz --strip-components=1
GPU=(); [ "$(uname)" = Darwin ] && GPU=(--enable-videotoolbox --enable-hwaccel=h264_videotoolbox) || GPU=(--enable-vaapi --enable-hwaccel=h264_vaapi)
[ -z "${NO_VAAPI:-}" ] || [ "$(uname)" = Darwin ] || GPU=()
if [ -n "${CROSS:-}" ]; then read -ra GPU <<<"$CROSS --enable-cross-compile"; MAC_CPU=$(uname -m); fi
CPU=${MAC_CPU:-$(uname -m)}
[ "$CPU" = "$(uname -m)" ] || GPU+=(--enable-cross-compile --target-os=darwin --arch="$CPU" --cc="clang -arch $CPU")
./configure --prefix="$P" --enable-static --disable-shared --enable-pic --disable-everything --disable-programs --disable-doc --disable-autodetect \
  --disable-avformat --disable-avfilter --disable-avdevice --disable-swscale --disable-swresample --disable-network --disable-debug \
  --enable-decoder=h264 --enable-parser=h264 ${GPU[@]+"${GPU[@]}"} >/dev/null
make -j"$(getconf _NPROCESSORS_ONLN)" install >/dev/null
cp COPYING.LGPLv2.1 "$P/"
