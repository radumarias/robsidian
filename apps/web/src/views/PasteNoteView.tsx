import { useEffect, useRef, useState } from "react";
import { getCore } from "../core/index.ts";
import { CoreRequestError } from "../core/client.ts";
import { useCoreStatus } from "../core/useCore.ts";
import type { NoteMetadata } from "../core/protocol.gen.ts";
import { NoteMetadataView } from "./NoteMetadataView.tsx";

const DEBOUNCE_MS = 200;

const SAMPLE = `---
title: Sample note
aliases: [Example]
tags: [demo]
---

# Hello

Link to [[Another note|a friend]] with #inline/tag and an embed ![[pixel.png|40]].

- [ ] Try pasting your own note
- [x] Open this view

> [!tip] Callouts count
> They are parsed too. ^tip-1
`;

type Result = { state: "idle" } | { state: "ok"; meta: NoteMetadata } | { state: "error"; message: string };

/** A pane view: paste Markdown, see what the core parses from it. */
export function PasteNoteView() {
  const status = useCoreStatus();
  const [text, setText] = useState("");
  const [result, setResult] = useState<Result>({ state: "idle" });
  const latest = useRef(0);

  useEffect(() => {
    if (text === "") {
      latest.current++;
      return;
    }
    const seq = ++latest.current;
    const timer = setTimeout(() => {
      getCore()
        .request<"parseMarkdown">({ type: "parseMarkdown", text })
        .then((reply) => {
          if (seq === latest.current) setResult({ state: "ok", meta: reply.value });
        })
        .catch((e: unknown) => {
          if (seq === latest.current) setResult({ state: "error", message: e instanceof CoreRequestError ? e.message : String(e) });
        });
    }, DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [text, status.state]);

  const shown = text === "" ? ({ state: "idle" } as const) : result;

  return (
    <article className="paste-view" aria-label="Paste a note">
      <header className="paste-head">
        <h1>Paste a note</h1>
        <CoreBadge />
      </header>
      <div className="paste-grid">
        <div className="paste-input">
          <label htmlFor="paste-text">Markdown</label>
          <textarea
            id="paste-text"
            spellCheck={false}
            value={text}
            placeholder="Paste a note here: properties, #tags, [[links]], tasks, callouts."
            onChange={(e) => setText(e.target.value)}
          />
          <button type="button" className="btn" onClick={() => setText(SAMPLE)}>
            Insert a sample
          </button>
        </div>
        <div className="paste-output" aria-live="polite" aria-label="Parsed metadata">
          {shown.state === "idle" && <p className="muted">Parsed metadata appears here.</p>}
          {shown.state === "error" && (
            <p role="alert" className="meta-error">
              {shown.message}
            </p>
          )}
          {shown.state === "ok" && <NoteMetadataView meta={shown.meta} />}
        </div>
      </div>
    </article>
  );
}

function CoreBadge() {
  const s = useCoreStatus();
  const label =
    s.state === "ready"
      ? `Core ready · v${s.coreVersion} · protocol ${s.protocolVersion}`
      : s.state === "starting"
        ? "Core starting…"
        : s.state === "reloadRequired"
          ? "Core needs a reload"
          : `Core failed: ${s.message}`;
  return (
    <span className={`core-badge core-${s.state}`} role="status" data-testid="core-status" data-state={s.state}>
      {label}
      {s.state === "reloadRequired" && (
        <button type="button" className="btn" onClick={() => location.reload()}>
          Reload
        </button>
      )}
    </span>
  );
}
