import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyBookmarks, isBookmarked } from "../bookmarks/model.ts";
import { createEditor, type EditorHandle } from "../editor/index.ts";
import { tableCommandIds } from "../editor/commandImpl.ts";
import { initialLayout } from "../layout/model.ts";
import { registerBuiltinPanels } from "../panels/builtin.tsx";
import { registerSingleFile, clearSingleFiles } from "../singlefile/files.ts";
import { useShell } from "../state/index.ts";
import { useBookmarks, useProjects } from "../state/vaultData.ts";
import { clearActiveEditor, setActiveEditor } from "./activeEditor.ts";
import { registerAppCommands, registerPanelCommands } from "./app.ts";
import { EDITOR_COMMANDS } from "./editorCommands.ts";
import { fuzzyMatch } from "./fuzzy.ts";
import { formatHotkey, matchesHotkey, parseHotkey } from "./hotkey.ts";
import { useOverlay } from "./overlay.ts";
import { allCommands, isAvailable, recentCommandIds, registerCommand, runCommand, setRecentStorage, type Command } from "./registry.ts";
import { searchCommands } from "./search.ts";
import { createMemoryStorage } from "../storage/storage.ts";
import type { VaultInfo } from "../core/protocol.gen.ts";
import { search } from "../search/instance.ts";
import { vaultSession } from "../vault/instance.ts";

const key = (init: KeyboardEventInit & { key: string }) => new KeyboardEvent("keydown", init);

describe("hotkeys", () => {
  it("parses and matches Mod-Shift-o on Linux and on a Mac", () => {
    expect(parseHotkey("Mod-Shift-o")).toEqual({ mod: true, shift: true, alt: false, key: "o" });
    expect(matchesHotkey(key({ key: "O", ctrlKey: true, shiftKey: true }), "Mod-Shift-o", false)).toBe(true);
    expect(matchesHotkey(key({ key: "o", ctrlKey: true }), "Mod-Shift-o", false)).toBe(false);
    expect(matchesHotkey(key({ key: "o", metaKey: true }), "Mod-o", true)).toBe(true);
    expect(matchesHotkey(key({ key: "o", ctrlKey: true }), "Mod-o", true)).toBe(false);
    expect(matchesHotkey(key({ key: ",", ctrlKey: true }), "Mod-,", false)).toBe(true);
  });
  it("formats for display", () => {
    expect(formatHotkey("Mod-Shift-o", false)).toBe("Ctrl+Shift+O");
    expect(formatHotkey("Mod-Shift-o", true)).toBe("⌘⇧O");
    expect(formatHotkey("Mod-Alt-ArrowDown", false)).toBe("Ctrl+Alt+↓");
  });
});

describe("fuzzy matching", () => {
  it("matches subsequences, case-insensitively, and rejects the rest", () => {
    expect(fuzzyMatch("tgl", "Toggle")).not.toBeNull();
    expect(fuzzyMatch("xyz", "Toggle")).toBeNull();
    expect(fuzzyMatch("", "anything")).toEqual({ score: 0, positions: [] });
  });
  it("reports positions of the matched characters", () => {
    expect(fuzzyMatch("sb", "Sidebar")?.positions).toEqual([0, 4]);
  });
  it("ranks word starts and runs above scattered letters", () => {
    const score = (q: string, t: string) => fuzzyMatch(q, t)?.score ?? -Infinity;
    expect(score("tog", "Toggle bold")).toBeGreaterThan(score("tog", "Open the global"));
    expect(score("bold", "Toggle bold")).toBeGreaterThan(score("bold", "Be old"));
  });
});

describe("registry and palette search", () => {
  beforeEach(() => setRecentStorage(createMemoryStorage()));

  it("lists recent commands first when the query is empty, then by name", async () => {
    const off = [
      registerCommand({ id: "t:b", name: "Zeta", run: () => {} }),
      registerCommand({ id: "t:a", name: "Alpha", run: () => {} }),
      registerCommand({ id: "t:c", name: "Mid", run: () => {} }),
    ];
    await runCommand("t:c");
    await runCommand("t:b");
    const ids = searchCommands("").map((r) => r.command.id);
    expect(ids.slice(0, 2)).toEqual(["t:b", "t:c"]);
    expect(recentCommandIds().slice(0, 2)).toEqual(["t:b", "t:c"]);
    off.forEach((f) => f());
  });
  it("hides commands whose `when` is false and refuses to run them", async () => {
    const run = vi.fn();
    const off = registerCommand({ id: "t:never", name: "Never offered", when: () => false, run });
    expect(searchCommands("Never offered").some((r) => r.command.id === "t:never")).toBe(false);
    expect(await runCommand("t:never")).toBe(false);
    expect(run).not.toHaveBeenCalled();
    off();
  });
  it("lets a recent command win a close call", async () => {
    const off = [registerCommand({ id: "t:x1", name: "Gamma one", run: () => {} }), registerCommand({ id: "t:x2", name: "Gamma two", run: () => {} })];
    await runCommand("t:x2");
    expect(searchCommands("gamma")[0]?.command.id).toBe("t:x2");
    off.forEach((f) => f());
  });
});

