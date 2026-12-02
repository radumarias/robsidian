// Link resolutions: what the core said each link in this note points at. Kept in the editor's
// state so renderers can read them synchronously; fetched by `linkResolver`, a view plugin.
import { syntaxTree } from "@codemirror/language";
import { StateEffect, StateField, type EditorState } from "@codemirror/state";
import { ViewPlugin, type EditorView, type ViewUpdate } from "@codemirror/view";
import type { FileId, LinkTarget, ResolvedTarget } from "../../core/protocol.gen.ts";
import { refreshLivePreview } from "../livepreview/plugin.ts";
import { linkContext, onReveal, takeReveal, type VaultChange } from "./host.ts";
import { revealInEditor } from "./reveal.ts";
import { collectTargets } from "./nodes.ts";
import { targetKey } from "./parse.ts";

export interface Resolutions {
  /** By `targetKey`. A target that is not here has not been answered yet. */
  readonly map: ReadonlyMap<string, ResolvedTarget>;
  /** Changes when a note an embed may show changed, so embed widgets read it again. */
  readonly revision: number;
}

export const setResolutions = StateEffect.define<Resolutions>();

export const resolutions = StateField.define<Resolutions>({
  create: () => ({ map: new Map(), revision: 0 }),
  update(value, tr) {
    for (const e of tr.effects) if (e.is(setResolutions)) value = e.value;
    return value;
  },
});

/** The core's answer for a target, or `undefined` while it is not known. */
export function resolutionOf(state: EditorState, target: LinkTarget): ResolvedTarget | undefined {
  return state.field(resolutions, false)?.map.get(targetKey(target));
}

/** Whether the core said the target names no file. A target not answered yet is not unresolved. */
export function isUnresolved(state: EditorState, target: LinkTarget): boolean {
  return resolutionOf(state, target)?.resolution.state === "unresolved";
}

/** Waits this long after the last edit before asking the core about new links. */
const EDIT_DELAY_MS = 200;
/** Waits this long after a vault change, which comes with every edit of any note. */
const CHANGE_DELAY_MS = 400;

const sameAnswer = (a: ResolvedTarget | undefined, b: ResolvedTarget | undefined): boolean => JSON.stringify(a) === JSON.stringify(b);

class LinkResolver {
  private timer: ReturnType<typeof setTimeout> | undefined;
  private abort: AbortController | null = null;
  private full = false;
  private edited = false;
  private bump = false;
  private readonly stop: (() => void) | undefined;
  private readonly stopReveal: () => void;
  private destroyed = false;

  constructor(private readonly view: EditorView) {
    const host = view.state.facet(linkContext)?.host();
    this.stop = host?.subscribe((change) => this.onChange(change));
    // A link from another note asked for a heading or block of this one.
    this.stopReveal = onReveal((reveal) => {
      const ctx = this.view.state.facet(linkContext);
      // An embedded copy of the note (it has a chain) is not where the user is going.
      if (!ctx || ctx.chain.length > 1 || ctx.path !== reveal.path || this.view.state.doc.length === 0) return false;
      void revealInEditor(this.view, reveal);
      return true;
    });
    if (host) this.schedule(0);
  }

  update(u: ViewUpdate): void {
    if (u.docChanged) {
      this.edited = true;
      this.schedule(EDIT_DELAY_MS);
    } else if (syntaxTree(u.state) !== syntaxTree(u.startState) && !this.timer) this.schedule(EDIT_DELAY_MS);
  }

  destroy(): void {
    this.destroyed = true;
    clearTimeout(this.timer);
    this.abort?.abort();
    this.stop?.();
    this.stopReveal();
  }

  private onChange(change: VaultChange): void {
    this.full = true;
    if (change.all) this.bump = true;
    else if (change.ids.length) {
      const { map } = this.view.state.field(resolutions);
      const own = new Set<FileId>();
      const shown = new Set<FileId>();
      for (const [key, t] of map) {
        if (t.resolution.state !== "resolved") continue;
        (key.startsWith("\u0000") ? own : shown).add(t.resolution.id);
      }
      if (change.ids.some((id) => shown.has(id) && !own.has(id))) this.bump = true;
    }
    this.schedule(change.structure ? 0 : CHANGE_DELAY_MS);
  }

  private schedule(delay: number): void {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.run();
    }, delay);
  }

  private async run(): Promise<void> {
    const { view } = this;
    const ctx = view.state.facet(linkContext);
    const host = ctx?.host();
    if (!ctx || !host || this.destroyed) return;
    // An editor opened by a link to a heading: once its text is here, go there.
    const reveal = view.state.doc.length > 0 && ctx.chain.length <= 1 ? takeReveal(ctx.path) : null;
    if (reveal) void revealInEditor(view, reveal);
    const full = this.full;
    const edited = this.edited;
    const bump = this.bump;
    this.full = this.edited = this.bump = false;
    const wanted = collectTargets(view.state);
    const before = view.state.field(resolutions);
    // New links; and, after an edit, the links with a heading or block, whose answer may
    // depend on this very text. A vault change asks about everything.
    const ask: [string, LinkTarget][] = [];
    for (const [key, t] of wanted) if (full || !before.map.has(key) || (edited && (t.heading || t.block))) ask.push([key, t]);
    if (ask.length === 0 && wanted.size === before.map.size && !bump) return;
    let answers: ResolvedTarget[] = [];
    if (ask.length) {
      this.abort?.abort();
      const ac = (this.abort = new AbortController());
      try {
        answers = await host.resolve(ctx.path, ask.map(([, t]) => t), ac.signal);
      } catch {
        return;
      }
      if (ac.signal.aborted || this.destroyed) return;
    }
    const fresh = new Map<string, ResolvedTarget>();
    ask.forEach(([key], i) => {
      const a = answers[i];
      if (a) fresh.set(key, a);
    });
    const now = view.state.field(resolutions);
    const next = new Map<string, ResolvedTarget>();
    // What the text names now: the new answers, else the ones already held.
    for (const key of collectTargets(view.state).keys()) {
      const a = fresh.get(key) ?? now.map.get(key);
      if (a) next.set(key, a);
    }
    let changed = next.size !== now.map.size;
    if (!changed) for (const [k, v] of next) if (!sameAnswer(v, now.map.get(k))) changed = true;
    if (!changed && !bump) return;
    view.dispatch({
      effects: [setResolutions.of({ map: next, revision: now.revision + (bump ? 1 : 0) }), refreshLivePreview.of(null)],
    });
  }
}

/** Asks the host about the note's links, and keeps the answers in `resolutions`. */
export const linkResolver = [resolutions, ViewPlugin.fromClass(LinkResolver)];
