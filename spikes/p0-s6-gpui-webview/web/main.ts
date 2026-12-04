// The editor page the GPUI host loads from its custom protocol. It mounts the repo's editor
// (`createEditor`, the same CodeMirror setup as the web app, no React) and talks to Rust:
//
// - JS -> Rust: `window.ipc.postMessage(json)`, Wry's IPC handler.
// - Rust -> JS: the host evaluates `window.__robsidian.receive(json)`.
//
// Everything it sees (keys, focus, composition, clipboard events) is reported to the host,
// which prints it for the check script.
import { EditorView } from "@codemirror/view";
import { createEditor } from "../../../apps/web/src/editor/create.ts";
import "../../../apps/web/src/styles/theme.css";
import "./page.css";

type ToHost =
  | { type: "ready"; href: string; origin: string; onLine: boolean; ua: string; resources: string[] }
  | { type: "opened"; path: string; len: number }
  | { type: "changed"; path: string; len: number; text?: string }
  | { type: "pong"; n: number }
  | { type: "blobAck"; size: number }
  | { type: "blob"; size: number; data: string }
  | { type: "text"; text: string }
  | { type: "key"; key: string; ctrl: boolean; shift: boolean; alt: boolean; meta: boolean; target: string }
  | { type: "focus"; focused: boolean; active: string }
  | { type: "composition"; phase: string; data: string }
  | { type: "clipboard"; kind: string; text: string }
  | { type: "shortcut"; key: string }
  | { type: "error"; message: string };

type FromHost =
  | { type: "open"; path: string; text: string }
  | { type: "ping"; n: number }
  | { type: "blob"; size: number; data: string }
  | { type: "sendBlob"; size: number }
  | { type: "getText" }
  | { type: "focus" };

declare global {
  interface Window {
    ipc?: { postMessage(message: string): void };
    __robsidian?: { receive(message: FromHost): void };
  }
}

function post(message: ToHost): void {
  window.ipc?.postMessage(JSON.stringify(message));
}

const statusEl = document.getElementById("status")!;
let path = "";

const editor = createEditor({
  parent: document.getElementById("editor")!,
  doc: "",
  ariaLabel: "Note",
  placeholder: "Waiting for the host to open a note",
  extensions: EditorView.updateListener.of((update) => {
    if (!update.docChanged) return;
    const text = update.state.doc.toString();
    // Small notes travel whole so the check can read them; P2-03 sends Yjs updates instead.
    post({ type: "changed", path, len: text.length, text: text.length <= 4096 ? text : undefined });
  }),
});

function describe(target: EventTarget | null): string {
  if (!(target instanceof Element)) return String(target);
  return target.className ? `${target.tagName.toLowerCase()}.${String(target.className).split(" ")[0]}` : target.tagName.toLowerCase();
}

// Keys the page receives, in the capture phase so CodeMirror cannot hide them.
document.addEventListener(
  "keydown",
  (e) => {
    post({ type: "key", key: e.key, ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey, meta: e.metaKey, target: describe(e.target) });
    // App shortcuts the page does not own go to the host. Only one here, as the pattern.
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "p") {
      e.preventDefault();
      post({ type: "shortcut", key: "mod-shift-p" });
    }
  },
  true,
);
window.addEventListener("focus", () => post({ type: "focus", focused: true, active: describe(document.activeElement) }));
window.addEventListener("blur", () => post({ type: "focus", focused: false, active: describe(document.activeElement) }));
for (const phase of ["compositionstart", "compositionupdate", "compositionend"] as const) {
  document.addEventListener(phase, (e) => post({ type: "composition", phase, data: e.data }), true);
}
for (const kind of ["copy", "cut", "paste"] as const) {
  document.addEventListener(
    kind,
    (e) => {
      const text = kind === "paste" ? (e.clipboardData?.getData("text/plain") ?? "") : String(document.getSelection() ?? "");
      post({ type: "clipboard", kind, text: text.slice(0, 256) });
    },
    true,
  );
}
window.addEventListener("error", (e) => post({ type: "error", message: String(e.message) }));

window.__robsidian = {
  receive(message: FromHost) {
    switch (message.type) {
      case "open":
        path = message.path;
        editor.view.dispatch({ changes: { from: 0, to: editor.view.state.doc.length, insert: message.text } });
        statusEl.textContent = message.path;
        post({ type: "opened", path, len: editor.view.state.doc.length });
        break;
      case "ping":
        post({ type: "pong", n: message.n });
        break;
      case "blob":
        post({ type: "blobAck", size: message.data.length });
        break;
      case "sendBlob":
        post({ type: "blob", size: message.size, data: "x".repeat(message.size) });
        break;
      case "getText":
        post({ type: "text", text: editor.getText() });
        break;
      case "focus":
        editor.focus();
        break;
    }
  },
};

statusEl.textContent = "ready";
post({
  type: "ready",
  href: location.href,
  origin: location.origin,
  onLine: navigator.onLine,
  ua: navigator.userAgent,
  resources: performance.getEntriesByType("resource").map((e) => e.name),
});
