// The widgets of Live Preview embeds: a note's text in a read-only editor, an image, and the
// boxes for files that are only named (PDF, audio, video) or are not there.
import { EditorState } from "@codemirror/state";
import { EditorView, type WidgetType } from "@codemirror/view";
import type { FileId, LinkTarget, ResolvedTarget } from "../../../core/protocol.gen.ts";
import { embedExtensions, linkContext, MAX_EMBED_CHAIN, type LinkHost } from "../../links/host.ts";
import { fileClass, parseEmbedOptions, stripProperties, titleOf, type WikiInner } from "../../links/parse.ts";
import { LivePreviewWidget } from "../widget.ts";
import { placeCursorOnClick } from "./click-to-edit.ts";
import { revealDisabled } from "../reveal.ts";

const MIME: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  bmp: "image/bmp",
  svg: "image/svg+xml",
  webp: "image/webp",
  avif: "image/avif",
};

/**
 * What to undo when a widget's DOM goes away, by that DOM. CodeMirror keeps the DOM of equal
 * widgets and drops the old widget object, so state kept on the widget would be lost.
 */
const cleanups = new WeakMap<HTMLElement, () => void>();

/** The text shown for what a link names, such as `Note > Heading`. */
function describe(target: LinkTarget): string {
  const part = target.heading ?? (target.block ? `^${target.block}` : null);
  return part ? `${target.path || "this note"} > ${part}` : target.path;
}

/** A small box in the text for an embed that is not drawn in full: inline, or not a note. */
export class ChipWidget extends LivePreviewWidget {
  readonly key: string;
  constructor(
    private readonly label: string,
    private readonly cls: string,
  ) {
    super();
    this.key = `${cls}|${label}`;
  }

  toDOM(view: EditorView): HTMLElement {
    const el = document.createElement("span");
    el.className = `cm-lp-embed-chip ${this.cls}`;
    el.textContent = this.label;
    placeCursorOnClick(el, view);
    return el;
  }
}

/** A block box that says why nothing is drawn, or what file this is. */
export class PlaceholderWidget extends LivePreviewWidget {
  readonly key: string;
  constructor(
    private readonly title: string,
    private readonly detail: string,
    private readonly cls: string,
  ) {
    super();
    this.key = `${cls}|${title}|${detail}`;
  }

  get estimatedHeight(): number {
    return 44;
  }

  toDOM(view: EditorView): HTMLElement {
    const el = document.createElement("div");
    el.className = `cm-lp-embed cm-lp-embed-placeholder ${this.cls}`;
    const t = document.createElement("span");
    t.className = "cm-lp-embed-kind";
    t.textContent = this.title;
    const d = document.createElement("span");
    d.className = "cm-lp-embed-detail";
    d.textContent = this.detail;
    el.append(t, d);
    placeCursorOnClick(el, view);
    return el;
  }
}

/** An image of the vault, by the bytes the core reads. */
export class ImageWidget extends LivePreviewWidget {
  readonly key: string;

  constructor(
    private readonly host: () => LinkHost | null,
    private readonly id: FileId,
    private readonly path: string,
    revision: number,
    private readonly wiki: WikiInner | null,
    private readonly block: boolean,
  ) {
    super();
    this.key = `image|${id}|${path}|${revision}|${wiki?.alias ?? ""}|${block}`;
  }

  get estimatedHeight(): number {
    return this.block ? 160 : -1;
  }

  toDOM(view: EditorView): HTMLElement {
    const options = parseEmbedOptions(this.wiki?.alias ?? null);
    const box = document.createElement(this.block ? "div" : "span");
    box.className = `cm-lp-embed cm-lp-embed-image${this.block ? " cm-lp-embed-block" : ""}`;
    const img = document.createElement("img");
    img.alt = options.alt ?? titleOf(this.path);
    img.className = "cm-lp-image";
    if (options.width !== null) img.style.width = `${options.width}px`;
    if (options.height !== null) img.style.height = `${options.height}px`;
    img.addEventListener("load", () => view.requestMeasure());
    box.append(img);
    placeCursorOnClick(box, view);
    const host = this.host();
    if (!host) return box;
    const ext = this.path.slice(this.path.lastIndexOf(".") + 1).toLowerCase();
    let dead = false;
    let url: string | null = null;
    cleanups.set(box, () => {
      dead = true;
      if (url) URL.revokeObjectURL(url);
    });
    host.readBytes(this.id).then(
      (bytes) => {
        if (dead) return;
        url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: MIME[ext] ?? "application/octet-stream" }));
        img.src = url;
      },
      () => {
        if (dead) return;
        box.classList.add("cm-lp-embed-failed");
        img.replaceWith(document.createTextNode(`Could not read ${this.path}`));
        view.requestMeasure();
      },
    );
    return box;
  }

  destroy(dom: HTMLElement): void {
    cleanups.get(dom)?.();
  }
}

