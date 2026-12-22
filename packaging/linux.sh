#!/bin/bash
# Builds the host's package for the system this runs on, into dist/: linux.sh deb|rpm
# Needs root to install the build tools, so run it in a container or on a build server.
set -euo pipefail
cd "$(dirname "$0")/.."; export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target} CARGO_PROFILE_RELEASE_STRIP=true; mkdir -p dist
case ${1:?deb or rpm} in
  deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get -qq update
    apt-get -qq install -y --no-install-recommends build-essential ca-certificates curl pkg-config libclang-dev \
      libpipewire-0.3-dev libspa-0.2-dev libx264-dev libxkbcommon-dev dpkg-dev >/dev/null
    command -v cargo >/dev/null || { curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal; . "$HOME/.cargo/env"; }
    cargo install -q --locked cargo-deb
    cargo deb -q -p slip-host -o dist/ ;;
  rpm)
    # x264 is in RPM Fusion, which users of the package need too.
    dnf -y -q install "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm"
    dnf -y -q --setopt=install_weak_deps=False install rust cargo gcc clang-devel pkgconf-pkg-config pipewire-devel \
      x264-devel libxkbcommon-devel rpm-build
    cargo install -q --locked cargo-generate-rpm
    cargo build --release --locked -p slip-host
    "${CARGO_HOME:-$HOME/.cargo}/bin/cargo-generate-rpm" -p crates/host --auto-req find-requires -o dist/ ;;
  *) echo "deb or rpm" >&2; exit 2 ;;
esac
ls -l dist
