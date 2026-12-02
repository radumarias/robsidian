// The stored lock record, version 1 (docs/design/temp-lock.md, "What is stored"). Only wrapped
// keys and public WebAuthn data are here: never the vault key, the phrase or the PRF output.

export const LOCK_VERSION = 1;
export const IV_BYTES = 12;
/** A 32-byte vault key plus the 16-byte AES-GCM tag. */
export const WRAPPED_BYTES = 48;
export const SALT_BYTES = 32;
export const KEY_BYTES = 32;

/** One AES-GCM wrap of the vault key. */
export interface Wrapped {
  iv: Uint8Array<ArrayBuffer>;
  ct: Uint8Array<ArrayBuffer>;
}

export interface LockRecord {
  version: typeof LOCK_VERSION;
  /** The WebAuthn relying party id the passkey was made for: the page's hostname at setup. */
  rpId: string;
  credentialId: Uint8Array<ArrayBuffer>;
  /** The PRF extension's `eval.first` input, random per vault. */
  prfSalt: Uint8Array<ArrayBuffer>;
  /** The vault key wrapped under the key derived from the passkey's PRF output. */
  passkey: Wrapped;
  /** The vault key wrapped under the key derived from the recovery phrase. */
  phrase: Wrapped;
}

/** The lock data could not be read, or is not a version 1 record. The vault stays locked. */
export class LockDataError extends Error {
  override name = "LockDataError";
}

export function toBase64Url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromBase64Url(text: string): Uint8Array<ArrayBuffer> {
  // Unpadded base64url: a length of 1 mod 4 cannot come from any bytes.
  if (!/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) throw new LockDataError("not base64url");
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/") + "==".slice(0, (4 - (text.length % 4)) % 4);
  let s: string;
  try {
    s = atob(b64);
  } catch {
    throw new LockDataError("not base64url");
  }
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

export function serializeRecord(r: LockRecord): string {
  const w = (x: Wrapped) => ({ iv: toBase64Url(x.iv), ct: toBase64Url(x.ct) });
  return JSON.stringify({
    version: r.version,
    rpId: r.rpId,
    credentialId: toBase64Url(r.credentialId),
    prfSalt: toBase64Url(r.prfSalt),
    passkey: w(r.passkey),
    phrase: w(r.phrase),
  });
}

/** Parses and checks every field and length. Anything else is damaged: `LockDataError`. */
export function parseRecord(text: string): LockRecord {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new LockDataError("the lock data is not JSON");
  }
  const o = raw as Record<string, unknown> | null;
  if (!o || typeof o !== "object") throw new LockDataError("the lock data is not an object");
  if (o.version !== LOCK_VERSION) throw new LockDataError(`unknown lock version ${String(o.version)}`);
  const bytes = (v: unknown, field: string, len?: [number, number]): Uint8Array<ArrayBuffer> => {
    if (typeof v !== "string") throw new LockDataError(`${field} is missing`);
    const b = fromBase64Url(v);
    if (len && (b.length < len[0] || b.length > len[1])) throw new LockDataError(`${field} has ${b.length} bytes`);
    return b;
  };
  const wrapped = (v: unknown, field: string): Wrapped => {
    const w = v as Record<string, unknown> | null;
    if (!w || typeof w !== "object") throw new LockDataError(`${field} is missing`);
    return { iv: bytes(w.iv, `${field}.iv`, [IV_BYTES, IV_BYTES]), ct: bytes(w.ct, `${field}.ct`, [WRAPPED_BYTES, WRAPPED_BYTES]) };
  };
  if (typeof o.rpId !== "string" || !o.rpId || o.rpId.length > 253) throw new LockDataError("rpId is missing");
  return {
    version: LOCK_VERSION,
    rpId: o.rpId,
    // WebAuthn credential ids are at most 1023 bytes.
    credentialId: bytes(o.credentialId, "credentialId", [1, 1023]),
    prfSalt: bytes(o.prfSalt, "prfSalt", [SALT_BYTES, SALT_BYTES]),
    passkey: wrapped(o.passkey, "passkey"),
    phrase: wrapped(o.phrase, "phrase"),
  };
}
