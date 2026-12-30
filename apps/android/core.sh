#!/bin/bash
# Builds the Rust part of the app into app/src/main/jniLibs: core.sh [arm64-v8a|x86_64]...   by default both.
# Runs in the image of docker/android.Dockerfile. scripts/android.sh does that.
set -euo pipefail
cd "$(dirname "$0")/../.."
TOOLS=$ANDROID_HOME/ndk/$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin; API=28
export SLIP_STATIC_FFMPEG=1 PKG_CONFIG_ALLOW_CROSS=1 CARGO_PROFILE_RELEASE_STRIP=true
for abi in "${@:-arm64-v8a x86_64}"; do for abi in $abi; do
  case $abi in arm64-v8a) cpu=aarch64 ;; x86_64) cpu=x86_64 ;; *) echo "no such processor: $abi"; exit 1 ;; esac
  T=$cpu-linux-android; CC=$TOOLS/$T$API-clang; F=${CARGO_TARGET_DIR:-$PWD/target}/ffmpeg-android-$cpu
  CROSS="--target-os=android --arch=$cpu --cc=$CC --ar=$TOOLS/llvm-ar --nm=$TOOLS/llvm-nm --ranlib=$TOOLS/llvm-ranlib --strip=$TOOLS/llvm-strip" \
    docker/ffmpeg.sh "$F"
  N=${T//-/_}; U=${N^^}
  # Newer phones have memory pages of 16 KB.
  env PKG_CONFIG_PATH="$F/lib/pkgconfig" "CC_$N=$CC" "AR_$N=$TOOLS/llvm-ar" "CARGO_TARGET_${U}_LINKER=$CC" \
    "CARGO_TARGET_${U}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
    cargo build --release --locked --target "$T" -p slip-mobile --lib
  mkdir -p apps/android/app/src/main/assets; cp LICENSE-MIT apps/android/app/src/main/assets/; cp "$F/COPYING.LGPLv2.1" apps/android/app/src/main/assets/LICENSE-FFMPEG
  D=apps/android/app/src/main/jniLibs/$abi; mkdir -p "$D"
  cp "${CARGO_TARGET_DIR:-target}/$T/release/libslip_mobile.so" "$D/"; ls -l "$D"
done; done
[ -z "${WHO:-}" ] || chown -R "$WHO" apps/android/app/src/main/{jniLibs,assets}
