// The review of agent edits (row P3-09, docs/design/agent-tools.md): the open proposals for the
// active note, each hunk as plain text with a checkbox, and accept selected, accept all and
// reject. Everything a proposal holds is untrusted: it is drawn as text and never as Markdown or
// HTML, hidden characters are shown as markers (`review/model.ts`), and nothing is cut short.
import { useEffect, useState, type ReactNode } from "react";
import { CoreRequestError, getCore } from "../core/index.ts";
import type { EditHunk, FileId, ProposedEdit } from "../core/protocol.gen.ts";
import { noteName } from "../panels/indexModel.ts";
import { openNote } from "../panels/reveal.ts";
import { useActiveNotePath, useIndexQuery, type QueryState } from "../panels/useIndexQuery.ts";
import { hunkLines, hunkTitle, isWhole, selectable, staleIndexes, visible, wholeLines, wholeState, wholeTitle, type Line, type Part, type WholeProposal } from "./model.ts";

/**
 * Bumps when a proposal is made or decided (also in another tab) or a note changes, so the list is
 * read again and the stale hunks show.
 */
function useNoteChanges(): number {
  const [tick, setTick] = useState(0);
  useEffect(
    () =>
      getCore().onEvent((_sub, event) => {
        // A note made, moved or deleted can make a proposed create or move stale.
        const moves = event.type === "entryCreated" || event.type === "entryRenamed" || event.type === "entryDeleted";
        if (event.type === "proposalChanged" || event.type === "fileChanged" || event.type === "fileIdReplaced" || moves) setTick((t) => t + 1);
      }),
    [],
  );
  return tick;
}

/**
 * The data of the last answer for `scope`, kept while the next one loads. A refresh must not blank
 * the panel: the cards hold what the person ticked and the message of a refused accept.
 */
function useKept<T>(state: QueryState<T>, scope: string): T | null {
  const [kept, setKept] = useState<{ scope: string; data: T } | null>(null);
  if (state.status === "ready" && (kept?.scope !== scope || kept.data !== state.data)) setKept({ scope, data: state.data });
  if (state.status === "ready") return state.data;
  return kept?.scope === scope ? kept.data : null;
}

function Parts({ parts }: { parts: Part[] }): ReactNode {
  return parts.map((p, i) =>
    p.kind === "text" ? (
      <span key={i}>{p.text}</span>
    ) : (
      <span key={i} className="rv-mark" data-testid="review-mark" title={`${p.code} ${p.name} (hidden character, not shown as itself)`}>
        {`<${p.code}>`}
      </span>
    ),
  );
}

function DiffSide({ lines, sign, side }: { lines: Line[]; sign: "-" | "+"; side: "removed" | "added" }) {
  return (
    <div className={`rv-side rv-${side}`} data-testid={`review-${side}`}>
      {lines.map((line, i) => (
        <div key={i} className="rv-line" dir="ltr">
          <span className="rv-sign" aria-hidden="true">
            {sign}
          </span>
          <span className="sr-only">{side === "removed" ? "Removed: " : "Added: "}</span>
          <span className="rv-text">
            {line.map((seg, j) => (seg.changed ? <ins key={j} className={`rv-changed rv-changed-${side}`}><Parts parts={seg.parts} /></ins> : <span key={j}><Parts parts={seg.parts} /></span>))}
          </span>
        </div>
      ))}
    </div>
  );
}

function Hunk({ hunk, checked, stale, busy, onToggle }: { hunk: EditHunk; checked: boolean; stale: boolean; busy: boolean; onToggle: () => void }) {
  const { before, after } = hunkLines(hunk);
  const state = stale && hunk.state === "open" ? "stale" : hunk.state;
  const canPick = selectable(hunk) && !stale;
  return (
    <li className="rv-hunk" data-testid="review-hunk" data-index={hunk.index} data-state={state}>
      <div className="rv-hunk-head">
        <label className="rv-pick">
          <input type="checkbox" checked={checked} disabled={!canPick || busy} onChange={onToggle} aria-label={`Accept ${hunkTitle(hunk)}`} />
          <span>{hunkTitle(hunk)}</span>
        </label>
        <span className={`rv-state rv-state-${state}`} data-testid="review-hunk-state">
          {state}
        </span>
      </div>
      <div className="rv-diff">
        <DiffSide lines={before} sign="-" side="removed" />
        <DiffSide lines={after} sign="+" side="added" />
      </div>
    </li>
  );
}

type Message = { kind: "stale"; hunks: number[] } | { kind: "error"; text: string };

/**
 * A proposed new note or move: one decision, taken whole. The path (or the two paths) and the text
 * are drawn as plain text like a hunk is, and accepting goes to the core, which refuses with
 * `proposalStale` when the path is taken or the note is no longer where the move was proposed from.
 */
