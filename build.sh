#!/bin/sh
set -eu
cd "$(dirname "$0")"
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
cargo build --release --locked "$@"
worker/build.sh build "$@"
