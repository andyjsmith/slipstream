#!/bin/bash
# Builds a static x264 for Macs, of the version that the other packages have: x264-mac.sh arm64|x86_64 FOLDER
set -euo pipefail
CPU=$1 TO=$2
[ ! -e "$TO/lib/libx264.a" ] || exit 0
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
git clone -q https://code.videolan.org/videolan/x264.git "$T"; cd "$T"; git checkout -q b35605ac
# With flags for the processor, its assembler files also get the right one on a Mac with another.
[ "$CPU" = arm64 ] && export AS="$PWD/tools/gas-preprocessor.pl -arch aarch64 -- clang -arch arm64"
CC="clang -arch $CPU" ./configure --host="${CPU/arm64/aarch64}-apple-darwin" --prefix="$TO" --enable-static --enable-pic --disable-cli \
  --disable-opencl --disable-interlaced --bit-depth=8 --extra-cflags="-arch $CPU -mmacosx-version-min=13.0" --extra-ldflags="-arch $CPU" >/dev/null
make -j"$(sysctl -n hw.ncpu)" install >/dev/null
