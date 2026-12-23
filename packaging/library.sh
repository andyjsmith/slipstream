#!/bin/bash
# Packs the library for other programs into dist/: library.sh SYSTEM FILE...   for example library.sh linux-x86_64 libslipstream.so
set -euo pipefail
cd "$(dirname "$0")/.."; mkdir -p dist
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1); N=libslipstream-$V-$1; shift
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; mkdir -p "$D/$N/lib"
cp "$@" "$D/$N/lib/"
cp crates/capi/include/slipstream.h crates/capi/examples/shot.c docs/src/content/docs/technical/library.md LICENSE-MIT "$D/$N/"
# FFmpeg is inside the library, except on Windows.
case $N in *windows*) ;; *) cp "${PKG_CONFIG_PATH:?}/../../COPYING.LGPLv2.1" "$D/$N/LICENSE-FFMPEG" ;; esac
tar czf "dist/$N.tar.gz" -C "$D" "$N"; ls -l "dist/$N.tar.gz"
