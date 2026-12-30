#!/bin/bash
# Builds the Windows installers with NSIS from dist/slip-host.exe, dist/slip-viewer.exe and dist/display,
# and packs the library
set -euo pipefail
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# usbip-win2 (BSD license) comes with the host, exactly as its author published and signed it.
U=0.9.8.1 SUM=38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a; mkdir -p dist/usbip
echo "$SUM  dist/usbip/usbip-setup.exe" | sha256sum -c --quiet 2>/dev/null ||
  curl -fsSL --retry 3 -o dist/usbip/usbip-setup.exe "https://github.com/vadimgrn/usbip-win2/releases/download/v.$U/USBip-$U-x64.exe"
echo "$SUM  dist/usbip/usbip-setup.exe" | sha256sum -c --quiet
for part in host viewer; do
  makensis -V2 -DVERSION="$V" -DROOT="$PWD" -DPART=$part -D"${part^^}" packaging/windows.nsi
done
# The viewer for Windows on Arm is built elsewhere.
if [ -e dist/arm64/slip-viewer.exe ]; then
  makensis -V2 -DVERSION="$V" -DROOT="$PWD" -DPART=viewer -DVIEWER -DARM64 packaging/windows.nsi
  packaging/library.sh windows-arm64 dist/arm64/slipstream.dll dist/arm64/slipstream.dll.lib
fi
packaging/library.sh windows-x86_64 dist/slipstream.dll dist/libslipstream.dll.a
ls -l dist/*-setup.exe
