#!/bin/bash
# Builds the host's package for the system this runs on, into dist/: linux.sh deb|rpm
# Needs root to install the build tools, so run it in a container or on a build server.
set -euo pipefail
cd "$(dirname "$0")/.."; export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target} CARGO_PROFILE_RELEASE_STRIP=true; mkdir -p dist
# Every release of a distribution has another x264, so the package brings its own, the version Fedora 44 has.
x264() {
  export X264_DIR=/opt/x264
  [ -e $X264_DIR/lib/libx264.a ] && return
  local t; t=$(mktemp -d)
  git clone -q https://code.videolan.org/videolan/x264.git "$t" && git -C "$t" checkout -q b35605ac
  (cd "$t" && ./configure --prefix=$X264_DIR --enable-static --enable-pic --disable-cli --disable-opencl --disable-interlaced \
    --bit-depth=8 >/dev/null && make -j"$(nproc)" install >/dev/null)
  rm -rf "$t"
}
case ${1:?deb or rpm} in
  deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get -qq update
    apt-get -qq install -y --no-install-recommends build-essential ca-certificates curl git nasm pkg-config libclang-dev \
      libpipewire-0.3-dev libspa-0.2-dev libxkbcommon-dev libva-dev dpkg-dev >/dev/null
    command -v cargo >/dev/null || { curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal; . "${CARGO_HOME:-$HOME/.cargo}/env"; }
    x264
    cargo install -q --locked cargo-deb
    # On its own it would build every library here, with all that the viewer needs.
    cargo build --release --locked -p slip-host -p slip-gnome-gl -p slip-smithay-gl -p slip-kwin-gl
    cargo deb -q -p slip-host --no-build -o dist/
    # Proxmox VE only exists for x86-64.
    [ "$(uname -m)" != x86_64 ] || cargo deb -q -p slip-host --variant proxmox --no-build -o dist/ ;;
  rpm)
    # Some mirrors nearly stand still. Slow ones are left, and what hangs all the same is started again.
    for n in 1 2 3; do
      timeout 420 dnf -y -q --setopt=minrate=300k --setopt=timeout=10 --setopt=max_parallel_downloads=10 --setopt=install_weak_deps=False \
        install rust cargo gcc clang-devel pkgconf-pkg-config pipewire-devel libxkbcommon-devel libva-devel rpm-build git-core nasm make diffutils && break
      [ $n -lt 3 ]
    done
    x264
    cargo install -q --locked cargo-generate-rpm
    cargo build --release --locked -p slip-host -p slip-gnome-gl -p slip-smithay-gl -p slip-kwin-gl
    "${CARGO_HOME:-$HOME/.cargo}/bin/cargo-generate-rpm" -p crates/host --auto-req find-requires -o dist/ ;;
  *) echo "deb or rpm" >&2; exit 2 ;;
esac
ls -l dist