function WholeCard({ proposal, onChanged }: { proposal: WholeProposal; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<Message | null>(null);
  const state = wholeState(proposal);
  const { before, after } = wholeLines(proposal);
  const { label, paths } = wholeTitle(proposal);
  const client = getCore();

  const run = async (op: () => Promise<unknown>) => {
    setBusy(true);
    setMessage(null);
    try {
      await op();
    } catch (e) {
      if (e instanceof CoreRequestError && e.code === "proposalStale") setMessage({ kind: "stale", hunks: [0] });
      else setMessage({ kind: "error", text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
      onChanged();
    }
  };

  return (
    <article className="rv-proposal" data-testid="review-proposal" data-proposal={proposal.id} data-kind={proposal.change.type} data-state={state} aria-label={`Proposed ${label.toLowerCase()} ${proposal.path}`}>
      <header className="rv-head">
        <span className="rv-from" data-testid="review-whole-title">
          <strong>{label}</strong>{" "}
          {paths.map((parts, i) => (
            <span key={i} className="rv-path" data-testid="review-path">
              {i > 0 && " → "}
              <Parts parts={parts} />
            </span>
          ))}
        </span>
        <span className={`rv-state rv-state-${state}`} data-testid="review-whole-state">
          {state}
        </span>
      </header>
      <time className="rv-time muted" dateTime={new Date(proposal.created).toISOString()}>
        Proposed by the assistant · {new Date(proposal.created).toLocaleString()}
      </time>
      {proposal.summary !== null && (
        <blockquote className="rv-summary" data-testid="review-summary">
          <span className="rv-summary-label">The model's words, not the app's</span>
          <span className="rv-summary-text">
            <Parts parts={visible(proposal.summary)} />
          </span>
        </blockquote>
      )}
      {message?.kind === "stale" && (
        <p role="alert" className="rv-alert" data-testid="review-stale">
          Nothing was written. {proposal.change.type === "create" ? "A note is at that path now." : "The note is no longer where this move was proposed from, or the new path is taken now."} Reject it, and ask again if it is still wanted.
        </p>
      )}
      {message?.kind === "error" && (
        <p role="alert" className="rv-alert" data-testid="review-error">
          {message.text}
        </p>
      )}
      <div className="rv-diff">
        {before.length > 0 && <DiffSide lines={before} sign="-" side="removed" />}
        <DiffSide lines={after} sign="+" side="added" />
      </div>
      <div className="rv-actions">
        <button type="button" className="rv-button rv-primary" disabled={busy} onClick={() => void run(() => client.acceptEdit(proposal.id, null))}>
          {proposal.change.type === "create" ? "Create note" : "Move note"}
        </button>
        <button type="button" className="rv-button" disabled={busy} onClick={() => void run(() => client.rejectEdit(proposal.id))}>
          Reject
        </button>
      </div>
    </article>
  );
}

function Proposal({ proposal, showPath, onChanged }: { proposal: ProposedEdit; showPath: boolean; onChanged: () => void }) {
  const [picked, setPicked] = useState<ReadonlySet<number>>(new Set());
  const [stale, setStale] = useState<ReadonlySet<number>>(new Set());
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<Message | null>(null);

  // Only a hunk that is still open and not stale can be chosen: a refresh may have closed some.
  const isStale = (h: EditHunk) => h.state === "stale" || stale.has(h.index);
  const chosen = proposal.hunks.filter((h) => selectable(h) && !isStale(h) && picked.has(h.index)).map((h) => h.index);
  // What is left to decide: a stale hunk too, so that "Accept all" can still say why it is refused
  // and a proposal with only stale hunks left can be rejected.
  const pending = proposal.hunks.filter((h) => h.state === "open" || h.state === "stale");
  const anyAccepted = proposal.hunks.some((h) => h.state === "accepted");

  const toggle = (index: number) =>
    setPicked((now) => {
      const next = new Set(now);
      if (!next.delete(index)) next.add(index);
      return next;
    });

  const run = async (op: () => Promise<unknown>) => {
    setBusy(true);
    setMessage(null);
    try {
      await op();
      setPicked(new Set());
      setStale(new Set());
    } catch (e) {
      if (e instanceof CoreRequestError && e.code === "proposalStale") {
        // Nothing was written. The error names the hunks that no longer apply; the refresh below
        // shows what the note says now.
        const hunks = staleIndexes(e.error);
        setStale(new Set(hunks));
        setPicked((now) => new Set([...now].filter((i) => !hunks.includes(i))));
        setMessage({ kind: "stale", hunks });
      } else {
        setMessage({ kind: "error", text: e instanceof Error ? e.message : String(e) });
      }
    } finally {
      setBusy(false);
      onChanged();
    }
  };

  const client = getCore();
  return (
    <article className="rv-proposal" data-testid="review-proposal" data-proposal={proposal.id} aria-label={`Proposed edit of ${proposal.path}`}>
      <header className="rv-head">
        {showPath ? (
          <button type="button" className="ix-link" title={proposal.path} onClick={() => openNote(proposal.path)}>
            {noteName(proposal.path)}
          </button>
        ) : (
          <span className="rv-from">Proposed by the assistant</span>
        )}
        <time className="rv-time muted" dateTime={new Date(proposal.created).toISOString()}>
          {new Date(proposal.created).toLocaleString()}
        </time>
      </header>
      {proposal.summary !== null && (
        <blockquote className="rv-summary" data-testid="review-summary">
          <span className="rv-summary-label">The model's words, not the app's</span>
          <span className="rv-summary-text">
            <Parts parts={visible(proposal.summary)} />
          </span>
        </blockquote>
      )}
      {message?.kind === "stale" && (
        <p role="alert" className="rv-alert" data-testid="review-stale">
          Nothing was written. The note changed where {message.hunks.length === 1 ? "this hunk applies" : "these hunks apply"}
          {message.hunks.length > 0 ? `: ${message.hunks.map((i) => `hunk ${i + 1}`).join(", ")}` : ""}. Review again, or reject.
        </p>
      )}
      {message?.kind === "error" && (
        <p role="alert" className="rv-alert" data-testid="review-error">
          {message.text}
        </p>
      )}
      <ul className="rv-hunks" aria-label="Hunks">
        {proposal.hunks.map((h) => (
          <Hunk key={h.index} hunk={h} checked={chosen.includes(h.index)} stale={isStale(h)} busy={busy} onToggle={() => toggle(h.index)} />
        ))}
      </ul>
      <div className="rv-actions">
        <button type="button" className="rv-button rv-primary" disabled={busy || chosen.length === 0} onClick={() => void run(() => client.acceptEdit(proposal.id, chosen))}>
          Accept selected ({chosen.length})
        </button>
        <button type="button" className="rv-button" disabled={busy || pending.length === 0} onClick={() => void run(() => client.acceptEdit(proposal.id, null))}>
          Accept all
        </button>
        <button type="button" className="rv-button" disabled={busy || pending.length === 0} onClick={() => void run(() => client.rejectEdit(proposal.id))}>
          {anyAccepted ? "Reject the rest" : "Reject"}
        </button>
      </div>
    </article>
  );
}

function Proposals({ list, showPath, onChanged, empty }: { list: ProposedEdit[]; showPath: boolean; onChanged: () => void; empty: string }) {
  const openOnes = list.filter((p) => !p.closed);
  if (openOnes.length === 0) return <p className="muted ix-note">{empty}</p>;
  return (
    <div className="rv-list">
      {openOnes.map((p) => (isWhole(p) ? <WholeCard key={p.id} proposal={p} onChanged={onChanged} /> : <Proposal key={p.id} proposal={p} showPath={showPath} onChanged={onChanged} />))}
    </div>
  );
}

export function ReviewPanel() {
  const changes = useNoteChanges();
  const [local, setLocal] = useState(0);
  const [others, setOthers] = useState(false);
  const refresh = () => setLocal((n) => n + 1);
  const tick = changes + local;

  const note = useIndexQuery<{ id: FileId; proposals: ProposedEdit[] }>(async ({ client, id }) => ({ id: id as FileId, proposals: await client.proposals(id as FileId) }), { needsNote: true }, [tick]);
  // The whole vault is read only when the person asks: each open proposal costs a diff.
  const vault = useIndexQuery<ProposedEdit[]>(({ client }) => client.proposals(null), { needsNote: false, enabled: others }, [tick, others]);

  const path = useActiveNotePath();
  const keptNote = useKept(note, `note:${path ?? ""}`);
  const keptVault = useKept(vault, "vault");
  const noteData = note.status === "no-vault" || note.status === "no-note" ? null : keptNote;
  const vaultData = vault.status === "no-vault" ? null : keptVault;
  const elsewhere = vaultData && noteData ? vaultData.filter((p) => p.fileId !== noteData.id) : (vaultData ?? []);

  return (
    <div className="ix-panel rv-panel" data-testid="panel-review">
      {note.status === "no-vault" && <p className="muted ix-note">Open a vault to review proposed edits.</p>}
      {note.status === "no-note" && <p className="muted ix-note">Open a note to review the edits proposed for it.</p>}
      {note.status === "error" && (
        <p role="alert" className="ix-note ix-error">
          {note.message}
        </p>
      )}
      {noteData && (
        <section className="ix-section">
          <h3 className="ix-heading">This note</h3>
          <Proposals list={noteData.proposals} showPath={false} onChanged={refresh} empty="No edits waiting for review." />
        </section>
      )}
      {note.status !== "no-vault" && (
        <section className="ix-section">
          <button type="button" className="ix-toggle" aria-expanded={others} onClick={() => setOthers(!others)}>
            {others ? "▾" : "▸"} Other notes and new notes
          </button>
          {others && vault.status === "error" && (
            <p role="alert" className="ix-note ix-error">
              {vault.message}
            </p>
          )}
          {others && vaultData && <Proposals list={elsewhere} showPath onChanged={refresh} empty="Nothing else waiting for review." />}
        </section>
      )}
    </div>
  );
}
