# robsidian

Obsidian opinionated clone

## Build

Needs `rustup` (the pinned toolchain, `rustfmt`, `clippy` and the `wasm32-unknown-unknown`
target install themselves from `rust-toolchain.toml`), Node 22+ and pnpm 10.

```sh
cargo build --workspace
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Wasm: only these two crates build for wasm32
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown

# Web app. Needs wasm-bindgen-cli at the version of the `wasm-bindgen` crate, once:
cargo install --locked wasm-bindgen-cli --version 0.2.130
pnpm install
pnpm --filter web dev        # builds the core for the browser, then the dev server
pnpm --filter web build:core # just the core: cargo build + wasm-bindgen into apps/web/src/core/pkg/
pnpm --filter web typecheck  # builds the core first if apps/web/src/core/pkg is missing
pnpm --filter web lint
pnpm --filter web test
pnpm --filter web build

# Browser tests (Playwright must be resolvable; builds first)
pnpm --filter web e2e

# Wasm tests in Node (needs wasm-bindgen-cli, which provides wasm-bindgen-test-runner)
cargo test -p robsidian-core-wasm --target wasm32-unknown-unknown
```

`pnpm --filter web dev` and `build` run `wasm-opt` on the module when `binaryen` is on the
`PATH`, and skip it otherwise.

### Crates

| Crate | Package | Wasm |
| --- | --- | --- |
| `crates/core` | `robsidian-core` | yes |
| `crates/core-wasm` | `robsidian-core-wasm` | yes (cdylib + rlib, wasm-bindgen) |
| `crates/core-ffi` | `robsidian-core-ffi` | no (native FFI, UniFFI later) |
| `crates/sync-worker` | `robsidian-sync-worker` | no for now (workers-rs, built with its own tooling later) |
| `crates/desktop` | `robsidian-desktop` | no, never |
