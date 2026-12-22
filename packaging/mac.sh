#!/bin/bash
# Builds the macOS viewer for this Mac's processor into dist/, as Slipstream.app in a disk image. Not signed by Apple.
set -euo pipefail
cd "$(dirname "$0")/.."; export CARGO_PROFILE_RELEASE_STRIP=true MACOSX_DEPLOYMENT_TARGET=12.0; mkdir -p dist
command -v nasm >/dev/null || brew install -q nasm
command -v pkg-config >/dev/null || brew install -q pkgconf
F=$PWD/target/ffmpeg; docker/ffmpeg.sh "$F"
export PKG_CONFIG_PATH=$F/lib/pkgconfig SLIP_STATIC_FFMPEG=1
cargo test --release --locked -p slip-viewer -p slip-client -p slip-capi
cargo build --release --locked -p slip-viewer -p slip-capi
install_name_tool -id @rpath/libslipstream.dylib target/release/libslipstream.dylib
packaging/library.sh "mac-$(uname -m)" target/release/libslipstream.dylib
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; A=$D/dmg/Slipstream.app/Contents; mkdir -p "$A/MacOS" "$A/Resources" "$D/icon.iconset"
cp target/release/slip-viewer "$A/MacOS/"; cp LICENSE "$A/Resources/"
for n in 16 32 128 256 512; do sips -z $n $n packaging/icon.png --out "$D/icon.iconset/icon_${n}x$n.png" >/dev/null; done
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
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Slipstream connects to computers on your network.</string>
</dict></plist>
P
# Macs with Apple's processors only start programs with some signature; this one says nothing about who made it.
codesign --force --deep -s - "$D/dmg/Slipstream.app"
ln -s /Applications "$D/dmg/Applications"
hdiutil create -quiet -ov -volname Slipstream -srcfolder "$D/dmg" -format UDZO "dist/slip-viewer-$V-$(uname -m).dmg"
"$A/MacOS/slip-viewer" --version
ls -l dist/*.dmg
