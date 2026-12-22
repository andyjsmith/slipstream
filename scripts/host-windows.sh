#!/bin/bash
# Builds the Windows host from Linux or WSL with Docker: dist/slip-host.exe
cd "$(dirname "$0")/.." || exit
docker image inspect slip-dev >/dev/null 2>&1 || docker build -t slip-dev -f docker/dev.Dockerfile docker || exit
docker image inspect slip-windows >/dev/null 2>&1 || docker build -t slip-windows -f docker/windows.Dockerfile docker || exit
T=x86_64-pc-windows-gnu
[ $# -gt 0 ] || set -- build --release
docker run --rm -v "$PWD:/src" -v slip-cargo:/cargo -v slip-target:/target -w /src \
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target -e X264_DIR=/opt/x264-win \
  -e CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  -e CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C target-feature=+crt-static" \
  -e WHO="$(id -u):$(id -g)" slip-windows bash -c '
    T='$T'; cargo "$@" --target $T -p slip-host || exit
    mkdir -p dist && cp /target/$T/release/slip-host.exe dist/ && x86_64-w64-mingw32-strip dist/slip-host.exe && chown -R "$WHO" dist' _ "$@"
