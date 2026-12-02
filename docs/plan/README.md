# Robsidian task plan

This folder turns the Robsidian plan into tasks. Every row says what to build, which
model does it, at what effort, whether Fable is consulted, what must be merged first,
and how to check that it is done.

Every row is also a GitHub issue, and the work is managed there. This folder is the
specification. See "Where the work is managed" below.

| File | Covers |
|---|---|
| [tasks-v1.md](tasks-v1.md) | Phases 0 to 5, the v1 line, broken down to substeps |
| [tasks-after-v1.md](tasks-after-v1.md) | Locked vaults, Android, canvas and media, collaboration, iOS, at step level |
| [tasks-rencfs.md](tasks-rencfs.md) | Work in `xoriors/rencfs` that Robsidian depends on |
| [gate-p1.md](gate-p1.md) | The Phase 1 gate: each row's check, the bug list, the plan changes and the owner's decisions |
| `TASKS.md` in `radumarias/rig-durable` | The durable agent crate, in its own repo |

## How to read a row

| Column | Meaning |
|---|---|
| ID | `P3-06a` is phase 3, step 06, substep a. `D-` rows are rig-durable, `E-` rows are rencfs |
| Work | What to build or write |
| Model | The model that does the work: Sonnet, Opus or Fable |
| Effort | The effort level to set for the session: low, medium, high or xhigh |
| Fable | `advise` means Fable is the advisor for this row. `-` means it is not used |
| Needs | Rows that must be merged first. `owner:` names something only the repo owner can provide |
| Done when | A check that a person or CI can run |

## Where the work is managed

Each row has an issue whose title starts with the row's ID, such as `[P3-07]`. The ID in
each table links to it. Rows for rig-durable are issues in `radumarias/rig-durable`.
Rows for rencfs are issues in this repo under the `rencfs` label.

| On the issue | Meaning |
|---|---|
| Milestone | The phase |
| `model: sonnet`, `model: opus`, `model: fable` | The model that does the row |
| `effort: low`, `effort: medium`, `effort: high`, `effort: xhigh` | The effort level for the session |
| `fable: advise` | Fable is the advisor for the row |
| `design`, `spike`, `gate` | The kind of row |
| `needs: owner` | The row needs something only the owner can provide |
| `rencfs` | The work happens in `xoriors/rencfs` |

The rules that keep the issues and this folder in step:

- An open issue is work to do. Assign it when a session starts on it. The pull request
  says `Closes #N`, so merging closes the issue.
- Status, questions and results go on the issue. The row here changes only when the
  work itself changes.
- When a row changes (scope, model, effort, needs), change it here by pull request and
  update the issue's body and labels to match.
- New work gets a row here first, then an issue with the same labels.
- A phase is done when its milestone has no open issue and the owner has passed the
  gate.

Useful filters: `is:open label:"model: sonnet" milestone:"Phase 1: web MVP"` lists what
a Sonnet session can pick up in phase 1, and `is:open label:"needs: owner"` lists what
waits for the owner.

## How to run a row

1. Take the row's issue. Start a session on the row's model and effort. Give it the
   issue, the design notes the row names, and this file.
2. A step and its substeps that share a model and effort run in one session and one pull
   request. A substep with a different model gets its own session, or runs as a subagent
   of the step's session on that model.
3. One step, one pull request. The pull request quotes the row's "Done when" and shows
   the check passing.
4. When the row says `advise`, the session consults Fable at two points and no more:
   after the design note or plan is written and before any code, and on the finished
   diff before review. Fable reads and answers. It does not write the code. The pull
   request lists Fable's points and what was done about each.
5. When the Model is Fable, Fable does the row itself. That happens only on the rows
   listed under "Rows Fable does itself".

## How models and effort were chosen

The rule is written down so that a new row can be assigned the same way.

| Model and effort | Use it when | Typical rows |
|---|---|---|
| Sonnet, low | The work is mechanical and holds no decisions | version bumps, dry runs, renames |
| Sonnet, medium | The spec is clear, a pattern exists in the repo, and a mistake shows up at once | UI panels, routes, CI, docs, packaging |
| Sonnet, high | The spec is clear but there are many edge cases | parsers, file-format compatibility, editor decorations |
| Opus, high | The row defines an interface others build on, crosses crates, or works in a thinly documented stack | core API, storage trait, GPUI shell, model backends |
| Opus, xhigh | A bug would be silent and show up late | CRDT document model, durable replay, sync engine, crypto code |
| Fable advises | The row fixes a design that is costly to change once others build on it, or security-sensitive code is about to merge | design notes, crypto and sync merges |
| Fable does it | A mistake could not be fixed after release without breaking users' data or secrecy, and the work is design or review, not volume | key hierarchy, sync protocol, security review |

