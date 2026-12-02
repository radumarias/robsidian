// @vitest-environment node
// WebCrypto from Node: the same HKDF and AES-GCM the browser runs.
import { describe, expect, it } from "vitest";
import { fromBase64Url, parseRecord, serializeRecord, toBase64Url, type LockRecord } from "./format.ts";
import {
  create,
  createLockStore,
  InvalidPhraseError,
  LockDataError,
  LockWriteError,
  passkeysOffered,
  PasskeyCheckError,
  unlockWithPhrase,
  unlockWithPrfOutput,
  WrongSecretError,
  type PasskeySecret,
} from "./index.ts";
import { normalisePhrase, phraseEntropy } from "./phrase.ts";
import { passkeyLabel } from "./webauthn.ts";

const seq = (len: number, start: number) => new Uint8Array(Array.from({ length: len }, (_, i) => (start + i) & 0xff));
const random = (n: number) => globalThis.crypto.getRandomValues(new Uint8Array(n));

function fakePasskey(prf = random(32)): PasskeySecret {
  return { rpId: "localhost", credentialId: random(16), prfSalt: random(32), prfOutput: prf, checkOutput: new Uint8Array(prf) };
}

/** Feeds `create` the fixed vault key, phrase entropy and IVs of the known-answer vector. */
function katRandom() {
  const queue = [seq(32, 0x40), seq(32, 0x80), seq(12, 0x10), seq(12, 0x20)];
  return (n: number) => {
    const next = queue.shift();
    if (!next || next.length !== n) throw new Error(`unexpected random(${n})`);
    return next;
  };
}

const KAT = {
  vaultId: "kat-vault",
  prf: seq(32, 0x01),
  credentialId: seq(16, 0xc0),
  prfSalt: seq(32, 0xe0),
  // Computed independently with node:crypto (hkdfSync, aes-256-gcm) from the parameters in
  // docs/design/temp-lock.md; pinned so the version 1 format cannot drift.
  passkeyCt: "jFsaL4tCYz6VEtXUSav9yKjRXWmOEDKCPKJSLpgwGvLaeSychmxCNFwIOlCxkJIP",
  phraseCt: "_KWP3tp7L1D083DlUkd0GRHXCB_Ot8bclPMPRpEqdpDpKnlyyjry7T-ZlTsQKWLe",
  phrase:
    "letter army path animal flash duck captain course merit good glove busy animal sing exact naive notable rubber chapter cry right excite kidney utility",
};

async function katCreate() {
  const passkey: PasskeySecret = { rpId: "localhost", credentialId: KAT.credentialId, prfSalt: KAT.prfSalt, prfOutput: KAT.prf, checkOutput: new Uint8Array(KAT.prf) };
  return create(KAT.vaultId, passkey, katRandom());
}

