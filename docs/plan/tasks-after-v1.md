# Tasks after v1: phases 5b to 9

Read [README.md](README.md) first for the columns, the run rules and the fixed decisions.

These phases are planned at step level. When a phase is about to start, its first row
breaks the steps into substeps the way [tasks-v1.md](tasks-v1.md) does, using what v1
taught, and assigns a model and effort to each substep with the rule in the README.

## Phase 5b: locked vaults with rencfs (3 to 4 weeks)

Goal: a vault whose files are encrypted at rest on the device and unlocked on demand.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [L-01](https://github.com/radumarias/robsidian/issues/107) | Design and build the locked-vault storage backend: rencfs `EncryptedFs` behind the storage trait from P1-01, with the vault key coming from the P4-01 hierarchy | Opus | high | advise | P5-10, E-07c | The storage conformance suite passes on a locked vault; no plaintext file name or content is on disk |
| [L-02](https://github.com/radumarias/robsidian/issues/108) | Lock and unlock in the apps: create a locked vault, unlock, auto-lock on idle, change passphrase | Sonnet | medium | - | L-01 | End-to-end test passes on web and desktop |
| [L-03](https://github.com/radumarias/robsidian/issues/109) | Key slots design with X-Wing device slots, so a locked vault opens on each enrolled device without sharing a passphrase | Opus | xhigh | advise | L-01, E-09 | Design merged and consistent with `docs/design/keys.md` |
| [L-04](https://github.com/radumarias/robsidian/issues/110) | Key slots in the apps, and migration of existing locked vaults | Opus | high | - | L-03 | An old locked vault opens after the update and gains a slot per device |
| [L-05](https://github.com/radumarias/robsidian/issues/111) | Gate | Opus | high | - | all of 5b | The owner passes the gate |

## Phase 6: Android (8 to 9 weeks)

Goal: the main mobile app, in Kotlin Multiplatform with Compose, on the shared core and
the shared editor.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [A-01](https://github.com/radumarias/robsidian/issues/112) | Design note `docs/design/mobile-ffi.md`: the UniFFI surface of `core-ffi`, threading and async across the boundary, callbacks for events, errors, and what stays out of the boundary. Also the substep breakdown for this phase | Opus | high | advise | P5-10 | Note merged; the same surface serves Android and iOS |
| [A-02](https://github.com/radumarias/robsidian/issues/113) | `core-ffi` with UniFFI and Kotlin bindings through `gobley`, built for arm64 and x86_64 in CI | Opus | high | - | A-01 | An instrumented test opens the fixture vault through the bindings |
| [A-03](https://github.com/radumarias/robsidian/issues/114) | Compose shell: navigation, file tree, tabs, search, settings, on the pattern of the web app | Sonnet | high | - | A-02 | Each screen shows the same data as the web app for the fixture vault |
| [A-04](https://github.com/radumarias/robsidian/issues/115) | Editor in an Android WebView: the shared bundle served offline, the bridge on the P0-05a protocol, keyboard, selection and IME checked | Sonnet | high | - | A-02 | An edit in the WebView reaches the file; typing with a non-Latin keyboard works |
| [A-05](https://github.com/radumarias/robsidian/issues/116) | Vault storage on Android: app storage and the Storage Access Framework for a user folder, with a watcher or rescan | Opus | high | - | A-02 | A vault in a user folder opens, edits and survives a restart |
| [A-06](https://github.com/radumarias/robsidian/issues/117) | Local models on Android: llama.cpp build for arm64 with the GPU or NPU path the P0-S3 finding supports, model download, the device check | Opus | high | - | A-02, P3-12 | The P0-S7 eval runs on two reference phones; weak devices keep AI off |
| [A-07](https://github.com/radumarias/robsidian/issues/118) | Sync and unlock on Android: the P4 engine through the bindings, passkey or passphrase unlock, background sync within platform limits | Opus | high | advise | A-05, P4-17 | Phone, web and desktop converge on the fixture vault |
| [A-08](https://github.com/radumarias/robsidian/issues/119) | Share targets and quick capture: text, links and files shared into a note, an audio recorder | Sonnet | medium | - | A-03 | A shared link lands in the chosen note |
| [A-09](https://github.com/radumarias/robsidian/issues/120) | Release build: signing config, store listing assets, a pre-launch test pass | Sonnet | medium | - | A-07; owner: Play Console account and signing key | A signed bundle builds in CI |
| [A-10](https://github.com/radumarias/robsidian/issues/121) | Gate | Opus | high | - | all of 6 | The owner passes the gate |

## Phase 7: canvas, Excalidraw, mindmaps, PDF, audio (6 to 8 weeks)

Goal: the non-Markdown file types, each stored in an open format.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [C-01](https://github.com/radumarias/robsidian/issues/122) | Canvas design: JSON Canvas files as they are in Obsidian, how a canvas is held as a Yjs document, and how it syncs. Also the substep breakdown for this phase | Opus | high | - | P5-10 | Design merged |
| [C-02](https://github.com/radumarias/robsidian/issues/123) | Canvas editor: cards, links, groups, embeds of notes and images | Sonnet | high | - | C-01 | A canvas made in Obsidian opens, edits and opens again in Obsidian unchanged where untouched |
| [C-03](https://github.com/radumarias/robsidian/issues/124) | Excalidraw drawings, embedded and as files, in the format the Obsidian Excalidraw plugin reads | Sonnet | medium | - | C-01 | A drawing round-trips with the plugin |
| [C-04](https://github.com/radumarias/robsidian/issues/125) | Mindmaps drawn with Pele from a note's outline | Sonnet | medium | - | P1-06e | A mindmap follows edits to the outline |
| [C-05](https://github.com/radumarias/robsidian/issues/126) | PDF viewer with highlights and notes kept in a sidecar Markdown file | Sonnet | high | - | P5-10 | A highlight links back to its page and survives a rename of the PDF |
| [C-06](https://github.com/radumarias/robsidian/issues/127) | Audio notes: record, play, attach | Sonnet | medium | - | P5-10 | A recording is saved as an attachment and plays on every client |
| [C-07](https://github.com/radumarias/robsidian/issues/128) | Local transcription: a Whisper-class model on the P3-01 backends, opt-in like every model | Opus | high | - | C-06, P3-12 | A recording is transcribed on the device with no network request |
| [C-08](https://github.com/radumarias/robsidian/issues/129) | Gate | Opus | high | - | all of 7 | The owner passes the gate |

## Phase 8: collaboration, sharing, Web Clipper (6 weeks)

Goal: share a note or a folder with another person without the server learning anything.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [S-01](https://github.com/radumarias/robsidian/issues/130) | Spec `docs/design/sharing.md`: share grants as an extension of the key hierarchy, a key per shared note or folder wrapped to each member with X-Wing, signed membership changes, removal with key rotation, what a removed member can still read, and what the server sees. First paths (P1-02s): a person given a vault document, or the entries of a folder, also reads each note's `first`, the path it was created at, which can hold a title or a folder name the user renamed away, also before the vault was attached; treat `first` as `name` and decide whether a shared entry carries it | Fable | high | - | P5-10 | Spec merged, with a table of every key and who can read it |
| [S-02](https://github.com/radumarias/robsidian/issues/131) | Independent review of the sharing spec. Fable answers each finding | Opus | xhigh | - | S-01 | Findings file merged; every finding is closed, or accepted by the owner |
| [S-03](https://github.com/radumarias/robsidian/issues/132) | Shared-note Durable Objects: one object per shared note, membership checks on signed grants, presence and cursors as encrypted awareness messages | Opus | xhigh | advise | S-02 | The object passes the spec's state-machine tests; it holds only ciphertext |
| [S-04](https://github.com/radumarias/robsidian/issues/133) | Sharing in the core: create, accept, list and revoke grants, key rotation on removal | Opus | xhigh | advise | S-03 | A removed member cannot read edits made after the removal |
| [S-05](https://github.com/radumarias/robsidian/issues/134) | Sharing screens, cursors and presence in the editor | Sonnet | medium | - | S-04 | Two accounts edit one note and see each other's cursors |
| [S-06](https://github.com/radumarias/robsidian/issues/135) | Web Clipper browser extension with WXT: clip a page or selection to Markdown, encrypted on the device before upload, marked untrusted for the agent | Sonnet | high | - | P4-17, P3-08a | A clipped page arrives in the vault; the server stores only ciphertext |
| [S-07](https://github.com/radumarias/robsidian/issues/136) | Read-only web viewer for a shared note, with the key in the link fragment | Sonnet | medium | advise | S-04 | The viewer shows the note; the request log holds no key |
| [S-08](https://github.com/radumarias/robsidian/issues/137) | Security review of sharing before release | Fable | high | - | S-03 to S-07 | Findings file merged |
| [S-09](https://github.com/radumarias/robsidian/issues/138) | Fix the review findings, then the gate | Opus | xhigh | advise | S-08 | Every finding is fixed, or accepted by the owner; the owner passes the gate |

## Phase 9: iOS (5 to 7 weeks)

Goal: the iOS app in SwiftUI on the same bindings, ported from the Android app.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [I-01](https://github.com/radumarias/robsidian/issues/139) | Swift bindings from `core-ffi`, an XCFramework built in CI. Also the substep breakdown for this phase | Opus | high | - | A-10 | A unit test opens the fixture vault through the bindings |
| [I-02](https://github.com/radumarias/robsidian/issues/140) | SwiftUI shell, ported screen by screen from the Compose app | Sonnet | high | - | I-01 | Each screen shows the same data as the Android app for the fixture vault |
| [I-03](https://github.com/radumarias/robsidian/issues/141) | Editor in WKWebView with the shared bundle and bridge | Sonnet | medium | - | I-01 | An edit in the web view reaches the file |
| [I-04](https://github.com/radumarias/robsidian/issues/142) | Local models on iOS: llama.cpp with Metal, memory limits, the device check | Opus | high | - | I-01 | The P0-S7 eval runs on two reference iPhones; weak devices keep AI off |
| [I-05](https://github.com/radumarias/robsidian/issues/143) | Files, sync and unlock on iOS: app container and the Files provider, the P4 engine, passkey unlock, background sync within platform limits | Opus | high | advise | I-01 | iPhone, web and desktop converge on the fixture vault |
| [I-06](https://github.com/radumarias/robsidian/issues/144) | Share extension and quick capture | Sonnet | medium | - | I-02 | A shared link lands in the chosen note |
| [I-07](https://github.com/radumarias/robsidian/issues/145) | Release build for TestFlight | Sonnet | medium | - | I-05; owner: Apple developer account and certificates | An archive builds in CI |
| [I-08](https://github.com/radumarias/robsidian/issues/146) | Gate | Opus | high | - | all of 9 | The owner passes the gate |
