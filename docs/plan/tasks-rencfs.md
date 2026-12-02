# Tasks in rencfs

Read [README.md](README.md) first for the columns, the run rules and the fixed decisions.

These rows are work in `xoriors/rencfs`, the crypto and locked-vault layer. They are
planned and tracked here because Robsidian depends on them. Each row ends in a pull
request against `xoriors/rencfs`, and the owner merges it.

Before a row starts, re-check the state of the rencfs repo. The notes below were true on
2 December 2026.

## Lane C: needed before Robsidian's crypto code

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [E-01](https://github.com/radumarias/robsidian/issues/147) | Build on the stable toolchain: find every nightly feature in use, replace each one, pin a minimum supported Rust version | Opus | high | - | - | `cargo build` and the tests pass on stable in CI |
| [E-02](https://github.com/radumarias/robsidian/issues/148) | Put the command line and FUSE dependencies behind features, so the library can be used with `default-features = false` and pulls in neither | Sonnet | high | - | E-01 | A library-only build compiles with no FUSE or CLI crate in `cargo tree` |
| [E-03](https://github.com/radumarias/robsidian/issues/149) | The crypto and stream modules compile for `wasm32-unknown-unknown`, with a CI job and a round-trip test run in Node | Sonnet | high | - | E-02 | The CI job is green; encrypt then decrypt of a stream passes in Wasm |
| [E-04](https://github.com/radumarias/robsidian/issues/150) | Release: version bump, changelog, release notes, `cargo publish --dry-run`. The owner publishes | Sonnet | low | - | E-03; owner: `cargo publish` | The dry run passes and the release pull request is ready |

## After that: needed for locked vaults

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [E-05](https://github.com/radumarias/robsidian/issues/151) | Rebase pull request 264 onto `main` and resolve the conflicts (on 2 December: `Cargo.toml`, `README.md`, `check-before-push.sh`, `java-bridge/Cargo.lock`) | Sonnet | high | - | E-01 | The pull request is mergeable and its checks pass |
| [E-06](https://github.com/radumarias/robsidian/issues/152) | Replace the thread-local global in the pull request 264 line with an explicit vault handle, re-enable the spawn test, and remove the `block_in_place` helpers | Opus | high | advise | E-05 | The spawn test passes; no thread-local state is left in the library |
| [E-07a](https://github.com/radumarias/robsidian/issues/153) | Storage abstraction design for issue #111: a trait for files, atomic writes, listing and capability flags, shared in shape with Robsidian's `docs/design/storage.md` | Opus | xhigh | advise | E-06 | Design merged and consistent with P1-01a |
| [E-07b](https://github.com/radumarias/robsidian/issues/154) | `std::fs` and in-memory backends for that trait, with one conformance suite | Opus | high | - | E-07a | The suite passes on both backends |
| [E-07c](https://github.com/radumarias/robsidian/issues/155) | Port `EncryptedFs` onto the trait | Opus | xhigh | - | E-07b | The existing rencfs test suite passes on both backends |
| [E-08](https://github.com/radumarias/robsidian/issues/156) | Recovery phrase: finish the work on branch `add-recovery-phrase` (pull requests 260 and 272) | Opus | high | advise | E-01 | A vault opens with its recovery phrase; the tests cover a wrong and a mistyped phrase |
| [E-09](https://github.com/radumarias/robsidian/issues/157) | Key slots: several wrapped copies of the master key, with X-Wing device slots next to the passphrase slot, and a versioned on-disk format with migration | Opus | xhigh | advise | E-07c, E-08 | An old vault opens after migration; each slot unlocks the same key |

## Notes

- `xoriors/rencfs` is not attached to the sessions that wrote this plan, so these rows
  are tracked as issues in `radumarias/robsidian` under the `rencfs` label. Move them
  to the rencfs repo if that is where they should live.
- E-07a and P1-01a describe the same storage shape from two sides. Write them together
  or one right after the other, and keep them consistent.
- E-04 and every merge are the owner's steps.
