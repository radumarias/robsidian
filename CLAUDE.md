# Robsidian

An opinionated, Obsidian-compatible Markdown notes app: one Rust core for web, desktop
and mobile, on-device AI, and end-to-end encrypted sync through servers that can read
nothing.

## Where the work is

- The task plan is in [docs/plan](docs/plan/README.md). Read its README before any work.
- Every row of the plan is a GitHub issue. Work is managed in the issues. Rows for
  rig-durable are issues in `radumarias/rig-durable`.
- Design notes go in `docs/design/`, spike findings in `docs/spikes/`.

## How to work on a row

1. Take one issue. Its labels give the model and the effort level for the session, and
   `fable: advise` means Fable is consulted twice: after the design or plan is written,
   and on the finished diff. If the session is on a different model or effort, say so
   before starting.
2. Check that every row under "Needs" is merged. If one is not, stop and say so.
3. One row, one pull request. Quote the row's "Done when", show the check passing, and
   write `Closes #N`.
4. If the row turns out to be wrong, or its check fails twice, stop and say so. Do not
   widen the row. The plan README has the rule for re-running a row one level up.
5. When a row changes, change it in `docs/plan/` and update the issue's body and labels
   in the same pull request.

## Rules that do not bend

The fixed decisions are listed at the end of the [plan README](docs/plan/README.md). The
ones a session is most likely to trip over:

- No plaintext, key, note title or search index leaves a device. Servers store and
  relay ciphertext only.
- Every AI model runs on the device. Do not add a cloud model, a model proxy or a
  hosted inference call, not even behind a user's own API key.
- Notes stay plain `.md` files that open unchanged in Obsidian.
- No home-made cryptography. Key wrapping is X-Wing, signatures are Ed25519 with
  ML-DSA-65, and file encryption goes through rencfs.
- The CRDT is Yjs: `yrs` in the core, `yjs` in the editor.

## Steps only the owner takes

Prepare these and stop: creating accounts, tokens and certificates, `cargo publish`,
production deploys, anything that changes or deletes user data, and merges into
`xoriors/rencfs`.

## Practical notes

- Re-check the current version of a crate or package before pinning it.
- The core must build for native targets and for `wasm32-unknown-unknown`. It is
  single-threaded on Wasm.
- On Wasm, `rusqlite` needs `sqlite-wasm-rs` with its `wasm-bindgen` feature as a
  direct dependency, or linking fails.
