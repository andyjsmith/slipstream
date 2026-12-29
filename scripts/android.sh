#!/bin/bash
# Builds the Android app with Docker into dist/slipstream-VERSION.apk
# Usage: android.sh [COMMAND]...   runs something else in the build image, in apps/android
cd "$(dirname "$0")/.." || exit
docker image inspect slip-android >/dev/null 2>&1 || docker build -t slip-android -f docker/android.Dockerfile docker || exit
[ $# -gt 0 ] || set -- ./build.sh
KEY=(); for v in ANDROID_KEYSTORE ANDROID_KEYSTORE_PASSWORD; do [ -z "${!v:-}" ] || KEY+=(-e "$v"); done
mkdir -p dist
exec docker run --rm -v "$PWD:/src" -v slip-cargo:/cargo -v slip-android-target:/target -v slip-gradle:/gradle -w /src/apps/android \
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target -e GRADLE_USER_HOME=/gradle -e WHO="$(id -u):$(id -g)" "${KEY[@]}" slip-android "$@"
