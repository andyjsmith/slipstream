#!/bin/bash
# Builds the macOS viewer into dist/, as Slipstream.app in a disk image: mac.sh [arm64|x86_64]   by default for this Mac.
# A Mac with Apple's processor builds both, and tests the one for Intel if Rosetta is there. Not signed by Apple.
set -euo pipefail
cd "$(dirname "$0")/.."; export CARGO_PROFILE_RELEASE_STRIP=true MACOSX_DEPLOYMENT_TARGET=12.0; mkdir -p dist
CPU=${1:-$(uname -m)}; TARGET=${CPU/arm64/aarch64}-apple-darwin; OUT=target/$TARGET/release
command -v nasm >/dev/null || brew install -q nasm
command -v pkg-config >/dev/null || brew install -q pkgconf
! command -v rustup >/dev/null || rustup -q target add "$TARGET"
F=$PWD/target/ffmpeg-$CPU; MAC_CPU=$CPU docker/ffmpeg.sh "$F"
export PKG_CONFIG_PATH=$F/lib/pkgconfig SLIP_STATIC_FFMPEG=1 PKG_CONFIG_ALLOW_CROSS=1
runs() { arch "-$CPU" /usr/bin/true 2>/dev/null; }
if runs; then cargo test --release --locked --target "$TARGET" -p slip-viewer -p slip-client -p slip-capi; fi
cargo build --release --locked --target "$TARGET" -p slip-viewer -p slip-capi
install_name_tool -id @rpath/libslipstream.dylib $OUT/libslipstream.dylib
packaging/library.sh "mac-$CPU" $OUT/libslipstream.dylib
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; A=$D/dmg/Slipstream.app/Contents; mkdir -p "$A/MacOS" "$A/Resources" "$D/icon.iconset"
cp $OUT/slip-viewer "$A/MacOS/"; cp LICENSE-MIT "$A/Resources/"; cp "$F/COPYING.LGPLv2.1" "$A/Resources/LICENSE-FFMPEG"
for n in 16 32 128 256 512; do sips -z $n $n packaging/icon-mac.png --out "$D/icon.iconset/icon_${n}x$n.png" >/dev/null; done
iconutil -c icns "$D/icon.iconset" -o "$A/Resources/icon.icns"
cat > "$A/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Slipstream</string>
  <key>CFBundleIdentifier</key><string>io.github.andyjsmith.slipstream</string>
  <key>CFBundleExecutable</key><string>slip-viewer</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$V</string>
  <key>CFBundleVersion</key><string>$V</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>CFBundleURLTypes</key><array><dict>
    <key>CFBundleURLName</key><string>Slipstream</string>
    <key>CFBundleURLSchemes</key><array><string>slip</string></array>
  </dict></array>
  <key>CFBundleDocumentTypes</key><array><dict>
    <key>CFBundleTypeName</key><string>Slipstream connection</string>
    <key>CFBundleTypeRole</key><string>Editor</string>
    <key>LSHandlerRank</key><string>Owner</string>
    <key>LSItemContentTypes</key><array><string>io.github.andyjsmith.slipstream.connection</string></array>
  </dict></array>
  <key>UTExportedTypeDeclarations</key><array><dict>
    <key>UTTypeIdentifier</key><string>io.github.andyjsmith.slipstream.connection</string>
    <key>UTTypeDescription</key><string>Slipstream connection</string>
    <key>UTTypeConformsTo</key><array><string>public.utf8-plain-text</string></array>
    <key>UTTypeTagSpecification</key><dict><key>public.filename-extension</key><array><string>slipstream</string></array></dict>
  </dict></array>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Slipstream connects to computers on your network.</string>
  <key>NSMicrophoneUsageDescription</key><string>Slipstream sends the microphone to a remote desktop if you share it.</string>
</dict></plist>
P
# Macs with Apple's processors only start programs with some signature; this one says nothing about who made it.
codesign --force --deep -s - "$D/dmg/Slipstream.app"
ln -s /Applications "$D/dmg/Applications"
# It fails now and then because something still looks at the new files.
for try in 1 2 3 4 5; do
  hdiutil create -ov -volname Slipstream -srcfolder "$D/dmg" -format UDZO "dist/slip-viewer-$V-$CPU.dmg" && break
  [ $try -lt 5 ]; sleep 5
done
if runs; then
  "$A/MacOS/slip-viewer" --version
  # It must also be able to show its window, which needs somebody logged in at the Mac.
  "$A/MacOS/slip-viewer" & P=$!; sleep 8
  kill $P || { echo "the viewer stopped by itself"; exit 1; }
else echo "not tried: this Mac cannot run programs for $CPU"
fi
ls -l dist/*.dmg
