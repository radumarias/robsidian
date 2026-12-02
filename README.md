# robsidian

> [!WARNING]
> Robsidian is in active development: things change and break often, and notes are not encrypted at rest yet. Do not use it for data you cannot afford to lose.

Robsidian is an opinionated, Obsidian-compatible Markdown notes app. Your notes stay plain
`.md` files that open unchanged in Obsidian. One Rust core runs the web, desktop and mobile
apps, every AI model runs on your device, and sync goes through servers that only ever see
ciphertext. Today the web app works; desktop, the on-device agent, sync and mobile are
planned.

Try the web app: <https://robsidian-web.42dev.workers.dev>

## Screenshots

<p align="center">
  <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/live-preview-typing.gif" alt="Typing Markdown in Robsidian and watching Live Preview render it" width="800">
</p>

<table>
  <tr>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/editor-light.png" alt="Live Preview: headings, tasks, tables and callouts render as you write"><br>
      <sub>Live Preview: headings, tasks, tables and callouts render as you write</sub>
    </td>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/editor-blocks-dark.png" alt="Code, math and Mermaid diagrams, here in the dark theme"><br>
      <sub>Code, math and Mermaid diagrams, here in the dark theme</sub>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/backlinks-light.png" alt="Backlinks show every note that links here, with context"><br>
      <sub>Backlinks show every note that links here, with context</sub>
    </td>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/search-dark.png" alt="Full-text search over the whole vault"><br>
      <sub>Full-text search over the whole vault</sub>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/wikilinks-backlinks.gif" alt="Follow a wikilink, then see the backlinks and outline"><br>
      <sub>Follow a wikilink, then see the backlinks and outline</sub>
    </td>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/palette-switcher.gif" alt="Command palette and quick switcher, all from the keyboard"><br>
      <sub>Command palette and quick switcher, all from the keyboard</sub>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/palette-dark.png" alt="Every command is in the palette, with its shortcut"><br>
      <sub>Every command is in the palette, with its shortcut</sub>
    </td>
    <td width="50%">
      <img src="https://raw.githubusercontent.com/radumarias/robsidian/media/lock-light.png" alt="A vault locked with a passkey or a recovery phrase"><br>
      <sub>A vault locked with a passkey or a recovery phrase</sub>
    </td>
  </tr>
</table>

These pictures are regenerated automatically from `main` and published to the `media` branch,
so they match the current app (see [apps/web/e2e/README.md](apps/web/e2e/README.md#readme-screenshots-and-gifs)).

## How it works

```mermaid
flowchart LR
  web["Web app<br/>React + CodeMirror 6"] -- "Wasm in a Web Worker" --> core["robsidian-core<br/>(Rust, yrs)"]
  desk["Desktop<br/>GPUI + editor webview"] -.-> core
  mobile["Android, iOS<br/>editor WebView"] -.->|"UniFFI"| core
  core --> files[("Vault files<br/>.md, OPFS on web")]
  core -.->|"encrypted updates"| relay["Cloudflare Durable Object<br/>ciphertext only"]
  classDef planned stroke-dasharray: 5 5,color:#777
  class desk,mobile,relay planned
```

Dashed parts are planned.

- **One core.** `robsidian-core` holds all the logic: the vault, the document model, the
  index and search. The web app runs it as Wasm in a Web Worker; desktop and mobile will
  call it natively.
- **Notes are Yjs documents.** The editor (CodeMirror 6 with `yjs`) and the core (`yrs`)
  exchange Yjs updates, and the core writes the Markdown back to the note's file.
- **Built today:** the web app, with vaults stored in SQLite in the browser's private
  storage (OPFS), Live Preview, backlinks, tags, full-text search and a temporary passkey
  lock.
- **Planned:** a GPUI desktop app (Phase 2), an on-device agent (Phase 3), end-to-end
  encrypted sync with post-quantum keys (Phase 4), Android and iOS (Phases 6 and 9).

Read [docs/architecture.md](docs/architecture.md) for the diagrams, the code map and the
design notes.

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
