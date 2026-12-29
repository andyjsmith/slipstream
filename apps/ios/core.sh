#!/bin/bash
# Builds the Rust part of the app into lib/, on a Mac: core.sh [iphoneos|iphonesimulator]...   by default both.
set -euo pipefail
cd "$(dirname "$0")/../.."
export SLIP_STATIC_FFMPEG=1 PKG_CONFIG_ALLOW_CROSS=1 IPHONEOS_DEPLOYMENT_TARGET=17.0
command -v pkg-config >/dev/null || brew install -q pkgconf
[ $# -gt 0 ] || set -- iphoneos iphonesimulator
for sdk in "$@"; do
  case $sdk in
    iphoneos) T=aarch64-apple-ios; V=-miphoneos-version-min ;;
    iphonesimulator) T=aarch64-apple-ios-sim; V=-mios-simulator-version-min ;;
    *) echo "no such system: $sdk"; exit 1 ;;
  esac
  ! command -v rustup >/dev/null || rustup -q target add $T
  F=$PWD/target/ffmpeg-$sdk; mkdir -p target
  # A program without spaces in its name, for the options below.
  CC=$PWD/target/cc-$sdk; printf '#!/bin/sh\nexec xcrun -sdk %s clang -arch arm64 %s=%s "$@"\n' $sdk $V $IPHONEOS_DEPLOYMENT_TARGET >"$CC"; chmod +x "$CC"
  CROSS="--target-os=darwin --arch=arm64 --cc=$CC --enable-videotoolbox --enable-hwaccel=h264_videotoolbox" docker/ffmpeg.sh "$F"
  PKG_CONFIG_PATH=$F/lib/pkgconfig cargo rustc --release --locked --target $T -p slip-mobile --lib --crate-type staticlib
  mkdir -p apps/ios/Slipstream/Licenses; cp LICENSE-MIT apps/ios/Slipstream/Licenses/; cp "$F/COPYING.LGPLv2.1" apps/ios/Slipstream/Licenses/LICENSE-FFMPEG
  mkdir -p apps/ios/lib/$sdk; cp target/$T/release/libslip_mobile.a apps/ios/lib/$sdk/; ls -l apps/ios/lib/$sdk
done