// ---- "Every command is reachable from the palette" --------------------------------------------

const TABLE_DOC = "Intro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";

describe("every command is reachable from the palette", () => {
  let editor: EditorHandle;
  let host: HTMLElement;
  let initialNextId = 1;
  const singlePath = () => registerSingleFile(`cmd-test-${Math.random()}.md`, new TextEncoder().encode("# Test\n"), null).path;

  beforeAll(() => {
    registerBuiltinPanels();
    registerAppCommands();
    registerPanelCommands();
    host = document.createElement("div");
    document.body.appendChild(host);
    editor = createEditor({ parent: host, doc: TABLE_DOC });
    editor.view.dispatch({ selection: { anchor: TABLE_DOC.indexOf("| 1") + 2 } });
    setActiveEditor(editor.view);
    vi.spyOn(window, "prompt").mockReturnValue("Test name");
    vi.spyOn(window, "confirm").mockReturnValue(true);
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    URL.createObjectURL = () => "blob:test";
    URL.revokeObjectURL = () => {};
    initialNextId = useProjects.getState().nextId;
  });
  afterAll(() => {
    clearActiveEditor(editor.view);
    editor.destroy();
    host.remove();
    clearSingleFiles();
    vi.restoreAllMocks();
  });

  /** A known situation: a note open in a split pane, a project active, nothing bookmarked. */
  function reset(): void {
    setRecentStorage(createMemoryStorage());
    useOverlay.getState().close();
    useShell.setState({ layout: initialLayout() });
    const d = useShell.getState().dispatch;
    d({ type: "splitPane", paneId: "pane-1", direction: "row" });
    d({ type: "openTab", path: singlePath(), title: "Test" });
    useShell.getState().updateSettings({ theme: "system", palette: "default" });
    useBookmarks.setState({ doc: emptyBookmarks() });
    useProjects.setState({ projects: [], activeId: null, nextId: initialNextId });
    useProjects.getState().create("Alpha");
  }
  /** Make a command's `when` true where the situation above is not enough. */
  const moreTabs = () => useShell.getState().dispatch({ type: "openTab", path: singlePath(), title: "Second" });
  const vaultOpen = () => vaultSession.use.setState({ phase: { phase: "open", info: { name: "V" } as VaultInfo } });
  const prepare: Record<string, () => void> = {
    // Closing goes back to the picker; with no worker in jsdom the core requests just fail.
    "vault:switch": vaultOpen,
    "vault:lock": () => vaultSession.use.setState({ phase: { phase: "open", info: { vaultId: "V", name: "V" } as VaultInfo }, unlocked: true }),
    "vault:export-zip": vaultOpen,
    "daily:open-today": vaultOpen,
    "daily:open-yesterday": vaultOpen,
    "daily:open-tomorrow": vaultOpen,
    "templates:insert": vaultOpen,
    "search:selection": () => {
      const { view } = editor;
      if (view.state.doc.length === 0) view.dispatch({ changes: { from: 0, insert: "grace" } });
      view.dispatch({ selection: { anchor: 0, head: view.state.doc.length } });
    },
    "app:next-tab": moreTabs,
    "app:previous-tab": moreTabs,
    "app:unbookmark-note": () => {
      const { layout } = useShell.getState();
      const pane = layout.root.type === "pane" ? layout.root : undefined;
      const path = (pane ?? findFirstTab())?.tabs[0]?.path;
      if (path) useBookmarks.getState().toggleFavourite(path);
    },
  };
  function findFirstTab() {
    const walk = (n: ReturnType<typeof useShell.getState>["layout"]["root"]): { tabs: { path: string }[] } | undefined =>
      n.type === "pane" ? (n.tabs.length ? n : undefined) : n.children.map((c) => walk(c)).find(Boolean);
    return walk(useShell.getState().layout.root);
  }

  it("registers the commands the app has", () => {
    const ids = allCommands().map((c) => c.id);
    for (const id of [
      "app:command-palette", "app:quick-switcher", "app:open-file", "app:save-file", "app:toggle-left-sidebar", "app:toggle-right-sidebar",
      "app:open-settings", "app:cycle-theme", "app:palette:default", "app:palette:rust", "app:palette:ocean", "app:palette:forest", "app:palette:rose", "app:split-right", "app:split-down", "app:close-pane", "app:close-tab", "app:open-paste-note",
      "app:bookmark-note", "app:unbookmark-note", "app:new-bookmark-group", "app:new-project", "app:project-show-all", "app:project-add-note",
      "editor:toggle-bold", "editor:toggle-live-preview", "table:add-row-below", "app:show-panel:files", "files:new-note", "files:new-folder", "files:rename", "files:delete", "files:reveal",
      "search:focus", "search:selection",
    ]) {
      expect(ids, id).toContain(id);
    }
  });

  it("names every table command the editor has", () => {
    expect(EDITOR_COMMANDS.filter((c) => c.id.startsWith("table:")).map((c) => c.id)).toEqual(tableCommandIds.map((c) => c.id));
  });

  it("shows each command in the palette, finds it by its name, and runs it", async () => {
    reset();
    const ids = allCommands().map((c) => c.id);
    expect(ids.length).toBeGreaterThan(50);
    for (const id of ids) {
      reset();
      prepare[id]?.();
      const command = allCommands().find((c) => c.id === id) as Command;
      expect(isAvailable(command), `${id} should be available in the test situation (add it to \`prepare\`)`).toBe(true);
      expect(searchCommands("").map((r) => r.command.id), `${id} listed with an empty query`).toContain(id);
      expect(searchCommands(command.name)[0]?.command.id, `${id} found by its own name`).toBe(id);
      await expect(runCommand(id), `${id} runs`).resolves.toBe(true);
      if (!command.noRecent) expect(recentCommandIds()[0]).toBe(id);
    }
  });

  it("shows the search panel with a hotkey, and searches for the selection", async () => {
    reset();
    expect(allCommands().find((c) => c.id === "search:focus")?.hotkey).toBe("Mod-Shift-f");
    await runCommand("search:focus");
    expect(useShell.getState().sidebars.left.activePanelId).toBe("search");
    expect(useShell.getState().sidebars.left.collapsed).toBe(false);
    expect(search.use.getState().focusPending).toBe(true);
    prepare["search:selection"]?.();
    const selected = editor.view.state.sliceDoc(0, Math.min(200, editor.view.state.doc.length)).replace(/\s+/g, " ").trim();
    await runCommand("search:selection");
    expect(search.use.getState().query).toBe(selected);
    search.reset();
  });

  it("runs commands with their effect", async () => {
    reset();
    const left = useShell.getState().sidebars.left.collapsed;
    await runCommand("app:toggle-left-sidebar");
    expect(useShell.getState().sidebars.left.collapsed).toBe(!left);
    await runCommand("app:cycle-theme");
    expect(useShell.getState().settings.theme).toBe("light");
    await runCommand("app:palette:rust");
    expect(useShell.getState().settings.palette).toBe("rust");
    expect(allCommands().find((c) => c.id === "app:palette:rust")?.name).toBe("Theme: Use Rust colours");
    await runCommand("app:bookmark-note");
    const path = findFirstTab()!.tabs[0]!.path;
    expect(isBookmarked(useBookmarks.getState().doc, path)).toBe(true);
    await runCommand("app:unbookmark-note");
    expect(isBookmarked(useBookmarks.getState().doc, path)).toBe(false);
    await runCommand("editor:toggle-bold");
    expect(editor.getText()).toContain("****");
    await runCommand("app:command-palette");
    expect(useOverlay.getState().open).toBe("palette");
    await runCommand("app:quick-switcher");
    expect(useOverlay.getState().open).toBe("switcher");
  });

  it("has no two commands on one hotkey in the same scope", () => {
    const seen = new Map<string, string>();
    for (const c of allCommands()) {
      if (!c.hotkey) continue;
      const k = `${c.scope ?? "app"}:${c.hotkey.toLowerCase()}`;
      expect(seen.get(k), `${c.id} and ${seen.get(k)} share ${c.hotkey}`).toBeUndefined();
      seen.set(k, c.id);
    }
  });
});

