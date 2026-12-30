#!/bin/bash
# Builds the Windows installers with NSIS from dist/slip-host.exe, dist/slip-viewer.exe and dist/display,
# and packs the library
set -euo pipefail
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist/usbip
# get FILE SHA256 URL
get() {
  echo "$2  dist/usbip/$1" | sha256sum -c --quiet 2>/dev/null || curl -fsSL --retry 3 -o "dist/usbip/$1" "$3"
  echo "$2  dist/usbip/$1" | sha256sum -c --quiet
}
# Exactly as their authors published and signed them: usbip-win2 (BSD license) comes with the host, and usbipd-win (GPL 3) with the viewer.
get usbip-setup.exe 38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/USBip-0.9.8.1-x64.exe
D=https://github.com/dorssel/usbipd-win/releases/download/v5.3.0/usbipd-win_5.3.0
get usbipd-x64.msi 1c984914aec944de19b64eff232421439629699f8138e3ddc29301175bc6d938 ${D}_x64.msi
get usbipd-arm64.msi efd7c4eb99b144c1623e616064a7b262f83d0994b0d7fde16c95d4b07528b24d ${D}_arm64.msi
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
