#!/bin/bash
# Builds the Windows installers with NSIS from dist/slip-host.exe, dist/slip-viewer.exe and dist/display,
# and packs the library
set -euo pipefail
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
for part in host viewer; do
  makensis -V2 -DVERSION="$V" -DROOT="$PWD" -DPART=$part -D"${part^^}" packaging/windows.nsi
done
packaging/library.sh windows-x86_64 dist/slipstream.dll dist/libslipstream.dll.a
ls -l dist/*-setup.exe
