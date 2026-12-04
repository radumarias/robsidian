import { describe, expect, it } from "vitest";
import { deleteOp, draftOf, initialValue, inputType, listItems, nameError, parseDraft, renameOp, sameValue, setOp, typeOp } from "./propertiesModel.ts";

describe("parseDraft", () => {
  it("reads each type", () => {
    expect(parseDraft("text", "hello")).toEqual({ ok: true, value: "hello" });
    expect(parseDraft("number", "4.5")).toEqual({ ok: true, value: 4.5 });
    expect(parseDraft("checkbox", true)).toEqual({ ok: true, value: true });
    expect(parseDraft("date", "2026-12-01")).toEqual({ ok: true, value: "2026-12-01" });
    expect(parseDraft("datetime", "2026-12-01T09:30")).toEqual({ ok: true, value: "2026-12-01T09:30" });
    expect(parseDraft("list", ["a", " b ", ""])).toEqual({ ok: true, value: ["a", "b"] });
  });

  it("turns an empty input into an empty value", () => {
    expect(parseDraft("text", "")).toEqual({ ok: true, value: null });
    expect(parseDraft("number", "  ")).toEqual({ ok: true, value: null });
    expect(parseDraft("date", "")).toEqual({ ok: true, value: null });
    expect(parseDraft("list", [])).toEqual({ ok: true, value: [] });
  });

  it("refuses what is not of the type, and never edits an object", () => {
    expect(parseDraft("number", "abc").ok).toBe(false);
    expect(parseDraft("number", "Infinity").ok).toBe(false);
    expect(parseDraft("date", "12/01/2026").ok).toBe(false);
    expect(parseDraft("datetime", "2026-12-01").ok).toBe(false);
    expect(parseDraft("object", "x").ok).toBe(false);
  });
});

describe("draftOf and listItems", () => {
  it("shows a value in its input", () => {
    expect(draftOf("number", 3)).toBe("3");
    expect(draftOf("text", null)).toBe("");
    expect(draftOf("checkbox", true)).toBe(true);
    expect(draftOf("datetime", "2026-12-01T09:30:15")).toBe("2026-12-01T09:30");
    expect(listItems(["a", 2, true, null])).toEqual(["a", "2", "true", ""]);
    expect(listItems(null)).toEqual([]);
    expect(listItems("one")).toEqual(["one"]);
  });

  it("picks the input of a type", () => {
    expect(inputType("datetime")).toBe("datetime-local");
    expect(inputType("list")).toBeNull();
    expect(inputType("object")).toBeNull();
  });
});

describe("nameError", () => {
  it("accepts a new name and the name being renamed", () => {
    expect(nameError("status", ["title"])).toBeNull();
    expect(nameError("title", ["title"], "title")).toBeNull();
  });

  it("refuses empty, padded and taken names", () => {
    expect(nameError("  ", [])).not.toBeNull();
    expect(nameError(" a", [])).not.toBeNull();
    expect(nameError("a\nb", [])).not.toBeNull();
    expect(nameError("title", ["title"], "other")).not.toBeNull();
  });
});

describe("operations", () => {
  it("builds the core's operations", () => {
    expect(setOp("a", 1)).toEqual({ type: "set", name: "a", value: 1 });
    expect(renameOp("a", "b")).toEqual({ type: "rename", from: "a", to: "b" });
    expect(deleteOp("a")).toEqual({ type: "delete", name: "a" });
    expect(typeOp("a", "number")).toEqual({ type: "setType", name: "a", kind: "number" });
  });

  it("starts a new property with a value of its type", () => {
    const now = new Date("2026-12-04T10:20:30Z");
    expect(initialValue("date", now)).toBe("2026-12-04");
    expect(initialValue("datetime", now)).toBe("2026-12-04T10:20");
    expect(initialValue("list", now)).toEqual([]);
    expect(initialValue("checkbox", now)).toBe(false);
    expect(initialValue("text", now)).toBeNull();
  });

  it("compares values by content", () => {
    expect(sameValue(["a"], ["a"])).toBe(true);
    expect(sameValue(1, "1")).toBe(false);
  });
});
