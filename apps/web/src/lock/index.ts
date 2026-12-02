// The temporary vault lock of P1-18 (docs/design/temp-lock.md). An access gate, not encryption:
// notes stay unencrypted at rest until Phase 4, whose P4-05a and P4-05b replace the inside of
// this module behind the same interface: `registerPasskey`, `create`, `unlockWithPasskey`,
// `unlockWithPhrase`.
import { LOCK_VERSION, IV_BYTES, KEY_BYTES, type LockRecord } from "./format.ts";
import { randomBytes, unwrap, VaultKey, wrap, WrongSecretError } from "./crypto.ts";
import { phraseEntropy, phraseFromEntropy } from "./phrase.ts";
import { evaluatePrf, type PasskeySecret } from "./webauthn.ts";

export { LockDataError, type LockRecord } from "./format.ts";
export { VaultKey, WrongSecretError } from "./crypto.ts";
export { InvalidPhraseError, PHRASE_WORDS, normalisePhrase } from "./phrase.ts";
export { PasskeyCancelledError, PrfUnsupportedError, RpMismatchError, registerPasskey, passkeyLabel, passkeysSupported, type PasskeySecret } from "./webauthn.ts";
export { createLockStore, LockWriteError, type LockStore } from "./store.ts";

/** Said wherever the lock is set up or asked for. */
export const NOT_ENCRYPTED_NOTE =
  "This lock is an access gate, not encryption: the notes in this vault are still stored unencrypted in this browser. Encryption comes in a later version.";

/**
 * The hostnames that offer "Protect with a passkey". A passkey belongs to one hostname, and
 * Phase 4 keeps it only at the same one, so it is offered on the production site and for local
 * development, not on per-pull-request preview hosts (`pr-<n>-robsidian-web…`), whose passkeys
 * would be useless anywhere else. Not 127.0.0.1: WebAuthn refuses an IP address as the rp id.
 */
export const PASSKEY_HOSTS: readonly string[] = ["localhost", "robsidian-web.42dev.workers.dev"];
export const passkeysOffered = (hostname: string = globalThis.location?.hostname ?? ""): boolean => PASSKEY_HOSTS.includes(hostname);

/** The passkey's two PRF outputs did not agree: nothing is saved. */
export class PasskeyCheckError extends Error {
  override name = "PasskeyCheckError";
}

export interface Created {
  record: LockRecord;
  vaultKey: VaultKey;
  /** Shown once, never stored. */
  phrase: string[];
}

/**
 * A new random vault key, wrapped under the passkey's PRF output and under a new 24-word phrase.
 * Checks that the passkey's second output unwraps it before returning. `random` is for tests;
 * it is called for the vault key, the phrase entropy, then the two IVs.
 */
export async function create(vaultId: string, passkey: PasskeySecret, random: (n: number) => Uint8Array<ArrayBuffer> = randomBytes): Promise<Created> {
  const key = random(KEY_BYTES);
  const entropy = random(KEY_BYTES);
  const record: LockRecord = {
    version: LOCK_VERSION,
    rpId: passkey.rpId,
    credentialId: passkey.credentialId,
    prfSalt: passkey.prfSalt,
    passkey: await wrap(vaultId, "passkey", passkey.prfOutput, key, random(IV_BYTES)),
    phrase: await wrap(vaultId, "phrase", entropy, key, random(IV_BYTES)),
  };
  try {
    await unwrap(vaultId, "passkey", passkey.checkOutput, record.passkey);
  } catch (e) {
    if (e instanceof WrongSecretError)
      throw new PasskeyCheckError("The passkey gave a different secret when asked again, so it cannot protect this vault. Nothing was saved.");
    throw e;
  }
  const phrase = phraseFromEntropy(entropy);
  entropy.fill(0);
  const vaultKey = new VaultKey(key);
  key.fill(0);
  return { record, vaultKey, phrase };
}

/** The vault key from a PRF output, for tests and for `unlockWithPasskey`. */
export async function unlockWithPrfOutput(vaultId: string, record: LockRecord, prfOutput: Uint8Array<ArrayBuffer>): Promise<VaultKey> {
  const key = await unwrap(vaultId, "passkey", prfOutput, record.passkey);
  const vk = new VaultKey(key);
  key.fill(0);
  return vk;
}

/** Asks the record's passkey (with user verification) and unwraps the vault key. */
export async function unlockWithPasskey(vaultId: string, record: LockRecord, signal?: AbortSignal): Promise<VaultKey> {
  const out = await evaluatePrf(record.rpId, record.credentialId, record.prfSalt, signal);
  try {
    return await unlockWithPrfOutput(vaultId, record, out);
  } finally {
    out.fill(0);
  }
}

/** Unwraps the vault key with the typed recovery phrase. Throws `InvalidPhraseError` or `WrongSecretError`. */
export async function unlockWithPhrase(vaultId: string, record: LockRecord, words: string): Promise<VaultKey> {
  const entropy = phraseEntropy(words);
  try {
    const key = await unwrap(vaultId, "phrase", entropy, record.phrase);
    const vk = new VaultKey(key);
    key.fill(0);
    return vk;
  } finally {
    entropy.fill(0);
  }
}
