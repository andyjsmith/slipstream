#!/bin/bash
# Builds the Windows viewer from WSL with the Rust toolchain installed on Windows.
# Usage: viewer-build.sh [cargo command and options]; the default is a release build.
cd "$(dirname "$0")/.."
CARGO=$(ls /mnt/c/Users/*/.cargo/bin/cargo.exe | head -1)
# Not under AppData: Windows hides what packaged apps write there from other programs.
OUT="$(cd /mnt/c && cmd.exe /c 'echo %USERPROFILE%' 2>/dev/null | tr -d '\r')\\slip-build"
[ $# -gt 0 ] || set -- build --release
"$CARGO" "$@" -p slip-viewer --target-dir "$OUT" || exit
echo "built in $OUT"
