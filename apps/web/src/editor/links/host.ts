// What the editor needs from the app to draw and follow links. The editor knows paths; the core
// knows files. A host (see `coreHost.ts`) turns one into the other and calls the core, so the
// editor itself holds no index and no copy of the resolution rules.
import { Facet, type Extension } from "@codemirror/state";
import type { FileId, LinkSuggestion, LinkTarget, QueryReply, QueryRequest, ResolvedTarget } from "../../core/protocol.gen.ts";

/** What changed in the vault, as far as links are concerned. */
export interface VaultChange {
  /** A file was created, renamed or deleted: every resolution may differ. */
  structure: boolean;
  /** Notes whose text changed (and so their headings, blocks and the embeds of them). */
  ids: readonly FileId[];
  /** Too many to list: assume every note changed. */
  all: boolean;
}

export interface OpenOptions {
  /** Scroll to this heading or block after opening. */
  heading?: string | null;
  block?: string | null;
}

export interface LinkHost {
  /** Where `targets`, written in the note at `from`, point. One answer per target. */
  resolve(from: string, targets: LinkTarget[], signal?: AbortSignal): Promise<ResolvedTarget[]>;
  /** The entries to offer for the text typed after `[[`, best first. */
  suggest(from: string, query: string, limit: number, signal?: AbortSignal): Promise<LinkSuggestion[]>;
  readText(id: FileId): Promise<string>;
  readBytes(id: FileId): Promise<Uint8Array>;
  /** Run a query of the vault search language: what a `query` block shows (row P5-02). */
  query(request: QueryRequest, signal?: AbortSignal): Promise<QueryReply>;
  /** Show the note or file in the workspace. */
  open(path: string, options?: OpenOptions): void;
  /** Create an empty note at `path` and show it. Resolves with the path it got. */
  create(path: string): Promise<string>;
  /** Hear about vault changes. Returns the unsubscribe function. */
  subscribe(listener: (change: VaultChange) => void): () => void;
}

let current: LinkHost | null = null;

/**
 * A page script may put a `LinkHost` here to stand in for the vault's, as the end-to-end
 * snapshot checks do (they run against the in-memory sample vault, which has no core).
 */
export const TEST_HOST_GLOBAL = "__robsidianTestLinkHost";

/** The host the app installed for the open vault, or `null` (the sample vault, tests). */
export const getLinkHost = (): LinkHost | null => ((globalThis as Record<string, unknown>)[TEST_HOST_GLOBAL] as LinkHost | undefined) ?? current;

/** Install the host for the open vault, or `null` when it closes. */
export function setLinkHost(host: LinkHost | null): void {
  current = host;
}

export interface LinkContext {
  /** The note this editor shows, as a vault path. Links are resolved from it. */
  path: string;
  /** Read at each use, so a vault opened after the editor still counts. */
  host: () => LinkHost | null;
  /** Notes being embedded around this editor, outermost first, this one last. */
  chain: readonly string[];
}

/**
 * The link context of an editor. Without one, links are drawn but never resolved and a click
 * does nothing, which is how the sample vault and the unit tests see them.
 */
export const linkContext = Facet.define<LinkContext, LinkContext | null>({
  combine: (values) => values[0] ?? null,
});

/** Deepest chain of embeds: a note, a note embedded in it, and one more. */
export const MAX_EMBED_CHAIN = 3;

/**
 * How an embedded note's editor is made: the app's extensions for a read-only editor. The
 * editor's `create.ts` provides it, so the widgets need not import the editor they belong to.
 */
export const embedExtensions = Facet.define<() => Extension, (() => Extension) | null>({
  combine: (values) => values[0] ?? null,
});

/** Where to scroll when a note opens: the target of the link that opened it. */
export interface PendingReveal {
  path: string;
  heading: string | null;
  block: string | null;
}

let pending: PendingReveal | null = null;
const revealListeners = new Set<(reveal: PendingReveal) => boolean>();

/**
 * Ask for `path` to scroll to a heading or block. An editor that already shows the note does it
 * now (its listener returns `true`); otherwise the next editor that opens the note takes it.
 */
export function requestReveal(reveal: PendingReveal | null): void {
  pending = reveal;
  if (!reveal) return;
  for (const listener of [...revealListeners]) {
    if (listener(reveal)) {
      pending = null;
      return;
    }
  }
}

/** An editor that can scroll to a reveal for its note. Returns the unsubscribe function. */
export function onReveal(listener: (reveal: PendingReveal) => boolean): () => void {
  revealListeners.add(listener);
  return () => void revealListeners.delete(listener);
}

/** The reveal asked for `path`, if any; asking again gives nothing. */
export function takeReveal(path: string): PendingReveal | null {
  if (!pending || pending.path !== path) return null;
  const out = pending;
  pending = null;
  return out;
}
