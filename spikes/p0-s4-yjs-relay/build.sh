#!/usr/bin/env bash
# Builds every part of the P0-S4 spike. Run from this folder.
set -euo pipefail
cd "$(dirname "$0")"

npm install --no-audit --no-fund
npm run build:web

# yrs replay check: native binary, and Wasm bound for Node.
(cd yrs-check && cargo build --release && cargo build --release --lib --target wasm32-unknown-unknown)
wasm-bindgen --target nodejs --out-dir yrs-check/pkg yrs-check/target/wasm32-unknown-unknown/release/p0_s4_yrs_check.wasm
echo '{"type":"commonjs"}' > yrs-check/pkg/package.json

# The relay is built by `wrangler dev` through worker-build (see relay/wrangler.toml).