// ---- Keybindings that are not commands ---------------------------------------------------------

// Every source file as text, except tests and the generated Wasm package.
const SOURCES = import.meta.glob(["../**/*.{ts,tsx}", "!../**/*.test.{ts,tsx}", "!../core/pkg/**"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

/** Keys that edit text in context rather than run a named action; they have no command of their own. */
const CONTEXT_KEYS = new Set(["Tab", "Shift-Tab", "Enter", "Backspace", "ArrowDown", "ArrowUp"]);

describe("keymap bindings are commands", () => {
  beforeAll(() => {
    registerBuiltinPanels();
    registerAppCommands();
  });

  it("registers every `key: \"…\"` binding in the source as a command hotkey", () => {
    const hotkeys = new Set(allCommands().flatMap((c) => (c.hotkey ? [c.hotkey.toLowerCase()] : [])));
    const missing: string[] = [];
    for (const [file, text] of Object.entries(SOURCES)) {
      // A CodeMirror binding: `{ key: "Mod-b", run: …` or `{ key: "Mod-s", preventDefault: …`.
      for (const m of text.matchAll(/\bkey:\s*"([^"]+)"\s*,\s*(?:run|preventDefault)\b/g)) {
        const k = m[1]!;
        if (CONTEXT_KEYS.has(k) || hotkeys.has(k.toLowerCase())) continue;
        missing.push(`${file}: ${k}`);
      }
    }
    expect(Object.keys(SOURCES).length).toBeGreaterThan(50);
    expect(missing, "bindings with no registered command: register one in commands/").toEqual([]);
  });

  it("adds no window keydown listener outside commands/hotkeys.ts", () => {
    const offenders = Object.entries(SOURCES)
      .filter(([, text]) => /addEventListener\(\s*["']keydown["']/.test(text))
      .map(([f]) => f);
    expect(offenders).toEqual(["../commands/hotkeys.ts"].map((f) => f.replace("../commands/", "./")));
  });
});
