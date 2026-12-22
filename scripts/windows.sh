#!/bin/bash
# Builds the Windows programs from Linux or WSL with Docker: dist/slip-host.exe, dist/slip-viewer.exe and, for other
# programs, dist/slipstream.dll with dist/libslipstream.dll.a to link to it
# Usage: windows.sh [host|viewer|capi]
cd "$(dirname "$0")/.." || exit
docker image inspect slip-dev >/dev/null 2>&1 || docker build -t slip-dev -f docker/dev.Dockerfile docker || exit
docker image inspect slip-windows >/dev/null 2>&1 || docker build -t slip-windows -f docker/windows.Dockerfile docker || exit
docker run --rm -v "$PWD:/src" -v slip-cargo:/cargo -v slip-target:/target -w /src \
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target -e X264_DIR=/opt/x264-win \
  -e CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  -e CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C target-feature=+crt-static" \
  -e WHO="$(id -u):$(id -g)" slip-windows bash -c '
    T=x86_64-pc-windows-gnu; mkdir -p dist
    for p in ${1:-host viewer capi}; do
      cargo build --release --locked --target $T -p slip-$p || exit
      f=slip-$p.exe; [ $p != capi ] || f=slipstream.dll
      cp /target/$T/release/$f dist/ && x86_64-w64-mingw32-strip dist/$f && chown "$WHO" dist/$f || exit
      [ $p != capi ] || { cp /target/$T/release/libslipstream.dll.a dist/ && chown "$WHO" dist/libslipstream.dll.a; } || exit
    done' _ "$@"
