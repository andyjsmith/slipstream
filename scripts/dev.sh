#!/bin/bash
# Run a command in the Fedora dev image with the repo mounted and build caches kept.
cd "$(dirname "$0")/.." && exec docker run --rm -v "$PWD:/src" -v slip-cargo:/cargo -v slip-target:/target \
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target -w /src slip-dev "$@"
