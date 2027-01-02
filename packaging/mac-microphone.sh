#!/bin/bash
# Builds the driver for the virtual microphone of macOS hosts: mac-microphone.sh arm64|x86_64 FOLDER
set -euo pipefail
cd "$(dirname "$0")/.."; CPU=$1; C="$2/SlipstreamMicrophone.driver/Contents"; mkdir -p "$C/MacOS"
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# The audio server of a Mac loads what is made for its processor.
clang -arch "$CPU" -bundle -O2 -Wall -Wextra -Wno-unused-parameter -fvisibility=hidden -mmacosx-version-min=13.0 \
  -framework CoreAudio -framework CoreFoundation -o "$C/MacOS/SlipstreamMicrophone" crates/host/csrc/mac_driver.c
cat > "$C/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Slipstream Microphone</string>
  <key>CFBundleIdentifier</key><string>io.github.andyjsmith.slipstream.microphone</string>
  <key>CFBundleExecutable</key><string>SlipstreamMicrophone</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
  <key>CFBundleShortVersionString</key><string>$V</string>
  <key>CFBundleVersion</key><string>$V</string>
  <key>CFPlugInFactories</key><dict><key>6E0C7B52-3E0B-4B0C-9C55-51A7E0F0A511</key><string>slipstream_microphone</string></dict>
  <key>CFPlugInTypes</key><dict><key>443ABAB8-E7B3-491A-B985-BEB9187030DB</key><array><string>6E0C7B52-3E0B-4B0C-9C55-51A7E0F0A511</string></array></dict>
</dict></plist>
P
# The app compares this with what is installed. The program itself is different after each signing.
mkdir -p "$C/Resources"; shasum -a 256 < crates/host/csrc/mac_driver.c > "$C/Resources/source"
codesign --force -s "${SIGN:--}" "$2/SlipstreamMicrophone.driver"
