/** Pure parts of the board view: where a drop lands and which core operation it makes (row P5-04b). */
import type { KanbanOp } from "../core/protocol.gen.ts";

/** What is being dragged: a card (by lane and place) or a lane. */
export type DragItem = { kind: "card"; lane: number; card: number } | { kind: "lane"; lane: number };

/**
 * Where a drop would insert, as a place in the list before the move: for a card, `index` of
 * `lane`'s cards (0 to the card count); for a lane, an index into the lanes (0 to the lane count).
 */
export type DropSpot = { kind: "card"; lane: number; index: number } | { kind: "lane"; index: number };

/** The place before which a pointer at `offset` of an item `size` long inserts: before the item's middle, or after it. */
export function insertionIndex(offset: number, size: number, index: number): number {
  return offset < size / 2 ? index : index + 1;
}

/**
 * The core operation a drop makes, or `null` when it would put the item where it is (or the item
 * and the spot do not match). The core takes the place the item has after the move, so removing
 * it from before the insertion point counts one less.
 */
export function opFor(item: DragItem, spot: DropSpot): KanbanOp | null {
  if (item.kind === "card" && spot.kind === "card") {
    const toCard = item.lane === spot.lane && item.card < spot.index ? spot.index - 1 : spot.index;
    if (item.lane === spot.lane && toCard === item.card) return null;
    return { type: "moveCard", fromLane: item.lane, fromCard: item.card, toLane: spot.lane, toCard };
  }
  if (item.kind === "lane" && spot.kind === "lane") {
    const to = item.lane < spot.index ? spot.index - 1 : spot.index;
    if (to === item.lane) return null;
    return { type: "moveLane", from: item.lane, to };
  }
  return null;
}

/** The first line of a card's text, for a label. */
export function firstLine(text: string): string {
  const at = text.indexOf("\n");
  return at < 0 ? text : text.slice(0, at);
}
