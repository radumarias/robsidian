import { describe, expect, it } from "vitest";
import { firstLine, insertionIndex, opFor } from "./model.ts";

describe("insertionIndex", () => {
  it("inserts before the upper half of an item and after the lower half", () => {
    expect(insertionIndex(10, 100, 3)).toBe(3);
    expect(insertionIndex(60, 100, 3)).toBe(4);
  });
});

describe("opFor", () => {
  const card = (lane: number, i: number) => ({ kind: "card", lane, card: i }) as const;
  const at = (lane: number, index: number) => ({ kind: "card", lane, index }) as const;

  it("moves a card to another lane at the place it is dropped", () => {
    expect(opFor(card(0, 1), at(2, 0))).toEqual({ type: "moveCard", fromLane: 0, fromCard: 1, toLane: 2, toCard: 0 });
    expect(opFor(card(0, 1), at(2, 5))).toEqual({ type: "moveCard", fromLane: 0, fromCard: 1, toLane: 2, toCard: 5 });
  });

  it("counts a card moved down its own lane without itself", () => {
    // [a, b, c]: dropping a after b is the gap before c (index 2); the place after the move is 1.
    expect(opFor(card(0, 0), at(0, 2))).toEqual({ type: "moveCard", fromLane: 0, fromCard: 0, toLane: 0, toCard: 1 });
    expect(opFor(card(0, 2), at(0, 0))).toEqual({ type: "moveCard", fromLane: 0, fromCard: 2, toLane: 0, toCard: 0 });
  });

  it("makes no operation for a drop where the card already is", () => {
    expect(opFor(card(0, 1), at(0, 1))).toBeNull();
    expect(opFor(card(0, 1), at(0, 2))).toBeNull();
  });

  it("moves a lane to the place after the move", () => {
    expect(opFor({ kind: "lane", lane: 0 }, { kind: "lane", index: 3 })).toEqual({ type: "moveLane", from: 0, to: 2 });
    expect(opFor({ kind: "lane", lane: 2 }, { kind: "lane", index: 0 })).toEqual({ type: "moveLane", from: 2, to: 0 });
    expect(opFor({ kind: "lane", lane: 1 }, { kind: "lane", index: 1 })).toBeNull();
    expect(opFor({ kind: "lane", lane: 1 }, { kind: "lane", index: 2 })).toBeNull();
  });

  it("ignores a card over a lane spot and a lane over a card spot", () => {
    expect(opFor(card(0, 0), { kind: "lane", index: 1 })).toBeNull();
    expect(opFor({ kind: "lane", lane: 0 }, at(1, 0))).toBeNull();
  });
});

describe("firstLine", () => {
  it("is the text up to the first line break", () => {
    expect(firstLine("one\ntwo")).toBe("one");
    expect(firstLine("one")).toBe("one");
  });
});
