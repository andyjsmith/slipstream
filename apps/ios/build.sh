#!/bin/bash
# Builds the app into dist/slipstream-VERSION-unsigned.ipa, on a Mac with Xcode. Apple's devices only take it once somebody has
# signed it: see docs/src/content/docs/viewer/mobile.md
# build.sh test [iPhone|iPad]   tries it in the simulator instead, with crates/mobile/examples/test-host.rs
set -euo pipefail
cd "$(dirname "$0")"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' ../../Cargo.toml | head -1); export VERSION
command -v xcodegen >/dev/null || brew install -q xcodegen
mkdir -p build ../../dist
if [ "${1:-}" = test ]; then
  ./core.sh iphonesimulator; xcodegen -q
  (cd ../.. && F=$PWD/target/ffmpeg-$(uname -m) && docker/ffmpeg.sh "$F" && PKG_CONFIG_PATH=$F/lib/pkgconfig SLIP_STATIC_FFMPEG=1 cargo build --locked -p slip-mobile --example test-host)
  ../../target/debug/examples/test-host 127.0.0.1:47800 >build/host.log 2>&1 & HOST=$!; trap 'kill $HOST' EXIT
  D=$(xcrun simctl list devices available | grep -E "^ +${2:-iPhone} " | grep -m1 -oE '[0-9A-F-]{36}')
  rm -rf build/result.xcresult; r=0
  xcodebuild test -quiet -project Slipstream.xcodeproj -scheme Slipstream -destination "id=$D" -derivedDataPath build/derived -resultBundlePath build/result.xcresult CODE_SIGNING_ALLOWED=NO || r=$?
  xcrun xcresulttool export attachments --path build/result.xcresult --output-path build/pictures || true
  echo "The host saw:"; uniq build/host.log | cut -c1-200 | awk '{ k = $1 } k == last { if (++n > 6) next } k != last { n = 0; last = k } { print }' | head -150
  [ $r = 0 ] || exit $r
  # What the test does must have arrived, and in order.
  for want in 'connected' 'MouseMove' 'MouseButton { button: Left, pressed: true }' 'MouseButton { button: Right, pressed: true }' 'Key { code: 35, pressed: true }' 'closed: Some(ApplicationClosed'; do
    grep -qF "$want" build/host.log || { echo "The host did not see: $want"; exit 1; }
  done
  exit
fi
./core.sh iphoneos; xcodegen -q
xcodebuild build -quiet -project Slipstream.xcodeproj -target Slipstream -configuration Release -sdk iphoneos SYMROOT="$PWD/build/out" CODE_SIGNING_ALLOWED=NO
rm -rf build/ipa; mkdir -p build/ipa/Payload; cp -R build/out/Release-iphoneos/Slipstream.app build/ipa/Payload/
OUT=$PWD/../../dist/slipstream-$VERSION-unsigned.ipa; rm -f "$OUT"; (cd build/ipa && zip -qr "$OUT" Payload); ls -l "$OUT"
