#!/bin/bash
# Downloads the signed Virtual Display Driver (MIT licence) that the Windows host uses, to dist/display
cd "$(dirname "$0")/.." || exit
V=26.12.3 SUM=9238068c6288e05445381e7bfb111d71e1a554d44f5f9293d5156d181c83c066
URL=https://github.com/VirtualDrivers/Virtual-Display-Driver
[ -e dist/display/MttVDD.inf ] && [ "$(cat dist/display/version 2>/dev/null)" = $V ] && exit
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
curl -fsSL -o "$T/d.zip" "$URL/releases/download/$V/VirtualDisplayDriver-x64.Driver.Only.zip" || exit
echo "$SUM  $T/d.zip" | sha256sum -c --quiet || exit
curl -fsSL -o "$T/LICENSE" "https://raw.githubusercontent.com/VirtualDrivers/Virtual-Display-Driver/$V/LICENSE" || exit
rm -rf dist/display; mkdir -p dist/display
python3 -I -c 'import sys, zipfile
z = zipfile.ZipFile(sys.argv[1])
for n in ("MttVDD.inf", "MttVDD.cat", "MttVDD.dll"): open("dist/display/" + n, "wb").write(z.read(n))' "$T/d.zip" || exit
cp "$T/LICENSE" dist/display/LICENSE.txt; echo $V > dist/display/version
