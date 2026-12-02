// The two WebAuthn calls of the lock: make a passkey, and ask it for its PRF output
// (docs/design/temp-lock.md, "WebAuthn"). The assertion's signature is not checked: there is no
// server, and what unlocks is the PRF output, which only the authenticator can compute.
import { KEY_BYTES, SALT_BYTES } from "./format.ts";
import { randomBytes } from "./crypto.ts";

/** This browser, or this passkey, gives no PRF output. */
export class PrfUnsupportedError extends Error {
  override name = "PrfUnsupportedError";
}
/** The prompt was cancelled, timed out, failed user verification, or found no matching passkey. */
export class PasskeyCancelledError extends Error {
  override name = "PasskeyCancelledError";
}
/** The record's passkey was made for another hostname, so the browser will not use it here. */
export class RpMismatchError extends Error {
  override name = "RpMismatchError";
  constructor(readonly rpId: string) {
    super(`This passkey belongs to ${rpId}. Use the recovery phrase here.`);
  }
}

/** What setup gets from the passkey. The PRF outputs stay in memory and are never stored. */
export interface PasskeySecret {
  rpId: string;
  credentialId: Uint8Array<ArrayBuffer>;
  prfSalt: Uint8Array<ArrayBuffer>;
  /** The output the vault key is wrapped with: from the registration if it gave one, else the check. */
  prfOutput: Uint8Array<ArrayBuffer>;
  /** The output of one `get` right after registration: must unwrap what `prfOutput` wrapped. */
  checkOutput: Uint8Array<ArrayBuffer>;
}

const TIMEOUT_MS = 120_000;

const currentHost = (): string => globalThis.location?.hostname ?? "";

/** WebAuthn exists here (a browser with `PublicKeyCredential`); it does not say a passkey will work. */
export const passkeysSupported = (): boolean => typeof globalThis.PublicKeyCredential !== "undefined" && !!globalThis.navigator?.credentials;

function credentials(): CredentialsContainer {
  if (typeof globalThis.PublicKeyCredential === "undefined" || !globalThis.navigator?.credentials)
    throw new PrfUnsupportedError("This browser does not support passkeys.");
  return globalThis.navigator.credentials;
}

function mapError(e: unknown): Error {
  if (e instanceof PrfUnsupportedError || e instanceof PasskeyCancelledError) return e;
  if (e instanceof DOMException && (e.name === "NotAllowedError" || e.name === "AbortError"))
    return new PasskeyCancelledError("The passkey prompt was cancelled, or this device does not have the vault's passkey.");
  if (e instanceof DOMException && e.name === "NotSupportedError") return new PrfUnsupportedError("This browser cannot make a passkey here.");
  if (e instanceof DOMException && e.name === "SecurityError") return new PrfUnsupportedError(`Passkeys cannot be used at this address (${currentHost()}).`);
  return e instanceof Error ? e : new Error(String(e));
}

const prfFirst = (cred: PublicKeyCredential): Uint8Array<ArrayBuffer> | null => {
  const first = cred.getClientExtensionResults().prf?.results?.first;
  if (!first) return null;
  return new Uint8Array(ArrayBuffer.isView(first) ? first.buffer.slice(first.byteOffset, first.byteOffset + first.byteLength) : first);
};

function exact32(out: Uint8Array<ArrayBuffer> | null): Uint8Array<ArrayBuffer> {
  if (!out) throw new PrfUnsupportedError("This passkey did not return a PRF output, so it cannot protect a vault.");
  if (out.length !== KEY_BYTES) throw new PrfUnsupportedError(`This passkey returned a ${out.length}-byte PRF output; 32 bytes are needed.`);
  return out;
}

/** The PRF output of the credential for `prfSalt`, with user verification. */
export async function evaluatePrf(
  rpId: string,
  credentialId: Uint8Array<ArrayBuffer>,
  prfSalt: Uint8Array<ArrayBuffer>,
  signal?: AbortSignal,
): Promise<Uint8Array<ArrayBuffer>> {
  if (rpId !== currentHost()) throw new RpMismatchError(rpId);
  let cred: PublicKeyCredential | null;
  try {
    cred = (await credentials().get({
      publicKey: {
        challenge: randomBytes(32),
        rpId,
        allowCredentials: [{ type: "public-key", id: credentialId }],
        userVerification: "required",
        timeout: TIMEOUT_MS,
        extensions: { prf: { eval: { first: prfSalt } } },
      },
      signal,
    })) as PublicKeyCredential | null;
  } catch (e) {
    throw mapError(e);
  }
  if (!cred) throw new PasskeyCancelledError("No passkey was chosen.");
  return exact32(prfFirst(cred));
}

const pad = (n: number) => String(n).padStart(2, "0");
/** `Robsidian vault (created YYYY-MM-DD HH:MM)`: never the vault's name, which synced passkeys would upload. */
export function passkeyLabel(now = new Date()): string {
  return `Robsidian vault (created ${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(now.getMinutes())})`;
}

/**
 * Makes a passkey for the current hostname with the PRF extension, then asks it once more
 * (always: some authenticators give the output only on `get`, and the check proves the output
 * is stable before anything is saved).
 */
export async function registerPasskey(label = passkeyLabel()): Promise<PasskeySecret> {
  const rpId = currentHost();
  const prfSalt = randomBytes(SALT_BYTES);
  let cred: PublicKeyCredential | null;
  try {
    cred = (await credentials().create({
      publicKey: {
        rp: { id: rpId, name: "Robsidian" },
        user: { id: randomBytes(16), name: label, displayName: label },
        challenge: randomBytes(32),
        pubKeyCredParams: [
          { type: "public-key", alg: -8 },
          { type: "public-key", alg: -7 },
          { type: "public-key", alg: -257 },
        ],
        authenticatorSelection: { residentKey: "preferred", userVerification: "required" },
        attestation: "none",
        timeout: TIMEOUT_MS,
        extensions: { prf: { eval: { first: prfSalt } } },
      },
    })) as PublicKeyCredential | null;
  } catch (e) {
    throw mapError(e);
  }
  if (!cred) throw new PasskeyCancelledError("No passkey was made.");
  const prf = cred.getClientExtensionResults().prf;
  if (prf?.enabled !== true && !prf?.results?.first)
    throw new PrfUnsupportedError("This browser or passkey does not support the PRF extension, so it cannot protect a vault.");
  const credentialId = new Uint8Array(cred.rawId);
  const atCreate = prfFirst(cred);
  const checkOutput = await evaluatePrf(rpId, credentialId, prfSalt);
  return { rpId, credentialId, prfSalt, prfOutput: atCreate ? exact32(atCreate) : checkOutput, checkOutput };
}
