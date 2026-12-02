// @vitest-environment node
// The genesis golden vector (document-model.md, "Genesis"), checked against `yjs`: the
// editor and the core must make the same first update from the same text, byte for byte.
// The Rust side checks the same file in crates/core/src/model/genesis.rs.
import { describe, expect, it } from "vitest";
import * as Y from "yjs";
import raw from "../../../../crates/core/tests/fixtures/genesis-v1.json?raw";

interface Fixture {
  text: string;
  genesisId: number;
  update: string;
}

const fixture = JSON.parse(raw) as Fixture;

/** The note document's text root (the core's `TEXT_ROOT`). */
const TEXT_ROOT = "markdown";
const GENESIS_DOMAIN = new TextEncoder().encode("robsidian/genesis/v1\0");
/** A session client past 32 bits, as the core's fresh clients are (53 bits). */
const SESSION_CLIENT = 2 ** 53 - 7;

const hex = (bytes: Uint8Array) => Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
const unhex = (s: string) => Uint8Array.from(s.match(/../g) ?? [], (b) => parseInt(b, 16));

/** The first 8 bytes of SHA-256 over the domain and the UTF-8 text, big-endian, shifted
 *  right by 11 to 53 bits. */
async function genesisId(text: string): Promise<number> {
  const body = new TextEncoder().encode(text);
  const input = new Uint8Array(GENESIS_DOMAIN.length + body.length);
  input.set(GENESIS_DOMAIN);
  input.set(body, GENESIS_DOMAIN.length);
  const digest = new DataView(await crypto.subtle.digest("SHA-256", input));
  return Number(digest.getBigUint64(0, false) >> 11n);
}

/** One insert at 0 of `text` by the genesis client, in a fresh document. */
async function genesisUpdate(text: string): Promise<Uint8Array> {
  const doc = new Y.Doc();
  doc.clientID = await genesisId(text);
  doc.getText(TEXT_ROOT).insert(0, text);
  return Y.encodeStateAsUpdate(doc);
}

describe("genesis vector", () => {
  it("derives the genesis client from the text", async () => {
    expect(fixture.text).toBe("# Plan\n- one\n");
    expect(await genesisId(fixture.text)).toBe(fixture.genesisId);
    expect(Number.isSafeInteger(fixture.genesisId)).toBe(true);
  });

  it("makes the same first update as the core", async () => {
    expect(hex(await genesisUpdate(fixture.text))).toBe(fixture.update);
  });

  it("reads the core's update as the text", () => {
    const doc = new Y.Doc();
    Y.applyUpdate(doc, unhex(fixture.update));
    expect(doc.getText(TEXT_ROOT).toString()).toBe(fixture.text);
    // Only the genesis client, with the text's UTF-16 length: the document is at genesis.
    const sv = Y.decodeStateVector(Y.encodeStateVector(doc));
    expect([...sv.entries()]).toEqual([[fixture.genesisId, fixture.text.length]]);
  });

  it("syncs a deletion of genesis characters to a second replica", async () => {
    const a = new Y.Doc();
    Y.applyUpdate(a, unhex(fixture.update));
    const before = Y.encodeStateVector(a);
    a.clientID = SESSION_CLIENT;
    a.getText(TEXT_ROOT).delete(0, 2);
    const update = Y.encodeStateAsUpdate(a, before);
    // A deletion adds no struct: the genesis client's range is in the delete set.
    const decoded = Y.decodeUpdate(update);
    expect(decoded.structs).toEqual([]);
    expect([...decoded.ds.clients.keys()]).toEqual([fixture.genesisId]);
    const b = new Y.Doc();
    Y.applyUpdate(b, unhex(fixture.update));
    Y.applyUpdate(b, update);
    expect(b.getText(TEXT_ROOT).toString()).toBe("Plan\n- one\n");
  });

  it("undoes over the genesis with a 53-bit session client", () => {
    const doc = new Y.Doc();
    Y.applyUpdate(doc, unhex(fixture.update));
    doc.clientID = SESSION_CLIENT;
    const text = doc.getText(TEXT_ROOT);
    const undo = new Y.UndoManager(text);
    text.insert(text.length, "- two\n");
    undo.stopCapturing();
    text.delete(0, 2);
    expect(text.toString()).toBe("Plan\n- one\n- two\n");
    undo.undo();
    expect(text.toString()).toBe("# Plan\n- one\n- two\n");
    undo.undo();
    expect(text.toString()).toBe(fixture.text);
    // The session client's id round-trips through the encoding at full width; its clock
    // counts "- two\n" and the "# " the undo inserted again.
    const sv = Y.decodeStateVector(Y.encodeStateVector(doc));
    expect(sv.get(SESSION_CLIENT)).toBe("- two\n".length + 2);
    const copy = new Y.Doc();
    Y.applyUpdate(copy, Y.encodeStateAsUpdate(doc));
    expect(copy.getText(TEXT_ROOT).toString()).toBe(fixture.text);
  });

  it("merges two devices' genesis of the same text into one", async () => {
    const a = new Y.Doc();
    const b = new Y.Doc();
    Y.applyUpdate(a, await genesisUpdate(fixture.text));
    Y.applyUpdate(b, await genesisUpdate(fixture.text));
    Y.applyUpdate(a, Y.encodeStateAsUpdate(b));
    expect(a.getText(TEXT_ROOT).toString()).toBe(fixture.text);
  });
});
