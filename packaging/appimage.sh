#!/bin/bash
# Builds the Linux viewer as an AppImage, .deb and .rpm, and the library for other programs, into dist/. Runs as root in an old Ubuntu, so that it works on newer systems too.
set -euo pipefail
cd "$(dirname "$0")/.."; export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target} CARGO_PROFILE_RELEASE_STRIP=true; mkdir -p dist
export DEBIAN_FRONTEND=noninteractive
apt-get -qq update
apt-get -qq install -y --no-install-recommends build-essential ca-certificates curl file nasm pkg-config xz-utils \
  libva-dev libasound2-dev libxkbcommon-x11-0 dpkg-dev rpm >/dev/null
command -v cargo >/dev/null || { curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal; . "${CARGO_HOME:-$HOME/.cargo}/env"; }
docker/ffmpeg.sh /opt/ffmpeg
export PKG_CONFIG_PATH=/opt/ffmpeg/lib/pkgconfig SLIP_STATIC_FFMPEG=1
cargo build --release --locked -p slip-viewer -p slip-capi
# This system is older than those the packages are for, so the program runs on all of them.
cargo install -q --locked cargo-deb cargo-generate-rpm
cargo deb -q -p slip-viewer --no-build -o dist/
"${CARGO_HOME:-$HOME/.cargo}/bin/cargo-generate-rpm" -p crates/viewer --auto-req find-requires -o dist/
CPU=$(uname -m)
packaging/library.sh "linux-$CPU" "$CARGO_TARGET_DIR/release/libslipstream.so"
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; A=$D/app; mkdir -p "$A/usr/bin" "$A/spare"
cp "$CARGO_TARGET_DIR/release/slip-viewer" "$A/usr/bin/"
mkdir -p "$A/usr/share/mime/packages"; cp packaging/slip-viewer.xml "$A/usr/share/mime/packages/"
cp packaging/slip-viewer.desktop "$A/"; cp packaging/icon.png "$A/slip-viewer.png"; cp LICENSE-MIT "$A/"; cp /opt/ffmpeg/COPYING.LGPLv2.1 "$A/LICENSE-FFMPEG"
# The system's own libraries fit its graphics driver best. These are for systems without them.
for l in libva.so.2 libva-drm.so.2 libasound.so.2 libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
  p=$(ldconfig -p | awk -v l=$l '$1 == l && !n++ { print $NF }'); [ -z "$p" ] || cp -L "$p" "$A/spare/"
done
cat > "$A/AppRun" <<'R'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
known=$(PATH=$PATH:/sbin:/usr/sbin ldconfig -p 2>/dev/null)
own=${XDG_RUNTIME_DIR:-/tmp}/slip-viewer-libs-$$
for l in "$here"/spare/*; do
  case $known in *"${l##*/} "*) ;; *) mkdir -p "$own" && ln -sf "$l" "$own/" ;; esac
done
[ -d "$own" ] || exec "$here/usr/bin/slip-viewer" "$@"
trap 'rm -rf "$own"' EXIT
LD_LIBRARY_PATH=$own${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH} "$here/usr/bin/slip-viewer" "$@"
R
chmod +x "$A/AppRun"
curl -fsSL -o "$D/tool" https://github.com/AppImage/appimagetool/releases/download/continuous/"appimagetool-$CPU.AppImage"
chmod +x "$D/tool"
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=$CPU "$D/tool" --appimage-extract-and-run -n "$A" "dist/slip-viewer-$V-$CPU.AppImage" 2>&1 | tail -3
ls -l dist/*.AppImage dist/slip-viewer*.deb dist/slip-viewer*.rpm
