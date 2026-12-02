#!/usr/bin/env bash
# Builds the spike wasm into web/pkg. Needs wasm-bindgen-cli at the same version as
# the wasm-bindgen crate (cargo install wasm-bindgen-cli --version =0.2.130 --locked).
set -euo pipefail
cd "$(dirname "$0")"
cargo build --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript --out-dir web/pkg \
  target/wasm32-unknown-unknown/release/p0_s1_opfs.wasm
ls -l web/pkg/*.wasm
gzip -9 -c web/pkg/p0_s1_opfs_bg.wasm | wc -c
