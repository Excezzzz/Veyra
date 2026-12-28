#!/bin/sh
set -eu
cd "$(dirname "$0")"
RUSTFLAGS="-C target-feature=+crt-static --remap-path-prefix=$HOME=/build" cargo "$@" --release --locked --target x86_64-unknown-linux-gnu --target-dir ../target/worker