describe("the temporary lock", () => {
  it("unwraps the same vault key, byte for byte, with the passkey and with the phrase", async () => {
    const prf = random(32);
    const { record, vaultKey, phrase } = await create("v1", fakePasskey(prf));
    expect(phrase).toHaveLength(24);
    const created = vaultKey.bytes;
    expect(created).toHaveLength(32);
    const byPasskey = await unlockWithPrfOutput("v1", record, prf);
    const byPhrase = await unlockWithPhrase("v1", record, phrase.join(" "));
    expect(byPasskey.bytes).toEqual(created);
    expect(byPhrase.bytes).toEqual(created);
    expect(await byPasskey.fingerprint()).toBe(await vaultKey.fingerprint());
    expect(await byPhrase.fingerprint()).toBe(await vaultKey.fingerprint());
  });

  it("matches the known-answer vector of the version 1 format", async () => {
    const { record, vaultKey, phrase } = await katCreate();
    expect(toBase64Url(record.passkey.ct)).toBe(KAT.passkeyCt);
    expect(toBase64Url(record.phrase.ct)).toBe(KAT.phraseCt);
    expect(phrase.join(" ")).toBe(KAT.phrase);
    expect(vaultKey.bytes).toEqual(seq(32, 0x40));
    expect(serializeRecord(record)).toBe(
      JSON.stringify({
        version: 1,
        rpId: "localhost",
        credentialId: toBase64Url(KAT.credentialId),
        prfSalt: toBase64Url(KAT.prfSalt),
        passkey: { iv: toBase64Url(seq(12, 0x10)), ct: KAT.passkeyCt },
        phrase: { iv: toBase64Url(seq(12, 0x20)), ct: KAT.phraseCt },
      }),
    );
    // And back: the pinned record unlocks with the pinned secrets.
    const parsed = parseRecord(serializeRecord(record));
    expect((await unlockWithPrfOutput(KAT.vaultId, parsed, new Uint8Array(KAT.prf))).bytes).toEqual(seq(32, 0x40));
    expect((await unlockWithPhrase(KAT.vaultId, parsed, KAT.phrase)).bytes).toEqual(seq(32, 0x40));
  });

  it("stores no key, phrase word or PRF output", async () => {
    const prf = random(32);
    const { record, vaultKey, phrase } = await create("v1", fakePasskey(prf));
    const text = serializeRecord(record);
    expect(Object.keys(JSON.parse(text)).sort()).toEqual(["credentialId", "passkey", "phrase", "prfSalt", "rpId", "version"]);
    expect(text).not.toContain(toBase64Url(vaultKey.bytes));
    expect(text).not.toContain(toBase64Url(prf));
    expect(text).not.toContain(toBase64Url(phraseEntropy(phrase.join(" "))));
    expect(text).not.toContain(" ");
  });

  it("refuses a wrong passkey output, a wrong phrase and another vault's id", async () => {
    const { record, phrase } = await create("v1", fakePasskey());
    await expect(unlockWithPrfOutput("v1", record, random(32))).rejects.toBeInstanceOf(WrongSecretError);
    // A valid phrase, but another vault's.
    const other = await create("v2", fakePasskey());
    await expect(unlockWithPhrase("v1", record, other.phrase.join(" "))).rejects.toBeInstanceOf(WrongSecretError);
    // The right phrase under another vault id: the AAD does not match.
    await expect(unlockWithPhrase("v2", record, phrase.join(" "))).rejects.toBeInstanceOf(WrongSecretError);
  });

  it("tells an invalid phrase from a wrong one", async () => {
    const { record } = await katCreate();
    const words = KAT.phrase.split(" ");
    const swapped = [...words];
    [swapped[0], swapped[1]] = [swapped[1]!, swapped[0]!]; // checksum fails for this vector
    const misspelt = [...words];
    misspelt[3] = "animall";
    for (const bad of [swapped.join(" "), misspelt.join(" "), words.slice(0, 23).join(" "), "", "abandon ".repeat(11) + "about"]) {
      await expect(unlockWithPhrase(KAT.vaultId, record, bad), bad).rejects.toBeInstanceOf(InvalidPhraseError);
    }
  });

  it("reads the phrase in any case, with extra spaces, tabs and newlines", async () => {
    const { record } = await katCreate();
    const words = KAT.phrase.split(" ");
    const messy = `  ${words.slice(0, 8).join("  ").toUpperCase()}\n${words.slice(8, 16).join("\t")}\r\n\n${words.slice(16).map((w, i) => (i % 2 ? w : w[0]!.toUpperCase() + w.slice(1))).join(" ")}  \n`;
    expect(normalisePhrase(messy)).toBe(KAT.phrase);
    expect((await unlockWithPhrase(KAT.vaultId, record, messy)).bytes).toEqual(seq(32, 0x40));
  });

  it("saves nothing when the passkey's second output differs", async () => {
    const passkey = { ...fakePasskey(), checkOutput: random(32) };
    await expect(create("v1", passkey)).rejects.toBeInstanceOf(PasskeyCheckError);
  });

  it("treats a record of another version or with wrong lengths as damaged", async () => {
    const { record } = await katCreate();
    const good = JSON.parse(serializeRecord(record)) as Record<string, unknown>;
    const variants: Record<string, unknown>[] = [
      { ...good, version: 2 },
      { ...good, version: "1" },
      { ...good, rpId: "" },
      { ...good, prfSalt: toBase64Url(seq(31, 0)) },
      { ...good, credentialId: "" },
      { ...good, passkey: { iv: toBase64Url(seq(11, 0)), ct: KAT.passkeyCt } },
      { ...good, phrase: { iv: toBase64Url(seq(12, 0)), ct: toBase64Url(seq(47, 0)) } },
      { ...good, phrase: { iv: toBase64Url(seq(12, 0)), ct: "not base64!" } },
      { ...good, passkey: undefined },
    ];
    for (const v of variants) expect(() => parseRecord(JSON.stringify(v)), JSON.stringify(v)).toThrow(LockDataError);
    expect(() => parseRecord("{")).toThrow(LockDataError);
    // base64url of a length no bytes give (1 mod 4) is damaged too, not an atob crash.
    expect(() => fromBase64Url("abcde")).toThrow(LockDataError);
    expect(() => parseRecord(JSON.stringify({ ...good, prfSalt: "A" }))).toThrow(LockDataError);
    expect(fromBase64Url(toBase64Url(seq(31, 1)))).toEqual(seq(31, 1));
    expect(fromBase64Url(toBase64Url(seq(32, 1)))).toEqual(seq(32, 1));
    expect(() => parseRecord("null")).toThrow(LockDataError);
  });

  it("keeps the record in a store that reports read and write failures", async () => {
    const { record } = await katCreate();
    const map = new Map<string, string>();
    const raw = { getItem: (k: string) => map.get(k) ?? null, setItem: (k: string, v: string) => void map.set(k, v), removeItem: (k: string) => void map.delete(k), keys: () => [...map.keys()] };
    const store = createLockStore(() => raw);
    expect(store.read("v1")).toBeNull();
    store.write("v1", record);
    expect(map.has("robsidian.lock.v1")).toBe(true);
    expect(serializeRecord(store.read("v1") as LockRecord)).toBe(serializeRecord(record));
    map.set("robsidian.shell.v1", "{}");
    expect(store.ids()).toEqual(["v1"]);
    map.set("robsidian.lock.v1", "{damaged");
    expect(() => store.read("v1")).toThrow(LockDataError);
    store.remove("v1");
    expect(store.read("v1")).toBeNull();

    const throwing = createLockStore(() => ({
      getItem: () => {
        throw new Error("SecurityError");
      },
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
      removeItem: () => {
        throw new Error("SecurityError");
      },
      keys: () => {
        throw new Error("SecurityError");
      },
    }));
    expect(() => throwing.ids()).toThrow();
    expect(() => throwing.read("v1")).toThrow(LockDataError);
    expect(() => throwing.write("v1", record)).toThrow(LockWriteError);
    expect(() => throwing.remove("v1")).not.toThrow();
    // A write that silently does not land.
    const dropping = createLockStore(() => ({ ...raw, setItem: () => {} }));
    expect(() => dropping.write("v9", record)).toThrow(LockWriteError);
    // A write that lands mangled is taken out again.
    const mangling = createLockStore(() => ({ ...raw, setItem: (k: string, v: string) => void map.set(k, v.slice(0, 20)) }));
    expect(() => mangling.write("v8", record)).toThrow(LockWriteError);
    expect(map.has("robsidian.lock.v8")).toBe(false);
  });

  it("offers passkeys on the production host and locally, not on previews", () => {
    expect(passkeysOffered("robsidian-web.42dev.workers.dev")).toBe(true);
    expect(passkeysOffered("localhost")).toBe(true);
    expect(passkeysOffered("127.0.0.1")).toBe(false);
    expect(passkeysOffered("pr-12-robsidian-web.42dev.workers.dev")).toBe(false);
  });

  it("labels a passkey by date and time, not by the vault's name", () => {
    expect(passkeyLabel(new Date(2026, 11, 2, 9, 5))).toBe("Robsidian vault (created 2026-12-02 09:05)");
  });

  it("tells keys apart by fingerprint and wipes a key", async () => {
    const a = await create("v1", fakePasskey());
    const b = await create("v1", fakePasskey());
    expect(await a.vaultKey.fingerprint()).not.toBe(await b.vaultKey.fingerprint());
    expect(await a.vaultKey.fingerprint()).toMatch(/^[0-9a-f]{32}$/);
    a.vaultKey.wipe();
    expect(a.vaultKey.bytes).toEqual(new Uint8Array(32));
  });
});
