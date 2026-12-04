#!/usr/bin/env bash
# Builds the page into web/: the Rust agent as Wasm (web/pkg) and the worker bundle with
# WebLLM (web/build). Needs the wasm32-unknown-unknown target, wasm-bindgen-cli at the
# version Cargo.toml pins (cargo install wasm-bindgen-cli --version =0.2.130 --locked),
# Node 20 or later, and network access to crates.io, GitHub and npm.
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-target}"
cargo build --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript --out-dir web/pkg \
  "$target/wasm32-unknown-unknown/release/p0_s2_browser_agent.wasm"
npm ci --no-audit --no-fund
npm run bundle
ls -l web/pkg/*.wasm web/build/worker.js
printf 'agent wasm gzip -9: %s bytes\n' "$(gzip -9 -c web/pkg/p0_s2_browser_agent_bg.wasm | wc -c)"