No row starts at `max` effort. Effort is a starting point: raise it one level only after
a row fails its check at the planned level.

## When a row goes wrong

If a session fails the same "Done when" check twice, or finds that the spec it was given
is wrong, it stops and says so. The row is then re-run one level up:

Sonnet medium, then Sonnet high, then Opus high, then Opus xhigh, then Opus xhigh with
Fable advising.

Change the row in the same pull request, and the issue's labels with it, so the plan
stays true. Moving down is fine too:
mechanical leftovers of an Opus row go to Sonnet.

## Rows Fable does itself

| Row | Why |
|---|---|
| P4-01, keys and threat model spec | A wrong key hierarchy cannot be repaired after vaults exist |
| P4-02, sync protocol spec | A wrong log or snapshot rule loses or forks user data on every device |
| P4-15, security review before v1 | The last check before real notes depend on the crypto and sync code |
| S-01, share-grant protocol spec (after v1) | It extends the key hierarchy to other people |
| S-08, security review of sharing (after v1) | The last check before notes are shared with other people |

Everything else is Opus or Sonnet, with Fable advising where the row says so.

## Order

Three lanes can start on day one and run side by side:

| Lane | Rows | Repo |
|---|---|---|
| A | P0-01 onward | `radumarias/robsidian` |
| B | D-01 to D-09 | `radumarias/rig-durable` |
| C | E-01 to E-04 | `xoriors/rencfs` |

Where the lanes meet:

| Robsidian row | Waits for |
|---|---|
| P0-S5, keys in the Wasm core | E-03, rencfs builds for Wasm |
| P3-07, agent loop | D-09, rig-durable storage backends |
| P4-04, crypto module | E-04, a stable rencfs release |
| L-01, locked vaults | E-07c, rencfs on the storage trait |

Each phase ends with a gate row. The gate checks every row's result, updates this plan,
and the owner decides whether the phase passes.

## Phases and rough size

Estimates are for one person and are rough.

| # | Phase | Weeks |
|---|---|---|
| 0 | Foundations and spikes | 3 to 4 |
| 1 | Web MVP | 7 to 9 |
| 2 | Desktop v0 | 4 to 6 |
| 3 | Agent v1 | 7 to 9 |
| 4 | End-to-end encrypted sync | 7 to 8 |
| 5 | Power features | 5 to 7 |
| | **v1 line** | **33 to 43** |
| 5b | Locked vaults with rencfs | 3 to 4 |
| 6 | Android | 8 to 9 |
| 7 | Canvas, Excalidraw, mindmaps, PDF, audio | 6 to 8 |
| 8 | Collaboration, sharing, Web Clipper | 6 |
| 9 | iOS | 5 to 7 |

## Steps only the owner takes

Sessions prepare these and stop. They do not do them.

- Creating accounts, tokens, signing certificates and store listings.
- `cargo publish` and any other release that cannot be withdrawn.
- Production deploys and anything that changes or deletes user data.
- Merging into `xoriors/rencfs`.
- Changing a fixed decision below.

## Fixed decisions

These came from the owner. A row that seems to need a different answer stops and asks.

- Notes are plain `.md` files. An Obsidian vault opens unchanged: files, `[[links]]`,
  properties, Tasks and Kanban formats.
- Servers are zero-access. They store and relay ciphertext only. No plaintext, key,
  note title or search index leaves a device.
- Every AI model runs on the device. There is no cloud model and no model proxy, not
  even with a user's own API key. AI is off until it is switched on for a vault.
- Cryptography is post-quantum: X-Wing wraps keys, Ed25519 with ML-DSA-65 signs. No
  home-made primitives.
- One Rust core, `robsidian-core`, serves every client. One CodeMirror 6 editor bundle
  serves every client, in a webview on desktop and mobile.
- The CRDT is Yjs: `yrs` in the core, `yjs` in the editor.
- Desktop is a GPUI shell around the shared editor. No native editor is planned.
- The agent is Rig with rig-durable, which lives in its own repo and is built to be
  published.
- rencfs (`xoriors/rencfs`) is the crypto and locked-vault layer.
- The local model family is Qwen3.5, confirmed or replaced by the benchmark in P0-S7.
  Devices too weak for a model keep AI off in v1.
