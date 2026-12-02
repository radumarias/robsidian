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

# Web app
pnpm install
pnpm --filter web dev        # dev server
pnpm --filter web typecheck
pnpm --filter web lint
pnpm --filter web build
```

### Crates

| Crate | Package | Wasm |
| --- | --- | --- |
| `crates/core` | `robsidian-core` | yes |
| `crates/core-wasm` | `robsidian-core-wasm` | yes (cdylib + rlib, wasm-bindgen) |
| `crates/core-ffi` | `robsidian-core-ffi` | no (native FFI, UniFFI later) |
| `crates/sync-worker` | `robsidian-sync-worker` | no for now (workers-rs, built with its own tooling later) |
| `crates/desktop` | `robsidian-desktop` | no, never |
