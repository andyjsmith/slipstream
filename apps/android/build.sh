#!/bin/bash
# Builds the app into dist/. Runs in the image of docker/android.Dockerfile. scripts/android.sh does that.
# It is signed with the key in ANDROID_KEYSTORE (a PKCS12 file as base64, with one key) if there is one, and otherwise with one
# made up on the spot, which means that a later build only installs after removing this one.
set -euo pipefail
cd "$(dirname "$0")"
./core.sh
V=$(sed -n 's/^version = "\(.*\)"/\1/p' ../../Cargo.toml | head -1); K=$(mktemp -d); trap 'rm -rf "$K"' EXIT
export KEY_FILE=$K/key.p12 KEY_PASSWORD=${ANDROID_KEYSTORE_PASSWORD:-slipstream}
if [ -n "${ANDROID_KEYSTORE:-}" ]; then
  base64 -d <<<"$ANDROID_KEYSTORE" >"$KEY_FILE"
else
  keytool -genkeypair -keystore "$KEY_FILE" -storetype PKCS12 -storepass "$KEY_PASSWORD" -alias slipstream -keyalg EC -groupname secp256r1 \
    -validity 10000 -dname CN=Slipstream 2>/dev/null
fi
KEY_ALIAS=$(keytool -list -keystore "$KEY_FILE" -storepass "$KEY_PASSWORD" 2>/dev/null | grep -m1 PrivateKeyEntry | cut -d, -f1); export KEY_ALIAS
gradle --no-daemon -q -Pversion="$V" lintRelease testReleaseUnitTest assembleRelease
mkdir -p ../../dist; cp app/build/outputs/apk/release/app-release.apk "../../dist/slipstream-$V.apk"; ls -l "../../dist/slipstream-$V.apk"
[ -z "${WHO:-}" ] || chown -R "$WHO" ../../dist/slipstream-"$V".apk app/build app/src/main/jniLibs .gradle .kotlin 2>/dev/null || true
