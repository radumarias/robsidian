#!/usr/bin/env bash
# Runs the core's browser tests (the storage conformance suite in a dedicated worker,
# against OPFS) in headless Chromium through Playwright. Extra arguments go to
# `cargo test`, e.g. a test name filter after `--`.
#
#   scripts/test-wasm-browser.sh
#   BROWSER=firefox scripts/test-wasm-browser.sh     # where Playwright has Firefox
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER="node $root/scripts/wasm-test-runner.mjs"
exec cargo test --manifest-path "$root/Cargo.toml" -p robsidian-core \
  --target wasm32-unknown-unknown --features test-util --test storage_browser "$@"
