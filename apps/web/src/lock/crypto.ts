// HKDF-SHA-256 and AES-GCM-256 from WebCrypto, version 1 parameters (docs/design/temp-lock.md,
// "Keys and derivation"). No primitive is implemented here; this only fixes the parameters.
import { KEY_BYTES, type Wrapped } from "./format.ts";

export type WrapPath = "passkey" | "phrase";

const enc = new TextEncoder();
export const HKDF_SALT = "robsidian/temp-lock/v1";
export const HKDF_INFO: Record<WrapPath, string> = {
  passkey: "robsidian/temp-lock/v1/wrap/passkey",
  phrase: "robsidian/temp-lock/v1/wrap/phrase",
};
/** Binds a wrapped key to its vault and its path. The vault id must therefore never change. */
export const wrapAad = (vaultId: string, path: WrapPath): string => `robsidian/temp-lock/v1/${vaultId}/${path}`;
const FINGERPRINT_PREFIX = "robsidian/temp-lock/v1/fingerprint";

/** The passkey or the phrase does not unwrap this vault's key (AES-GCM tag check failed). */
export class WrongSecretError extends Error {
  override name = "WrongSecretError";
}

const subtle = () => globalThis.crypto.subtle;
export const randomBytes = (n: number): Uint8Array<ArrayBuffer> => globalThis.crypto.getRandomValues(new Uint8Array(n));

async function wrappingKey(ikm: Uint8Array<ArrayBuffer>, path: WrapPath): Promise<CryptoKey> {
  if (ikm.length !== KEY_BYTES) throw new RangeError(`the ${path} secret must be ${KEY_BYTES} bytes`);
  const base = await subtle().importKey("raw", ikm, "HKDF", false, ["deriveKey"]);
  return subtle().deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: enc.encode(HKDF_SALT), info: enc.encode(HKDF_INFO[path]) },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
}

export async function wrap(vaultId: string, path: WrapPath, ikm: Uint8Array<ArrayBuffer>, key: Uint8Array<ArrayBuffer>, iv: Uint8Array<ArrayBuffer>): Promise<Wrapped> {
  const k = await wrappingKey(ikm, path);
  const ct = await subtle().encrypt({ name: "AES-GCM", iv, additionalData: enc.encode(wrapAad(vaultId, path)), tagLength: 128 }, k, key);
  return { iv, ct: new Uint8Array(ct) };
}

export async function unwrap(vaultId: string, path: WrapPath, ikm: Uint8Array<ArrayBuffer>, w: Wrapped): Promise<Uint8Array<ArrayBuffer>> {
  const k = await wrappingKey(ikm, path);
  let plain: ArrayBuffer;
  try {
    plain = await subtle().decrypt({ name: "AES-GCM", iv: w.iv, additionalData: enc.encode(wrapAad(vaultId, path)), tagLength: 128 }, k, w.ct);
  } catch {
    throw new WrongSecretError(path === "passkey" ? "This passkey does not unlock this vault." : "This recovery phrase does not unlock this vault.");
  }
  const out = new Uint8Array(plain);
  if (out.length !== KEY_BYTES) throw new WrongSecretError("The unwrapped key has the wrong length.");
  return out;
}

/**
 * The unlocked vault key, held in memory by the tab only. Nothing in P1-18 encrypts with it;
 * it proves the unlock and is what Phase 4 migrates from.
 */
export class VaultKey {
  #bytes: Uint8Array<ArrayBuffer>;
  constructor(bytes: Uint8Array<ArrayBuffer>) {
    this.#bytes = new Uint8Array(bytes);
  }
  /** A copy of the key bytes (tests compare them). */
  get bytes(): Uint8Array<ArrayBuffer> {
    return new Uint8Array(this.#bytes);
  }
  /** First 16 bytes of SHA-256(prefix || key), hex: tells two keys apart without showing either. */
  async fingerprint(): Promise<string> {
    const prefix = enc.encode(FINGERPRINT_PREFIX);
    const data = new Uint8Array(prefix.length + this.#bytes.length);
    data.set(prefix);
    data.set(this.#bytes, prefix.length);
    const digest = new Uint8Array(await subtle().digest("SHA-256", data));
    data.fill(0);
    return [...digest.slice(0, 16)].map((b) => b.toString(16).padStart(2, "0")).join("");
  }
  /** Best effort: JavaScript may have copied the bytes elsewhere. */
  wipe(): void {
    this.#bytes.fill(0);
  }
}
