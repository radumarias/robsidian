# Temporary passkey lock for the web app (P1-18)

Row: P1-18 ([#209](https://github.com/radumarias/robsidian/issues/209)). Status: design.

A stopgap the owner asked for on 2026-12-02. A vault in the web app can be locked behind a
passkey, with a 24-word recovery phrase as the second way in. It lives in the browser only.
P4-05a ([#76](https://github.com/radumarias/robsidian/issues/76)) and P4-05b
([#77](https://github.com/radumarias/robsidian/issues/77)) replace the inside of it with the
key hierarchy of P4-01 (rencfs, X-Wing). The screens and the passkey stay.

**Notes are not encrypted at rest by this lock.** They stay plaintext in the browser's
private storage (OPFS) until Phase 4. The lock decides whether the app shows a vault. The
lock screen, the setup screens and this note say so.

This is an owner-approved exception to the fixed decision that key wrapping is X-Wing: the
vault key here is wrapped with AES-GCM from WebCrypto. No primitive is written by hand. Every
operation is a WebCrypto call or `@scure/bip39`.

## Threat model

It protects against:

- Someone who uses the same browser profile (a shared or unattended computer) and opens
  Robsidian. The app shows no file tree, note, search result or export of a locked vault
  until the passkey (with user verification) or the recovery phrase is given.
- A copy of the lock record alone. The stored data holds only wrapped keys. Without the
  authenticator's PRF secret or the phrase it unwraps nothing.

It does not protect against:

- Anyone who can read the browser profile: DevTools on the origin, a browser extension with
  access to the site, malware, a copy of the disk. The notes are plaintext in OPFS.
- Anyone who can write to the profile. Deleting the lock record from `localStorage` opens
  the vault without a lock, because nothing is encrypted yet. (The other side of this: a user
  who loses both the passkey and the phrase loses no notes today. From Phase 4 they would.)
- Code served from the origin (a compromised deploy or a cross-site scripting bug) that reads
  the phrase as it is typed or the vault key while unlocked.
- Deleting a vault. The picker still deletes a locked vault after its confirmation; the lock
  is about reading.

## What is stored

One JSON record per locked vault, in `localStorage` under `robsidian.lock.<vaultId>`, through
the app's `KeyValueStorage` (`src/storage/storage.ts`). The UI already keeps its per-vault
state there, and the record must be readable before the vault is opened. Deleting a vault
removes its record, as it does the other per-vault keys.

```json
{
  "version": 1,
  "credentialId": "<base64url>",
  "prfSalt": "<base64url, 32 bytes>",
  "passkey": { "iv": "<base64url, 12 bytes>", "ct": "<base64url, 48 bytes>" },
  "phrase": { "iv": "<base64url, 12 bytes>", "ct": "<base64url, 48 bytes>" }
}
```

Never stored, anywhere: the vault key, the phrase, the PRF output, the derived wrapping keys.
The unlocked vault key is held in memory by the tab, keyed by vault id, and dropped on "Lock
vault", on closing the vault and on reload. A reload therefore locks the vault again. Nothing
of it goes to `sessionStorage`.

A record with an unknown `version`, or one that does not parse, is not ignored: the vault
stays locked and the lock screen says the lock data is damaged (fail closed in the app).

## Keys and derivation

All parameters below are fixed for version 1. Strings are UTF-8. `vaultId` is the core's id
of the vault.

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
passkey:  PRF(credential, prfSalt) = 32 bytes  --HKDF(salt, info passkey)-->  KEK_p
phrase:   mnemonicToEntropy(words, english) = 32 bytes  --HKDF(salt, info phrase)-->  KEK_r
record.passkey = AES-GCM(KEK_p, iv_p, VK, aad passkey)
record.phrase  = AES-GCM(KEK_r, iv_r, VK, aad phrase)
```

The AAD binds each wrapped key to its vault and its path, so a record copied to another
vault id does not unlock it. A failed AES-GCM tag check is the only signal of a wrong
passkey or phrase; there is no separate check value.

**Entropy, not the BIP39 seed.** The phrase goes in as its 256 bits of entropy
(`mnemonicToEntropy`), not as the PBKDF2-HMAC-SHA512 seed (`mnemonicToSeed`). The entropy is
already 256 uniformly random bits, so 2048 rounds of PBKDF2 add no strength against guessing,
only delay. `mnemonicToEntropy` checks the word list and the checksum, so a typo gets its
own message ("these words are not a valid recovery phrase") before any key is tried. The
seed is a wallet convention with an optional passphrase that this lock does not have.

### WebAuthn

Registration (`navigator.credentials.create`):

| Field | Value |
|---|---|
| `rp` | `{ id: location.hostname, name: "Robsidian" }` |
| `user.id` | 16 random bytes (a new user handle per vault, never stored by us) |
| `user.name`, `user.displayName` | `Robsidian vault (created YYYY-MM-DD)` |
| `challenge` | 32 random bytes |
| `pubKeyCredParams` | Ed25519 (-8), ES256 (-7), RS256 (-257) |
| `authenticatorSelection` | `residentKey: "preferred"`, `userVerification: "required"` |
| `attestation` | `"none"` |
| `extensions` | `{ prf: { eval: { first: prfSalt } } }` |

The vault's name is not put in `user.name`: synced passkeys send it to the passkey provider
(Google Password Manager, iCloud Keychain), and the name of a vault is the user's text. The
date tells passkeys for several vaults apart.

If the extension results say `prf.enabled` is not `true`, the authenticator cannot give a PRF
output and setup stops with that message. If `prf.results.first` came back with the
registration (Chrome and authenticators with `hmac-secret-mc` do this), it is used.
Otherwise setup asks the passkey once more with `navigator.credentials.get` to evaluate it
(a second prompt on some platforms).

Unlock (`navigator.credentials.get`): `rpId: location.hostname`, `allowCredentials` with the
stored credential id, `userVerification: "required"`, a random challenge, and
`extensions: { prf: { eval: { first: prfSalt } } }`.

- User verification is required on both calls. CTAP2 `hmac-secret` gives a different secret
  with and without user verification, so the setting must not change between setup and unlock.
- The assertion's signature is not checked: there is no server and no stored public key.
  What unlocks is the PRF output, which only the authenticator can compute. The challenge is
  random only because WebAuthn requires one.
- The rp id is the page's hostname. A passkey made on the deployed site does not work on a
  preview URL or on another domain; the recovery phrase does. P4-05a must keep the same rp id
  to keep the passkey, so the production hostname should be settled before users lock vaults.

## The lock module

Everything above lives in `apps/web/src/lock/`, behind a narrow interface that Phase 4 can
swap:

```ts
// The secret a passkey gives: what `create` needs from registration.
interface PasskeySecret { credentialId: Uint8Array; prfSalt: Uint8Array; prfOutput: Uint8Array }

registerPasskey(vaultId: string, label: string): Promise<PasskeySecret>  // throws PrfUnsupportedError, CancelledError
create(vaultId: string, passkey: PasskeySecret): Promise<{ record: LockRecord; vaultKey: VaultKey; phrase: string[] }>
unlockWithPasskey(vaultId: string, record: LockRecord): Promise<VaultKey>  // throws WrongSecretError, CancelledError, PrfUnsupportedError
unlockWithPhrase(vaultId: string, record: LockRecord, words: string): Promise<VaultKey>  // throws InvalidPhraseError, WrongSecretError
```

- `crypto.ts`: HKDF, wrap and unwrap, the phrase. It takes the PRF output as bytes, so unit
  tests run it without WebAuthn.
- `webauthn.ts`: the two `navigator.credentials` calls and the PRF checks above.
- `store.ts`: read, write and remove the record through `KeyValueStorage`, and parse it.
- `VaultKey` is an opaque wrapper around the 32 bytes. The session holds it in memory; nothing
  in this row encrypts with it yet. It is zero-filled on lock (best effort in JavaScript).

With `?e2e` in the URL (the existing test hook in `main.tsx`), the page also exposes
`__robsidianLockFingerprint()`: the first 16 bytes of
`SHA-256("robsidian/temp-lock/v1/fingerprint" || VK)` of the unlocked vault, in hex, so an
end-to-end test can check that both paths unwrap the same key without the key leaving the
page. Without the parameter nothing is exposed.

## The flow in the UI

The vault session (`src/vault/session.ts`) gains two phases:

- `locked { vaultId, name, problem? }`: shown instead of the shell. The core's `openVault` is
  not called until the vault is unlocked, so no tree, note, search index or link data reaches
  the page.
- `protecting { vaultId, name }`: the setup screens after a protected vault is created.

**Create.** The "Create your first vault" / "New vault" form gets a checkbox "Protect with a
passkey", off by default (an unprotected vault is created exactly as today). With it on:

1. The core creates the vault. The phase becomes `protecting`; the vault is not opened yet.
2. Screen "Protect with a passkey": a line that notes are not yet encrypted on this device,
   and a button "Create passkey". It runs `registerPasskey`. If the browser or authenticator
   has no PRF support, the screen says so ("This browser or passkey cannot protect a vault")
   and offers "Try again" and "Continue without a lock". Cancelling the prompt offers the same.
3. Screen "Your recovery phrase": the 24 words, numbered, shown once, with "Write these words
   down. They are the only way in if the passkey is lost." and a checkbox "I saved it" that
   enables "Continue".
4. Screen "Check your recovery phrase": three random distinct positions ("Word 4", "Word 11",
   "Word 19") to type in. Wrong words say which ones are wrong; "Show the phrase again" goes
   back. Correct words store the record, keep the key in memory and open the vault.

The record is stored only at step 4, so a vault never has a lock without a confirmed way back
in. If the tab closes before that, the vault stays unprotected (an unused passkey is left in
the authenticator; the user can delete it there).

**Open.** `open(vaultId)` (the picker, and the last vault at start) checks for a record. If
there is one and the tab holds no key for the vault, the phase becomes `locked`. The picker
shows "Locked" next to such a vault.

**Lock screen.** "“<name>” is locked", the line that notes are not yet encrypted on this
device, and:

- "Unlock with passkey": `unlockWithPasskey`, then `open`.
- "Use recovery phrase": a text area for the 24 words and "Unlock". Words are compared as
  `@scure/bip39` normalises them (NFKD, lower case, single spaces); extra whitespace is
  trimmed. An invalid phrase and a valid phrase for another vault get different messages.
- "Choose another vault": back to the picker.

**Lock vault.** A command "Vault: Lock vault" in the command palette, shown while a locked-
protected vault is open. It closes the vault as "Switch vault" does (open editors flush
first), drops the key, and shows the lock screen.

Not in this row: adding a lock to an existing vault, removing a lock, changing the passkey or
the phrase. Each is a small follow-up if wanted before Phase 4.

## How Phase 4 replaces it

P4-05a and P4-05b keep the screens, the session phases, the "Lock vault" command and the
module interface, and replace `crypto.ts` and the record:

- The passkey stays. The same credential id and the same `prfSalt` give the same PRF output,
  which P4-05a feeds into the P4-01 key hierarchy (rencfs and X-Wing) instead of the HKDF and
  AES-GCM above. The rp id must not change in between.
- Whether the 24-word phrase carries over is for P4-01 to decide. Its 256 bits of entropy can
  be the input of the new recovery path; otherwise the user is shown a new phrase once.
- Migration: on the first unlock after the upgrade, the version 1 record is unwrapped as
  today, the new hierarchy is enrolled from the same secrets, the notes are encrypted at rest
  for the first time, and the version 1 record is deleted. Nothing was encrypted under `VK`,
  so `VK` itself is dropped. The record's `version` field is what tells the two apart.
- The "not yet encrypted" lines come out of the UI and this note then.

## Test plan

Unit tests (vitest, `src/lock/lock.test.ts`, WebCrypto from Node):

- `create`, then `unlockWithPasskey` with the same PRF output and `unlockWithPhrase` with the
  phrase, give the same vault key (WebAuthn replaced by a fake that returns fixed PRF bytes).
- A wrong phrase that is a valid BIP39 phrase fails with `WrongSecretError`; a misspelt word
  or a bad checksum fails with `InvalidPhraseError`; a different PRF output fails with
  `WrongSecretError`.
- A record does not unlock under another vault id (AAD).
- The phrase has 24 words from the English list; the stored JSON contains neither the key
  bytes nor any word of the phrase.
- A record with another version or a damaged field does not parse.

Session tests (`src/vault/session.test.ts`): opening a vault with a record and no key goes to
`locked` without calling `openVault`; after unlock it opens; "Lock vault" closes it and goes
back to `locked`; deleting the vault removes its record; vaults without a record open as
before.

End-to-end (`apps/web/e2e/passkey-lock.mjs`, in the `pnpm e2e` chain before `perf-5000`),
Chromium with a CDP virtual authenticator (`WebAuthn.enable`,
`WebAuthn.addVirtualAuthenticator` with `ctap2`, `internal` transport, `hasResidentKey`,
`hasUserVerification`, `isUserVerified`, `hasPrf: true`):

1. Create a vault with "Protect with a passkey", read the 24 words from the screen, pass the
   three-word check, write a note.
2. Reload: the lock screen shows, and no file tree or editor is in the page.
3. "Unlock with passkey": the vault and the note show. Record the key fingerprint.
4. Reload, "Use recovery phrase" with the captured words: the vault opens with the same
   fingerprint.
5. Reload, a valid but different phrase and a misspelt phrase are refused with their
   messages, and the vault stays locked.
6. "Vault: Lock vault" from the command palette shows the lock screen.

`vault.mjs` and `journey.mjs` (and the rest of the chain) run unchanged: the checkbox is off
by default.

Not verified by these tests: Safari (PRF with iCloud Keychain passkeys from Safari 18),
Firefox, Android, Windows Hello and hardware keys. Chrome's virtual authenticator is the
only authenticator in CI. The row's "Done when" names Chrome.
