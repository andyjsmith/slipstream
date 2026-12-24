#!/bin/bash
# Tests and packs the browser client into dist/, as a package that npm can install. Needs node.
set -euo pipefail
cd "$(dirname "$0")/.."; mkdir -p dist
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT
cp -r web bridge "$D/"; cd "$D/web"; rm -rf node_modules dist
npm ci --no-audit --no-fund && npm run check && npm test && npm run build
npm version --no-git-tag-version "$V" >/dev/null
npm pack --pack-destination "$OLDPWD/dist"