/**
 * A note's text, read-only, in an editor of its own with the same Live Preview. Its links are
 * resolved from the embedded note, and the notes around it are known, so a note that embeds
 * itself, or a chain of embeds too long, shows a box instead.
 */
export class NoteEmbedWidget extends LivePreviewWidget {
  readonly key: string;

  constructor(
    private readonly resolved: Extract<ResolvedTarget["resolution"], { state: "resolved" }>,
    private readonly range: ResolvedTarget["range"],
    private readonly target: LinkTarget,
    revision: number,
  ) {
    super();
    this.key = `note|${resolved.id}|${resolved.path}|${range ? `${range.start}-${range.end}` : ""}|${revision}|${target.heading ?? ""}|${target.block ?? ""}`;
  }

  get estimatedHeight(): number {
    return 96;
  }

  toDOM(view: EditorView): HTMLElement {
    const ctx = view.state.facet(linkContext);
    const box = document.createElement("div");
    box.className = "cm-lp-embed cm-lp-embed-note cm-lp-embed-block";
    const title = document.createElement("a");
    title.className = "cm-lp-embed-title";
    title.textContent = describe({ ...this.target, path: titleOf(this.resolved.path) });
    title.href = "#";
    title.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      ctx?.host()?.open(this.resolved.path, { heading: this.target.heading, block: this.target.block });
    });
    const body = document.createElement("div");
    body.className = "cm-lp-embed-body";
    box.append(title, body);
    placeCursorOnClick(box, view);
    const host = ctx?.host();
    if (!ctx || !host) return box;
    let dead = false;
    let nested: EditorView | null = null;
    cleanups.set(box, () => {
      dead = true;
      nested?.destroy();
    });
    host.readText(this.resolved.id).then(
      (raw) => {
        if (dead) return;
        const text = this.range ? raw.slice(this.range.start, this.range.end) : stripProperties(raw);
        const make = view.state.facet(embedExtensions);
        if (!make) {
          const pre = document.createElement("pre");
          pre.textContent = text;
          body.append(pre);
        } else {
          nested = new EditorView({
            parent: body,
            state: EditorState.create({
              doc: text,
              extensions: [
                make(),
                linkContext.of({ path: this.resolved.path, host: ctx.host, chain: [...ctx.chain, this.resolved.path] }),
                revealDisabled.of(true),
                EditorState.readOnly.of(true),
                EditorView.editable.of(false),
                EditorState.changeFilter.of(() => false),
              ],
            }),
          });
        }
        view.requestMeasure();
      },
      () => {
        if (dead) return;
        body.textContent = `Could not read ${this.resolved.path}`;
        view.requestMeasure();
      },
    );
    return box;
  }

  destroy(dom: HTMLElement): void {
    cleanups.get(dom)?.();
  }
}

/**
 * The widget for an embed, from what the core said it names. `block` is for an embed alone on
 * its line; anywhere else an embed is drawn small, except an image.
 */
export function embedWidget(state: EditorState, target: LinkTarget, wiki: WikiInner | null, answer: ResolvedTarget | undefined, revision: number, block: boolean): WidgetType {
  const ctx = state.facet(linkContext);
  const name = describe(target);
  if (!ctx || !answer) {
    // The sample vault and the instant before the core answers: only what is written.
    return block ? new PlaceholderWidget(fileClass(target.path), name, "cm-lp-embed-pending") : new ChipWidget(name, "cm-lp-embed-pending");
  }
  const { resolution } = answer;
  if (resolution.state === "unresolved") {
    return block ? new PlaceholderWidget("Not found", name, "cm-lp-unresolved") : new ChipWidget(name, "cm-lp-unresolved");
  }
  const kind = fileClass(resolution.path);
  if (kind === "image") return new ImageWidget(ctx.host, resolution.id, resolution.path, revision, wiki, block);
  if (kind === "note") {
    if (resolution.fragment === "missingHeading" || resolution.fragment === "missingBlock") {
      const what = resolution.fragment === "missingHeading" ? "Heading not found" : "Block not found";
      return block ? new PlaceholderWidget(what, name, "cm-lp-unresolved") : new ChipWidget(name, "cm-lp-unresolved");
    }
    if (!block) return new ChipWidget(name, "cm-lp-embed-note-chip");
    if (ctx.chain.includes(resolution.path)) return new PlaceholderWidget("Embeds itself", titleOf(resolution.path), "cm-lp-unresolved");
    if (ctx.chain.length >= MAX_EMBED_CHAIN) return new PlaceholderWidget("Embeds are nested too deep", titleOf(resolution.path), "cm-lp-unresolved");
    return new NoteEmbedWidget(resolution, answer.range, target, revision);
  }
  const label = kind === "pdf" ? "PDF" : kind === "audio" ? "Audio" : kind === "video" ? "Video" : "File";
  return block ? new PlaceholderWidget(label, resolution.path, "cm-lp-embed-file") : new ChipWidget(`${label}: ${titleOf(resolution.path)}`, "cm-lp-embed-file");
}
