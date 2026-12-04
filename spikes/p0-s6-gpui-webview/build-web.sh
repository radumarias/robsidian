#!/usr/bin/env bash
# Builds the editor page into web/dist with the web app's Vite. Needs `pnpm install` at the repo root.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
pnpm --dir "$here/../../apps/web" exec vite build --config "$here/web/vite.config.mjs"
