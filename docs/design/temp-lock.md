# Temporary passkey lock for the web app (P1-18)

Row: P1-18 ([#209](https://github.com/radumarias/robsidian/issues/209)). Status: built.

A stopgap the owner asked for on 2026-12-02. A vault in the web app can be locked behind a
passkey, with a 24-word recovery phrase as the second way in. It lives in the browser only.
P4-05a ([#76](https://github.com/radumarias/robsidian/issues/76)) and P4-05b
([#77](https://github.com/radumarias/robsidian/issues/77)) replace the inside of it with the
key hierarchy of P4-01 (rencfs, X-Wing). The screens and the passkey stay.

**This lock is an access gate, not encryption.** The notes stay plaintext in the browser's
private storage (OPFS) until Phase 4. The lock decides whether the app shows a vault, nothing
more. The setup screens, the lock screen and the "Protect with a passkey" option say so.

This is an owner-approved exception to the fixed decision that key wrapping is X-Wing: the
vault key here is wrapped with AES-GCM from WebCrypto. No primitive is written by hand. Every
operation is a WebCrypto call or `@scure/bip39` (2.4.0, pinned exactly).

## Threat model

It protects against:

- Someone who uses the same browser profile (a shared or unattended computer) and opens
  Robsidian through its UI. The app shows no file tree, note, search result, palette, quick
  switcher or export of a locked vault until the passkey (with user verification) or the
  recovery phrase is given.
- A copy of the lock record alone. It holds only wrapped keys and public WebAuthn data.
  Without the authenticator's PRF secret or the phrase it unwraps nothing.

It does not protect against:

- Anyone who can read the browser profile: DevTools on the origin, a browser extension with
  access to the site, malware, a copy of the disk. The notes are plaintext in OPFS.
- Anyone who can write to the profile. One `localStorage.removeItem` of the lock record opens
  the vault without a lock, because nothing is encrypted yet. (The other side of this: a user
  who loses both the passkey and the phrase loses no notes today. From Phase 4 they would.)
- Code served from the origin (a compromised deploy or a cross-site scripting bug) that reads
  the phrase as it is typed, or the vault key while unlocked.
- The `?e2e` test hooks. `__robsidianCore` hands the core client to the page's console, and
  with it `openVault` of a locked vault. That is inside the DevTools non-goal above.
- Deleting a vault. The picker still deletes a locked vault after its confirmation; the lock
  is about reading.

What the page shows or keeps in plaintext while a vault is locked:

- The vault's name, on the lock screen and in the picker.
- Older `localStorage` keys that are not per vault and hold note paths and titles:
  `robsidian.switcher.recent.v1` (recent notes of the quick switcher), `robsidian.shell.v1`
  (layout: open tabs and expanded folders), `robsidian.vault.bookmarks.json` (bookmarks) and
  `robsidian.projects.v1` (projects). They stay in storage until Phase 4 moves this state into
  the encrypted vault. What the UI does with them:
  - Tabs: whenever a vault opens to the lock screen, "Lock vault" runs, or the sample vault
    starts while some vault is locked, every vault note tab is closed (single files from disk
    stay). So a tab restored from an earlier unlocked session is never mounted in the sample
    or another vault, and it leaves `robsidian.shell.v1`.
  - Bookmarks and projects: one list each for the whole browser, so they can hold a locked
    vault's paths. While any vault in this browser has a lock that this tab has not unlocked
    (or the lock data cannot be listed), the Bookmarks and Projects panels show "Hidden while a
    locked vault is not unlocked in this tab" instead of their contents, in every vault and in
    the sample. The star on a note of the vault on screen still shows whether that path is
    bookmarked, and an active project still filters the tree; neither shows another vault's
    paths.
  - Recent notes of the quick switcher only rank notes of the vault on screen; they are never
    listed by themselves. Expanded folders only apply to folders of the vault on screen.

## What is stored

One JSON record per locked vault, in `localStorage` under `robsidian.lock.<vaultId>`. It is
read and written through its own accessor (`src/lock/store.ts`), not through the shell's
`KeyValueStorage`, which swallows errors:

- A read that throws, a record that does not parse, an unknown `version`, or any field of the
  wrong type or length keeps the vault **locked** with "The lock data of this vault cannot be
  read", never "no lock". For the record, failing closed covers damaged and unreadable records only.
- A **missing** record means the vault has no lock, and it opens. That is by design (vaults
  without a lock keep working unchanged), and it is why deleting the record removes the lock.
- Setup writes the record, reads it back and compares the text before it reports success. A
  failed or different write is shown, and the vault does not open as locked.
- Deleting a vault removes its record.
- **Known limit, a regression for some browsers:** where `localStorage` itself cannot be read
  (site data blocked by the user or a policy, some embedded contexts), every vault is now shown
  as locked with "cannot be read", and none can be unlocked, because the lock state cannot be
  told from "no lock". Before this row such vaults opened. The fix, once Phase 4 keeps lock data
  inside the vault, is to read it from there.

```json
{
  "version": 1,
  "rpId": "robsidian-web.42dev.workers.dev",
  "credentialId": "<base64url, 1 to 1023 bytes>",
  "prfSalt": "<base64url, 32 bytes>",
  "passkey": { "iv": "<base64url, 12 bytes>", "ct": "<base64url, 48 bytes>" },
  "phrase": { "iv": "<base64url, 12 bytes>", "ct": "<base64url, 48 bytes>" }
}
```

Parsing checks `version === 1`, a non-empty `rpId`, 12-byte IVs, 48-byte ciphertexts (32-byte
key plus 16-byte tag) and a 32-byte salt. Anything else is damaged.

Never stored, anywhere: the vault key, the phrase, the PRF output, the derived wrapping keys.
The unlocked vault key is held in memory by the tab, keyed by vault id, and wiped (best effort)
on "Lock vault", on closing the vault and on reload. A reload therefore locks the vault again.
Nothing of it goes to `sessionStorage`.

## Keys and derivation

All parameters below are fixed for version 1. Strings are UTF-8. `vaultId` is the core's id of
the vault. **The vault id is immutable**: it is part of the AAD, so a vault whose id changed
could no longer be unlocked by either path.

| Item | Value |
|---|---|
| Vault key `VK` | 32 bytes from `crypto.getRandomValues` |
| Recovery phrase | `entropyToMnemonic(32 random bytes, english)` from `@scure/bip39`: 24 words |
| PRF salt | 32 bytes from `crypto.getRandomValues`, per vault, stored in the record |
| HKDF | WebCrypto `HKDF`, hash `SHA-256` |
| HKDF salt (both paths) | `robsidian/temp-lock/v1` |
| HKDF info, passkey | `robsidian/temp-lock/v1/wrap/passkey` |
| HKDF info, phrase | `robsidian/temp-lock/v1/wrap/phrase` |
| Wrapping key | `deriveKey` to `AES-GCM`, length 256, not extractable, usages `encrypt`/`decrypt` |
| Wrap | `AES-GCM`, a fresh random 12-byte IV per wrap, 128-bit tag, `ct` = 32 + 16 bytes |
| AAD, passkey | `robsidian/temp-lock/v1/<vaultId>/passkey` |
| AAD, phrase | `robsidian/temp-lock/v1/<vaultId>/phrase` |

The chain for each path:

```
passkey:  PRF(credential, prfSalt) = exactly 32 bytes  --HKDF(salt, info passkey)-->  KEK_p
phrase:   mnemonicToEntropy(normalised words, english) = 32 bytes  --HKDF(salt, info phrase)-->  KEK_r
record.passkey = AES-GCM(KEK_p, iv_p, VK, aad passkey)
record.phrase  = AES-GCM(KEK_r, iv_r, VK, aad phrase)
```

The AAD binds each wrapped key to its vault and its path, so a record copied to another vault
id does not unlock it. A failed AES-GCM tag check is the only signal of a wrong passkey or
phrase; there is no separate check value.

A known-answer vector in `src/lock/lock.test.ts` (fixed PRF output, phrase entropy, vault key,
IVs and vault id) pins the version 1 ciphertexts and the serialized record. Its expected values
were computed independently with Node's `crypto` (`hkdfSync`, `aes-256-gcm`).

**Entropy, not the BIP39 seed.** The phrase goes in as its 256 bits of entropy
(`mnemonicToEntropy`), not as the PBKDF2-HMAC-SHA512 seed (`mnemonicToSeed`). The entropy is
already 256 uniformly random bits, so 2048 rounds of PBKDF2 add no strength against guessing,
only delay. `mnemonicToEntropy` checks the word list and the checksum, so a typo gets its own
message before any key is tried. The seed is a wallet convention with an optional passphrase
that this lock does not have.

**Normalising the phrase.** `@scure/bip39` applies NFKD and then splits on single spaces only:
it does not trim, lower-case or collapse whitespace, and two spaces make an empty word (read
from its source, 2.4.0). It also accepts 12 to 21 words. So the app normalises first (NFKD,
lower case, any run of whitespace including newlines and tabs as one space, trimmed), requires
exactly 24 words, and names the first word not on the list. An invalid phrase (count, spelling,
checksum) and a valid phrase that does not unwrap get different messages.

### WebAuthn

Registration (`navigator.credentials.create`):

| Field | Value |
|---|---|
| `rp` | `{ id: location.hostname, name: "Robsidian" }` |
| `user.id` | 16 random bytes (a new user handle per vault, not stored) |
| `user.name`, `user.displayName` | `Robsidian vault (created YYYY-MM-DD HH:MM)` |
| `challenge` | 32 random bytes |
| `pubKeyCredParams` | Ed25519 (-8), ES256 (-7), RS256 (-257) |
| `authenticatorSelection` | `residentKey: "preferred"`, `userVerification: "required"` |
| `attestation` | `"none"` |
| `extensions` | `{ prf: { eval: { first: prfSalt } } }` |

The vault's name is not put in `user.name`: synced passkeys send it to the passkey provider
(Google Password Manager, iCloud Keychain), and the name of a vault is the user's text. The
date and time tell passkeys for several vaults apart.

If the registration's extension results say neither `prf.enabled === true` nor give a result,
setup stops: "This browser or passkey does not support the PRF extension". After registration,
setup **always** asks the passkey once more with `navigator.credentials.get` and requires an
output of exactly 32 bytes. The vault key is wrapped with the registration's PRF output when
there was one (Chrome and `hmac-secret-mc` authenticators give it), else with the `get` output,
and the `get` output must unwrap `record.passkey` before anything is saved. A failed check
stops setup with "The passkey gave a different secret when asked again"; the passkey just made
is then left orphaned in the authenticator, where the user can delete it.

Unlock (`navigator.credentials.get`): `rpId` from the record, `allowCredentials` with the stored
credential id, `userVerification: "required"`, a random challenge, and
`extensions: { prf: { eval: { first: prfSalt } } }`.

- User verification is required on every call. CTAP2 `hmac-secret` gives a different secret
  with and without user verification, so the setting must not change between setup and unlock.
- The assertion's signature is not checked: there is no server and no stored public key.
  What unlocks is the PRF output, which only the authenticator can compute. The challenge is
  random only because WebAuthn requires one.
- The rp id is stored in the record. If it is not the current hostname, the lock screen says
  "This passkey belongs to <rpId>. Use the recovery phrase here." and offers only the phrase.

**Where passkeys are offered.** A passkey works only at the hostname it was made for, and
P4-05a can keep it only at the same one. So "Protect with a passkey" is shown only on the
hostnames in `PASSKEY_HOSTS` (`src/lock/index.ts`, one constant): `localhost` and the
production host `robsidian-web.42dev.workers.dev`. Preview hosts of pull requests
(`pr-<n>-robsidian-web…`) and any other host get a one-line note instead ("offered on the main
site only: a passkey works only on the web address it was made on"). `127.0.0.1` is not in the
list because WebAuthn refuses an IP address as an rp id; local runs use `localhost`.

## The lock module

Everything above lives in `apps/web/src/lock/`, behind a narrow interface that Phase 4 can swap:

```ts
registerPasskey(label?: string): Promise<PasskeySecret>    // PrfUnsupportedError, PasskeyCancelledError
create(vaultId: string, passkey: PasskeySecret): Promise<{ record: LockRecord; vaultKey: VaultKey; phrase: string[] }>
                                                           // PasskeyCheckError
unlockWithPasskey(vaultId: string, record: LockRecord): Promise<VaultKey>
                                                           // WrongSecretError, PasskeyCancelledError, RpMismatchError
unlockWithPhrase(vaultId: string, record: LockRecord, words: string): Promise<VaultKey>
                                                           // InvalidPhraseError, WrongSecretError
createLockStore(): LockStore                               // read (LockDataError), write (LockWriteError), remove
```

| File | Holds |
|---|---|
| `format.ts` | The record type, base64url, serialize, parse with every length check |
| `crypto.ts` | HKDF, wrap, unwrap, `VaultKey` (in memory, `wipe()`, `fingerprint()`) |
| `phrase.ts` | The phrase from entropy, normalising, `phraseEntropy` |
| `webauthn.ts` | The two `navigator.credentials` calls, the PRF checks, the passkey label |
| `store.ts` | The record in `localStorage`, errors not swallowed, write read back |
| `index.ts` | The interface above, `PASSKEY_HOSTS`, the "not encryption" sentence |

Nothing in this row encrypts with `VaultKey`; it proves the unlock and is what Phase 4
migrates from.

**Test hook.** With `?e2e` in the URL (the existing hook in `main.tsx`), the page exposes
`__robsidianLockFingerprint()`: the first 16 bytes of
`SHA-256("robsidian/temp-lock/v1/fingerprint" || VK)` of the open, unlocked vault, in hex, and
`null` while no unlocked vault is open (locked, picker, unprotected vault). It never reads the
lock record. It must be removed or reviewed again in P4-05a, once the key encrypts something.

## The flow in the UI

The vault session (`src/vault/session.ts`) has two more phases:

- `locked { vaultId, name, record, problem? }`. The core's `openVault` is not called until the
  vault is unlocked, so no tree, note, search index or link data reaches the page.
- `protecting { vaultId, name }`: the setup screens after a protected vault is created.

In both, `App` renders the lock screens instead of the shell. The shell, the file tree, the
editors, the command palette, the quick switcher and the window hotkey listener are not mounted,
so their hotkeys do nothing.

**Create.** The "Create your first vault" / "New vault" form has a checkbox "Protect with a
passkey", on by default (the owner asked on 2026-12-02 that the first visit leads straight to
adding a passkey), on the hosts above only. Unticking it creates an unprotected vault exactly as
before. With it on:

1. The core creates the vault. The phase becomes `protecting`; the vault is not opened yet.
2. "Protect with a passkey": the not-encryption line, "Create passkey" and "Continue without
   a lock". It runs `registerPasskey` and `create`. If the browser or the authenticator has no
   PRF support, the prompt is cancelled, or the check fails, the screen says which and offers
   "Try again" and "Continue without a lock".
3. "Your recovery phrase": the 24 words, numbered, shown once. A checkbox "I saved it" enables
   "Continue".
4. "Check your recovery phrase": three random distinct positions ("Word 4", "Word 11", "Word
   19"). Wrong words are named; "Show the phrase again" goes back. Correct words write the
   record (read back and compared), keep the key in memory and open the vault.

The record is stored only at step 4, so a vault never has a lock without a confirmed way back
in. If the tab closes before that, the vault stays unprotected and the passkey is orphaned.

**Open.** `open(vaultId)` (the picker, and the last vault at start) reads the record. With a
record (or unreadable lock data) and no key in this tab, the phase becomes `locked`. The picker
marks such vaults "Locked".

**Lock screen.** "“<name>” is locked", the not-encryption line, and:

- "Unlock with passkey": `unlockWithPasskey`, then open. Disabled, with the message above, when
  the record's rp id is another host.
- "Use recovery phrase": a text area for the 24 words and "Unlock".
- "Choose another vault": back to the picker.

A failure (cancelled prompt, failed verification, no matching passkey, wrong or invalid phrase)
is shown on the screen and the vault stays locked.

**Automatic passkey prompt.** The first lock screen of a page load (a module flag in
`LockScreens.tsx`) starts "Unlock with passkey" by itself, so Touch ID appears on opening the
page. Only when there is a record, no `problem`, the rp id is this host and WebAuthn exists. It
does not run on a lock screen that "Lock vault" produced (`userLocked` on the locked phase), nor
a second time after a cancel: the flag is spent by the first mount. If the document is not yet
focused and visible it waits for the first `focus` or `visibilitychange`, because browsers
reject `get()` from an unfocused page. While it is open the screen says "Waiting for your
passkey…". A `NotAllowedError` or `AbortError` (cancelled, timed out, failed verification, no
such passkey, or Safari wanting a click) leaves the screen as it is, with no message and both
buttons usable; any other error is shown as before. One `AbortController` guards against a double
prompt (React's dev double mount, or a click on the button while the prompt is open: the click
does nothing). "Use recovery phrase" closes the open prompt.

**Lock vault.** "Vault: Lock vault" in the command palette, shown while a vault this tab
unlocked is open. It closes the vault as "Switch vault" does (open editors flush first; the
tree goes back to the sample, the editors' note source and the link host are reset), closes
the vault's note tabs, clears the search panel's state and any open overlay, wipes the key,
and shows the lock screen. "Switch vault" on such a vault does the same clearing.

It fails closed: every step of closing runs even when an earlier one throws, and closing the
tabs, clearing the page state, wiping the key and showing the lock screen happen in `finally`
blocks; a failure is shown as a notice on the lock screen. An unlock that does not end with the
vault open (another tab has it, the core fails) drops the key again, and a second unlock with
the same key (a double submit) never wipes the key in use.

Not in this row: adding a lock to an existing vault, removing a lock, changing the passkey or
the phrase. Each is a small follow-up if wanted before Phase 4.

## How Phase 4 replaces it

P4-05a and P4-05b keep the screens, the session phases, the "Lock vault" command and the
module interface, and replace `crypto.ts`, `store.ts` and the record:

- **The passkey stays only under these conditions.** The same PRF output comes back only
  through the WebAuthn PRF extension, at the same rp id, with the same credential and the same
  `prfSalt`, with user verification. The client does not pass `prfSalt` to the authenticator
  as is: it sends `SHA-256("WebAuthn PRF" || 0x00 || prfSalt)` to CTAP2 `hmac-secret`. A
  native client (desktop or mobile) that talks to the authenticator itself must reproduce that
  hashing, and must use the same rp id, to get the same secret. A device-bound passkey (a
  security key or a platform authenticator without sync) does not roam: on another device only
  the recovery phrase works.
- **Transports.** `allowCredentials` here carries only the credential id. P4-05a should store
  the credential's `transports` (from `getTransports()` at registration) and pass them, so the
  browser can offer the right authenticator (hybrid, USB, internal) at once. Deferred: version 1
  records do not have them, and Chrome's virtual authenticator does not need them.
- **A new derivation label.** P4-05a must derive its keys from the PRF output with a new HKDF
  `info` label of its own, never use the raw output, and never reuse the version 1 labels.
- **The phrase.** Whether the 24-word phrase carries over is for P4-01 to decide. Its 256 bits
  of entropy can be the input of the new recovery path. P4-01 should weigh that in version 1
  the phrase was shown in, and typed into, a page whose notes were not encrypted and which had
  no protection against the risks listed under "does not protect against"; showing a new
  phrase once may be the better choice.
- **Migration.** On the first unlock after the upgrade, the version 1 record is unwrapped as
  today, the new hierarchy is enrolled from the same secrets, the notes are encrypted at rest
  for the first time, and the version 1 record is deleted. Nothing was encrypted under `VK`, so
  `VK` itself is dropped. The record's `version` field is what tells the two apart.
- The not-encryption lines, the fingerprint hook and the plaintext `localStorage` keys listed
  in the threat model are dealt with then.

## Tests

Unit tests (vitest; `src/lock/lock.test.ts` runs in Node for its WebCrypto):

- `create`, then `unlockWithPrfOutput` (the passkey path without WebAuthn) and
  `unlockWithPhrase`, return keys equal byte for byte to the `vaultKey` from `create`.
- The known-answer vector above: ciphertexts, phrase, serialized record, and unlock from it.
- The stored JSON has exactly the six fields and contains no key, PRF output or phrase entropy.
- A wrong PRF output, a valid phrase of another vault, and the right phrase under another vault
  id fail with `WrongSecretError`. Swapped words (checksum), a misspelt word, 23 words, an empty
  phrase and a valid 12-word phrase fail with `InvalidPhraseError`.
- A phrase in capitals, with extra spaces, tabs and newlines, unlocks.
- A passkey whose second output differs fails with `PasskeyCheckError`.
- Records of another version, with a wrong length of any field, bad base64url (including a
  length of 1 mod 4, which `atob` would otherwise reject with its own error) or a missing field
  do not parse.
- The store: read of a missing, a good and a damaged record; a throwing read gives
  `LockDataError`; a throwing write and a write that does not read back give `LockWriteError`.
- `PASSKEY_HOSTS`, the passkey label, fingerprints and `wipe`.

Session tests (`src/vault/session.test.ts`): a vault with a record opens to `locked` without
`openVault`, and the fingerprint is `null`; unreadable lock data keeps it locked; after unlock
it opens; "Lock vault" closes it, closes its note tabs (a single file from disk stays), calls
`onLock`, wipes the key and goes back to `locked`, and a reopen is locked again; closing wipes
the key and deleting removes the record; a protected create goes to `protecting`; a vault
without a record opens as before and "Lock vault" does nothing there. Also: opening to the lock
screen closes restored note tabs, and `masked` follows locks and unlocks; the sample vault
closes restored tabs only while some vault is locked; lock data that cannot be listed masks;
"Lock vault" still locks, wipes and closes tabs when the tree and `onLock` throw; a repeated
unlock with the same key keeps it; an unlock that lands on "open elsewhere" forgets the key. The palette test runs
"Vault: Lock vault" with the other commands.

End-to-end (`apps/web/e2e/passkey-lock.mjs`, in the `pnpm e2e` chain before `perf-5000`):
Chromium with a CDP virtual authenticator (`WebAuthn.enable`,
`WebAuthn.addVirtualAuthenticator` with `ctap2`, `internal` transport, `hasResidentKey`,
`hasUserVerification`, `isUserVerified`, `hasPrf: true`). It runs against a local
`vite preview` on `http://localhost:4460/`, or against `BASE_URL` (the deployed site; the
script fails if the host does not offer passkeys).

1. Create a protected vault: read the 24 words from the screen, a wrong word in the check is
   refused, then the check passes. Record the key fingerprint before any reload. Write a note.
2. "Vault: Lock vault" from the palette, no reload: the lock screen, no tree or editor, the
   fingerprint is `null`, the note's title and body are not in the page text, and Ctrl+O and
   Ctrl+P open no switcher or palette.
   It also checks that nothing prompts by itself after "Lock vault": the lock screen stays until
   the button is clicked.
3. Reload with the page's `credentials.get()` made to reject like a dismissed prompt (an init
   script wraps it and counts calls; Chromium's virtual authenticator cannot recover once user
   verification has been switched off): still locked, no error shown (the automatic attempt
   failed silently, one `get()` call), both buttons enabled. "Unlock with passkey": the note is back, same
   fingerprint. Bookmark it, then go to `?vault=sample` while unlocked: the restored tab's title
   is not in the page, and the Bookmarks and Projects panels show the hidden notice, not the
   note. Back to the vault, then a reload with a working authenticator: the vault opens with no
   click, same fingerprint, exactly one `get()` call.
4. Reload (dismissed prompt, so the automatic attempt fails silently): a valid phrase of another vault and a misspelt phrase are refused with their
   messages, and the vault stays locked.
5. The captured phrase in capitals over two lines unlocks: same fingerprint.
6. Reload with the authenticator's user verification off (a cancelled prompt): no message from
   the automatic attempt; a click on the button is refused with a message, locked.
7. A fresh virtual authenticator without the vault's credential: same, silent then refused on
   click, locked. Then the
   record is damaged in `localStorage`: after a reload the lock screen says it cannot be read
   and offers neither unlock button; restored, the buttons are back.
8. A second protected vault: a different fingerprint. The picker shows the first as "Locked".

`vault.mjs`, `journey.mjs` and the rest of the chain run unchanged: they use 127.0.0.1, where
passkeys are not offered, so no checkbox is shown.

Not verified: Safari (PRF with iCloud Keychain passkeys from Safari 18), Firefox, Android,
Windows Hello and hardware keys. Chrome's virtual authenticator is the only authenticator the
tests use; the row's "Done when" names Chrome. Whether a run against the deployed site passes
is known only once the row is deployed and the script is run with `BASE_URL` set to it.
