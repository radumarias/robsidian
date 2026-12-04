import { useCallback, useEffect, useLayoutEffect, useRef, useState, type DragEvent, type FormEvent } from "react";
import { getCore } from "../core/index.ts";
import { CoreRequestError } from "../core/client.ts";
import type { FileId, KanbanBoard, KanbanCard, KanbanLane, KanbanOp } from "../core/protocol.gen.ts";
import { renderCell } from "../editor/livepreview/tables/inline.ts";
import { firstLine, insertionIndex, opFor, type DragItem, type DropSpot } from "./model.ts";

/** Card text as DOM nodes the inline renderer builds: emphasis, code, links and wikilinks, never raw HTML. */
function Inline({ text }: { text: string }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    ref.current?.replaceChildren(...renderCell(document, text));
  }, [text]);
  return <span ref={ref} className="kb-inline" />;
}

function CardBody({ card }: { card: KanbanCard }) {
  const [head, ...rest] = card.text.split("\n");
  return (
    <div className="kb-card-text">
      <Inline text={head ?? ""} />
      {rest.length > 0 && <div className="kb-card-rest">{rest.join("\n")}</div>}
      {(card.date || card.time || card.tags.length > 0) && (
        <div className="kb-card-meta">
          {card.date && <span className="kb-chip">{card.date}</span>}
          {card.time && <span className="kb-chip">{card.time}</span>}
          {card.tags.map((t) => (
            <span key={t} className="kb-chip kb-chip-tag">
              #{t}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

function AddCard({ lane, onAdd }: { lane: KanbanLane; onAdd: (text: string) => void }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const value = text.trim();
    if (value === "") return;
    onAdd(value);
    setText("");
  };
  if (!open) {
    return (
      <button type="button" className="kb-add" onClick={() => setOpen(true)}>
        + Add a card
      </button>
    );
  }
  return (
    <form className="kb-add-form" onSubmit={submit}>
      <input
        autoFocus
        aria-label={`New card in ${lane.title}`}
        value={text}
        placeholder="Card text"
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            setText("");
            setOpen(false);
          }
        }}
      />
      <button type="submit" className="kb-add-submit" disabled={text.trim() === ""}>
        Add
      </button>
    </form>
  );
}

/**
 * A note's Kanban board as lanes and cards (row P5-04b). The core reads the board and makes every
 * edit (`kanbanBoard`, `kanbanEdit`): the view holds a copy and asks for each move, check and new
 * card, and the core writes it into the note's Yjs document as a Markdown edit. Cards and lanes
 * move by HTML5 drag and drop.
 */
export function BoardView({ id, initial }: { id: FileId; initial: KanbanBoard }) {
  const [board, setBoard] = useState(initial);
  const [notice, setNotice] = useState<string | null>(null);
  const [drop, setDrop] = useState<DropSpot | null>(null);
  const [dragging, setDragging] = useState<DragItem | null>(null);
  const boardRef = useRef(initial);
  const drag = useRef<DragItem | null>(null);
  const dropRef = useRef<DropSpot | null>(null);
  const chain = useRef<Promise<void>>(Promise.resolve());
  const loads = useRef(0);

  const show = useCallback((next: KanbanBoard) => {
    boardRef.current = next;
    setBoard(next);
  }, []);

  const reload = useCallback(async () => {
    const mine = ++loads.current;
    try {
      const next = await getCore().kanbanBoard(id);
      if (mine === loads.current && next) show(next);
    } catch (e) {
      if (mine === loads.current) setNotice(e instanceof Error ? e.message : String(e));
    }
  }, [id, show]);

  // The note changing elsewhere (the source editor in another pane, sync, a file change) arrives as an index update.
  useEffect(
    () =>
      getCore().onEvent((_sub, event) => {
        if (event.type === "indexUpdated" || event.type === "fileIdReplaced") void reload();
      }),
    [reload],
  );

  /** One operation at a time, each against the board the last one left. */
  const run = useCallback(
    (op: KanbanOp) => {
      chain.current = chain.current.then(async () => {
        try {
          const next = await getCore().kanbanEdit(id, boardRef.current.rev, op);
          loads.current++;
          show(next);
          setNotice(null);
        } catch (e) {
          if (e instanceof CoreRequestError && e.code === "boardChanged") {
            setNotice("The note changed, so the board was read again. Try that again.");
            await reload();
          } else setNotice(e instanceof Error ? e.message : String(e));
        }
      });
    },
    [id, reload, show],
  );

  const setSpot = (spot: DropSpot | null) => {
    dropRef.current = spot;
    setDrop((old) => (JSON.stringify(old) === JSON.stringify(spot) ? old : spot));
  };
  const endDrag = () => {
    drag.current = null;
    setDragging(null);
    setSpot(null);
  };
  const startDrag = (e: DragEvent, item: DragItem, image?: Element | null) => {
    e.stopPropagation();
    drag.current = item;
    setDragging(item);
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", "kanban");
    if (image) e.dataTransfer.setDragImage(image, 12, 12);
  };
  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    const item = drag.current;
    const spot = dropRef.current;
    endDrag();
    const op = item && spot ? opFor(item, spot) : null;
    if (op) run(op);
  };

  const cardOver = (e: DragEvent, lane: number, index: number) => {
    if (drag.current?.kind !== "card") return;
    e.preventDefault();
    e.stopPropagation();
    const r = e.currentTarget.getBoundingClientRect();
    setSpot({ kind: "card", lane, index: insertionIndex(e.clientY - r.top, r.height, index) });
  };
  const laneOver = (e: DragEvent, lane: number, cards: number) => {
    const item = drag.current;
    if (!item) return;
    e.preventDefault();
    if (item.kind === "card") setSpot({ kind: "card", lane, index: cards });
    else {
      const r = e.currentTarget.getBoundingClientRect();
      setSpot({ kind: "lane", index: insertionIndex(e.clientX - r.left, r.width, lane) });
    }
  };

  return (
    <div className="kb-board" data-testid="kanban-board" data-rev={board.rev}>
      {notice && (
        <div className="kb-notice" role="alert">
          {notice}
        </div>
      )}
      <div className="kb-lanes" onDragLeave={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setSpot(null)}>
        {board.lanes.map((lane, li) => {
          const laneBefore = drop?.kind === "lane" && drop.index === li;
          const laneAfter = drop?.kind === "lane" && drop.index === board.lanes.length && li === board.lanes.length - 1;
          return (
            <section
              key={li}
              className={`kb-lane${dragging?.kind === "lane" && dragging.lane === li ? " kb-dragging" : ""}${laneBefore ? " kb-drop-before" : ""}${laneAfter ? " kb-drop-after" : ""}`}
              aria-label={`Lane ${lane.title}`}
              data-lane={li}
              onDragOver={(e) => laneOver(e, li, lane.cards.length)}
              onDrop={onDrop}
            >
              <header
                className="kb-lane-head"
                draggable
                data-testid={`kanban-lane-handle-${li}`}
                onDragStart={(e) => startDrag(e, { kind: "lane", lane: li }, e.currentTarget.parentElement)}
                onDragEnd={endDrag}
              >
                <h2 className="kb-lane-title">{lane.title}</h2>
                {lane.complete && (
                  <span className="kb-chip" title="Cards moved here are checked">
                    Complete
                  </span>
                )}
                <span className="kb-count" aria-label={`${lane.cards.length} cards`}>
                  {lane.cards.length}
                  {lane.maxItems !== null ? ` / ${lane.maxItems}` : ""}
                </span>
              </header>
              <ul className="kb-cards">
                {lane.cards.map((card, ci) => {
                  const spot = drop?.kind === "card" && drop.lane === li ? drop.index : null;
                  const isDragged = dragging?.kind === "card" && dragging.lane === li && dragging.card === ci;
                  return (
                    <li
                      key={ci}
                      className={`kb-card${card.checked ? " kb-card-done" : ""}${isDragged ? " kb-dragging" : ""}${spot === ci ? " kb-drop-before" : ""}${spot === ci + 1 && ci === lane.cards.length - 1 ? " kb-drop-after" : ""}`}
                      draggable
                      data-testid="kanban-card"
                      onDragStart={(e) => startDrag(e, { kind: "card", lane: li, card: ci }, e.currentTarget)}
                      onDragEnd={endDrag}
                      onDragOver={(e) => cardOver(e, li, ci)}
                      onDrop={onDrop}
                    >
                      {card.hasCheckbox && (
                        <input
                          type="checkbox"
                          className="kb-check"
                          checked={card.checked}
                          aria-label={`Done: ${firstLine(card.text)}`}
                          onChange={(e) => run({ type: "setChecked", lane: li, card: ci, checked: e.target.checked })}
                        />
                      )}
                      <CardBody card={card} />
                    </li>
                  );
                })}
              </ul>
              <AddCard lane={lane} onAdd={(text) => run({ type: "addCard", lane: li, at: null, text })} />
            </section>
          );
        })}
        {board.lanes.length === 0 && <p className="muted kb-empty">This board has no lanes. Add a heading in the Markdown source.</p>}
      </div>
      {board.archived > 0 && <p className="muted kb-archive">{board.archived} archived cards (edit them in the Markdown source).</p>}
    </div>
  );
}
