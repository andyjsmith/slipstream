#!/bin/bash
# Builds the macOS host into dist/, as "Slipstream Host.app" in a disk image: mac-host.sh [arm64|x86_64]   by default for this Mac.
# Not signed by Apple. With SIGN set to the name of a certificate in the keychain, macOS keeps its permissions after updates.
set -euo pipefail
cd "$(dirname "$0")/.."; export CARGO_PROFILE_RELEASE_STRIP=true MACOSX_DEPLOYMENT_TARGET=13.0; mkdir -p dist
CPU=${1:-$(uname -m)}; TARGET=${CPU/arm64/aarch64}-apple-darwin; OUT=target/$TARGET/release
! command -v rustup >/dev/null || rustup -q target add "$TARGET"
runs() { arch "-$CPU" /usr/bin/true 2>/dev/null; }
if [ -z "${X264_DIR:-}" ]; then
  command -v nasm >/dev/null || brew install -q nasm
  export X264_DIR=$PWD/target/x264-$CPU; docker/x264-mac.sh "$CPU" "$X264_DIR"
fi
if runs; then cargo test --release --locked --target "$TARGET" -p slip-host; fi
cargo build --release --locked --target "$TARGET" -p slip-host
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; APP="$D/dmg/Slipstream Host.app"; A=$APP/Contents; mkdir -p "$A/MacOS" "$A/Resources" "$D/icon.iconset"
cp $OUT/slip-host "$A/MacOS/"; cp LICENSE-* "$A/Resources/"
packaging/mac-microphone.sh "$CPU" "$A/Resources"
for n in 16 32 128 256 512; do sips -z $n $n packaging/icon-mac.png --out "$D/icon.iconset/icon_${n}x$n.png" >/dev/null; done
iconutil -c icns "$D/icon.iconset" -o "$A/Resources/icon.icns"
cat > "$A/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Slipstream Host</string>
  <key>CFBundleIdentifier</key><string>io.github.andyjsmith.slipstream.host</string>
  <key>CFBundleExecutable</key><string>slip-host</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$V</string>
  <key>CFBundleVersion</key><string>$V</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
codesign --force --deep -s "${SIGN:--}" "$APP"
ln -s /Applications "$D/dmg/Applications"
# It fails now and then because something still looks at the new files.
for try in 1 2 3 4 5; do
  hdiutil create -ov -volname "Slipstream Host" -srcfolder "$D/dmg" -format UDZO "dist/slip-host-$V-$CPU.dmg" && break
  [ $try -lt 5 ]; sleep 5
done
if runs; then "$A/MacOS/slip-host" --version; else echo "not tried: this Mac cannot run programs for $CPU"; fi
ls -l dist/slip-host-*.dmg
