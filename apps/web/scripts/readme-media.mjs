// Captures the screenshots and GIFs the README shows, from the built web app.
//
//   pnpm --filter web build && node apps/web/scripts/readme-media.mjs
//
// Not part of the e2e chain: it asserts nothing about the app beyond "the thing I want to
// photograph is on screen", and it is run by .github/workflows/readme-media.yml on every push to
// main, which publishes the output to the orphan `media` branch (see apps/web/e2e/README.md).
//
// Environment:
//   OUT_DIR   where the files go (default `docs/media` at the repository root)
//   BASE_URL  an already running app; otherwise a `vite preview` of apps/web/dist is started
//   FFMPEG    the ffmpeg binary (default `ffmpeg`)
//   ONLY      comma separated scene names to run, for example `ONLY=editor,palette`
//
// Everything is drawn from the app's own CSS tokens (light and dark come from the browser's
// colour scheme), so a new theme needs no change here. The demo vault is made of the notes
// below, written through the core's worker protocol (the `?e2e` hook), so the index sees them
// as ordinary edits.
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const { chromium } = createRequire(import.meta.url)("playwright");
const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../..");
const OUT_DIR = resolve(process.env.OUT_DIR ?? join(root, "docs/media"));
const FFMPEG = process.env.FFMPEG ?? "ffmpeg";
const ONLY = process.env.ONLY ? new Set(process.env.ONLY.split(",")) : null;
const PORT = 4470;
// `localhost`, not 127.0.0.1: WebAuthn refuses an IP address as the relying party id, and the
// app offers passkeys only on localhost and the production host.
const base = process.env.BASE_URL ?? `http://localhost:${PORT}/`;
const VIEWPORT = { width: 1280, height: 800 };
const GIF_WIDTH = 960;
const GIF_FPS = 12;

mkdirSync(OUT_DIR, { recursive: true });
const work = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "readme-media-"));
const written = [];

// ---------------------------------------------------------------------------------------------
// The demo vault

const NOTES = {
  "Welcome.md": `A small vault to look around in. Everything here is a plain \`.md\` file.

- [[Projects/Robsidian launch|The launch plan]] is the main project
- [[Projects/Sync design]] explains how sync stays private
- [[Daily/2025-03-14]] is today's note
- [[Meetings/Kickoff]] has the decisions so far

> [!tip] Try it
> Press Ctrl+P for the command palette and Ctrl+O to jump to a note.

#welcome
`,

  "Projects/Robsidian launch.md": `The plan for the first public release. Owner: Ada. Design lives in [[Projects/Sync design]].

Notes stay plain **Markdown** that open in Obsidian, everything runs *on the device*, and sync is one servers *cannot* read.

## Checklist

- [x] Live Preview editor
- [x] Backlinks, tags and outline
- [x] Full-text search
- [ ] Desktop app
- [ ] End-to-end encrypted sync

## Timeline

| Phase | What | Status |
| --- | --- | --- |
| 1 | Web app | Done |
| 2 | Desktop | Next |
| 3 | On-device agent | Planned |

> [!note] Decision
> Notes are Yjs documents, so two devices can edit offline and merge cleanly. See [[Meetings/Kickoff]].

## How a note is saved

\`\`\`rust
fn save(note: &Note) -> Result<()> {
    let text = note.doc.to_markdown();
    fs::write(&note.path, text)?;
    Ok(())
}
\`\`\`

The merge cost grows with the edit, not the note: $O(\\log n)$ per insert, and

$$
\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}
$$

\`\`\`mermaid
flowchart LR
  A[Editor] --> B[Yjs update]
  B --> C[Core]
  C --> D[(Vault .md)]
\`\`\`

Tagged #project #launch
`,

  "Projects/Sync design.md": `Servers store and relay **ciphertext only**. No key, title or search index leaves the device.

## Keys

- Key wrapping with a post-quantum KEM
- Signatures from two schemes at once

## Open questions

- [ ] How do we show a lost device?
- [ ] Recovery phrase length

Part of [[Projects/Robsidian launch]]. Background in [[Ideas/Local-first]].

#project #crypto
`,

  "Ideas/Local-first.md": `The note is the source of truth, on your device. A server is a mailbox, not a database.

## Why

1. It works offline
2. It is fast
3. You own it

See [[Projects/Sync design]] and [[Projects/Robsidian launch]].

#idea
`,

  "Meetings/Kickoff.md": `Attendees: Ada, Grace, Linus

## Decisions

- Use Yjs for the document model, see [[Projects/Sync design]]
- Ship the web app first, then [[Projects/Robsidian launch|the desktop app]]

## Actions

- [ ] Ada: draft the sync protocol
- [x] Grace: set up the repository

#meeting #project
`,

  "Daily/2025-03-14.md": `## Today

- [x] Review the [[Projects/Sync design]] draft
- [ ] Write the launch announcement for [[Projects/Robsidian launch]]
- [ ] Reply to Grace

## Notes

Search should find a note by any word in it, even a word from a code block. Wrote a few ideas in [[Ideas/Local-first]].

#daily
`,
};

const TREE = () => `aside[aria-label="Left sidebar"]`;

// ---------------------------------------------------------------------------------------------
// Helpers

let server;
async function startServer() {
  if (process.env.BASE_URL) return;
  const { preview } = await import("vite");
  const webRoot = resolve(here, "..");
  process.chdir(webRoot);
  server = await preview({ root: webRoot, preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const url = (extra = {}) => {
  const u = new URL(base);
  u.searchParams.set("e2e", "1");
  for (const [k, v] of Object.entries(extra)) u.searchParams.set(k, v);
  return u.href;
};

/** A new browser context in the given colour scheme, optionally recording a video of every page. */
async function newContext(browser, { scheme = "light", video = false } = {}) {
  const dir = video ? mkdtempSync(join(work, "video-")) : null;
  const context = await browser.newContext({
    viewport: VIEWPORT,
    deviceScaleFactor: video ? 1 : 2,
    colorScheme: scheme,
    ...(video ? { recordVideo: { dir, size: VIEWPORT } } : {}),
  });
  context.setDefaultTimeout(20_000);
  return { context, dir };
}

/** Create the demo vault in the page's origin storage and fill it. Leaves the app on the tree. */
async function seedVault(page, { protect = false, name = "Demo" } = {}) {
  await page.goto(url());
  await page.getByTestId("vault-picker").waitFor();
  await page.locator("#vault-name").fill(name);
  const box = page.getByRole("checkbox", { name: /Protect with a passkey/ });
  if (!protect && (await box.count()) && (await box.isChecked())) await box.uncheck();
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  const files = Object.entries(NOTES).map(([path, text]) => ({ path, text }));
  await page.evaluate(async (files) => {
    const core = window.__robsidianCore;
    if (!core) throw new Error("the page has no test hook: load it with ?e2e");
    for (const dir of new Set(files.map((f) => f.path.split("/").slice(0, -1).join("/")).filter(Boolean))) {
      await core.request({ type: "createFolder", path: dir });
    }
    for (const f of files) await core.request({ type: "createNote", path: f.path, text: f.text });
  }, files);
  await page.reload();
  await page.getByRole("tree", { name: "Files" }).waitFor();
}

const row = (page, path) => page.locator(`${TREE()} [role="treeitem"][data-path="${path}"]`);

async function openNote(page, path) {
  const parts = path.split("/").slice(0, -1);
  for (let i = 1; i <= parts.length; i++) {
    const folder = row(page, parts.slice(0, i).join("/"));
    if ((await folder.getAttribute("aria-expanded")) === "false") await folder.click();
  }
  await row(page, path).click();
  await page.getByRole("textbox", { name: `Editing ${path}` }).waitFor();
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
}

/** Wait until the index has answered (panels fill after the core's first build). */
const settle = (page, ms = 600) => page.waitForTimeout(ms);

async function rightPanel(page, name) {
  await page.locator('[role="toolbar"][aria-label="Right sidebar panels"]').getByRole("button", { name, exact: true }).click();
  await page.getByRole("heading", { name, exact: true, level: 2 }).waitFor();
}

async function waitForMermaid(page) {
  await page.locator(".cm-mermaid svg, .cm-editor svg[id^='mermaid'], .cm-editor [class*='mermaid'] svg").first().waitFor({ timeout: 15_000 }).catch(() => {});
}

/** Click into an empty part of the editor and move the caret to the very top, out of any block. */
async function parkCaret(page) {
  await page.getByRole("textbox", { name: /^Editing / }).click();
  await page.keyboard.press("Control+Home");
}

/** Scroll the open note so the line containing `text` is at the top of the editor. */
async function scrollToText(page, text) {
  await page.evaluate((text) => {
    const line = [...document.querySelectorAll(".cm-line")].find((l) => l.textContent.includes(text));
    line?.scrollIntoView({ block: "start" });
  }, text);
  await page.waitForTimeout(500);
}

/** Open every folder of the tree. */
async function expandTree(page) {
  for (const dir of ["Daily", "Ideas", "Meetings", "Projects"]) {
    const folder = row(page, dir);
    if ((await folder.getAttribute("aria-expanded")) === "false") await folder.click();
  }
  await page.evaluate(() => document.activeElement?.blur());
}

async function shot(page, name) {
  const file = join(OUT_DIR, `${name}.png`);
  await page.screenshot({ path: file });
  written.push(file);
  console.log(`  ${name}.png`);
}

/** Convert a recorded video into a GIF: skip `from` ms, keep `len` ms, 12 fps, 960 px wide. */
function toGif(video, name, fromMs, lenMs) {
  const file = join(OUT_DIR, `${name}.gif`);
  const ss = ["-ss", (fromMs / 1000).toFixed(2), "-t", (lenMs / 1000).toFixed(2)];
  const vf = `fps=${GIF_FPS},scale=${GIF_WIDTH}:-1:flags=lanczos`;
  const palette = join(work, `${name}-palette.png`);
  execFileSync(FFMPEG, ["-y", "-v", "error", ...ss, "-i", video, "-vf", `${vf},palettegen=max_colors=96:stats_mode=diff`, palette]);
  execFileSync(FFMPEG, ["-y", "-v", "error", ...ss, "-i", video, "-i", palette, "-lavfi", `${vf}[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle`, "-loop", "0", file]);
  written.push(file);
  console.log(`  ${name}.gif (${(statSync(file).size / 1024).toFixed(0)} KB)`);
}

/**
 * Record one GIF scene: a fresh page in a recording context that already holds the demo vault.
 * `scene(page, mark)` calls `mark()` when the interesting part starts and `await page.close()` is
 * done here, which flushes the video.
 */
async function recordGif(browser, name, scene, { scheme = "light" } = {}) {
  const { context, dir } = await newContext(browser, { scheme, video: true });
  try {
    const setup = await context.newPage();
    await seedVault(setup);
    await setup.close();
    const page = await context.newPage();
    const t0 = Date.now();
    await page.goto(url());
    await page.getByRole("tree", { name: "Files" }).waitFor();
    let start = 0;
    let end = 0;
    const mark = { start: () => (start = Date.now() - t0), stop: () => (end = Date.now() - t0) };
    await scene(page, mark);
    if (!end) end = Date.now() - t0;
    const video = await page.video().path();
    await page.close();
    await context.close();
    toGif(video, name, start, Math.min(end - start, 8000));
  } finally {
    await context.close().catch(() => {});
  }
}

const wanted = (name) => !ONLY || ONLY.has(name);
const problems = [];
const watch = (page) => {
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
};

// ---------------------------------------------------------------------------------------------
// Scenes

/** Screenshots of the vault in one colour scheme. */
async function stills(browser, scheme) {
  const { context } = await newContext(browser, { scheme });
  const page = await context.newPage();
  watch(page);
  await seedVault(page);

  // The editor with Live Preview.
  await openNote(page, "Projects/Robsidian launch.md");
  await waitForMermaid(page);
  await parkCaret(page);
  await settle(page, 800);
  await expandTree(page);
  if (wanted("editor")) await shot(page, `editor-${scheme}`);
  await scrollToText(page, "How a note is saved");
  await waitForMermaid(page);
  if (wanted("editor-blocks")) await shot(page, `editor-blocks-${scheme}`);
  await scrollToText(page, "Robsidian launch");

  // Backlinks of a note several others link to, with the outline and tags beside it.
  await openNote(page, "Projects/Sync design.md");
  await rightPanel(page, "Backlinks");
  await settle(page);
  if (wanted("backlinks")) await shot(page, `backlinks-${scheme}`);
  await rightPanel(page, "Outline");
  await settle(page, 300);
  if (wanted("outline")) await shot(page, `outline-${scheme}`);
  await rightPanel(page, "Tags");
  await settle(page, 300);
  if (wanted("tags")) await shot(page, `tags-${scheme}`);

  // Search with results.
  await openNote(page, "Projects/Robsidian launch.md");
  await page.keyboard.press("Control+Shift+F");
  const input = page.getByRole("combobox", { name: "Search the vault" });
  await input.waitFor();
  await input.fill("sync");
  await page.waitForFunction(() => document.querySelector("#search-results")?.dataset.answered === "sync");
  await settle(page, 400);
  if (wanted("search")) await shot(page, `search-${scheme}`);

  // The command palette and the quick switcher.
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await rightPanel(page, "Outline");
  await page.keyboard.press("Control+p");
  await page.getByTestId("palette").waitFor();
  await settle(page, 300);
  if (wanted("palette")) await shot(page, `palette-${scheme}`);
  await page.keyboard.press("Escape");
  await page.getByTestId("palette").waitFor({ state: "detached" });
  await page.keyboard.press("Control+o");
  await page.getByTestId("switcher").waitFor();
  await page.keyboard.type("sync");
  await settle(page, 300);
  if (wanted("switcher")) await shot(page, `switcher-${scheme}`);
  await context.close();
}

/** The lock screen of a vault protected with a passkey (a CDP virtual authenticator with PRF). */
async function lockScreen(browser, scheme) {
  const { context } = await newContext(browser, { scheme });
  const page = await context.newPage();
  watch(page);
  const cdp = await context.newCDPSession(page);
  await cdp.send("WebAuthn.enable", { enableUI: false });
  const { authenticatorId } = await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, hasPrf: true },
  });
  await page.goto(url());
  await page.getByTestId("vault-picker").waitFor();
  await page.locator("#vault-name").fill("Private notes");
  const protect = page.getByRole("checkbox", { name: /Protect with a passkey/ });
  if (!(await protect.count())) throw new Error(`passkeys are not offered on ${new URL(base).hostname}: use localhost`);
  await protect.check();
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByTestId("protect-vault").waitFor();
  if (wanted("lock-setup")) await shot(page, `passkey-setup-${scheme}`);
  await page.getByRole("button", { name: "Create passkey" }).click();
  const list = page.getByTestId("recovery-phrase");
  await list.waitFor();
  const words = await list.locator(".recovery-word").allTextContents();
  await page.getByRole("checkbox", { name: "I saved it" }).check();
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  const inputs = page.locator(".recovery-check input");
  await inputs.first().waitFor();
  const labels = await page.locator(".recovery-check label").allTextContents();
  for (let i = 0; i < 3; i++) await inputs.nth(i).fill(words[Number(/Word (\d+)/.exec(labels[i])[1]) - 1]);
  await page.getByRole("button", { name: "Finish" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  // The lock screen asks for the passkey by itself on a page load; failing user verification
  // makes that attempt fail silently, so the screen stays for the shot.
  await cdp.send("WebAuthn.setUserVerified", { authenticatorId, isUserVerified: false });
  await page.reload();
  await page.getByTestId("lock-screen").waitFor();
  await settle(page, 1200);
  if (wanted("lock")) await shot(page, `lock-${scheme}`);
  await context.close();
}

/** GIF 1: typing Markdown and watching Live Preview turn it into a document. */
async function typingGif(browser) {
  await recordGif(browser, "live-preview-typing", async (page, mark) => {
    await page.keyboard.press("Control+o");
    await page.getByTestId("switcher").waitFor();
    await page.keyboard.type("Ideas/Reading list");
    await page.keyboard.press("Shift+Enter");
    await page.getByRole("textbox", { name: /^Editing Ideas\/Reading list/ }).waitFor();
    await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
    await page.getByRole("textbox", { name: /^Editing / }).click();
    mark.start();
    const type = async (s, delay = 22) => page.keyboard.type(s, { delay });
    const beat = () => page.waitForTimeout(350);
    // The editor continues lists and quotes on Enter, and two Enters leave them.
    await type("## Why\n\n");
    await beat();
    await type("Notes for **local-first** software and *CRDTs*.\n\n");
    await beat();
    await type("- [ ] Yjs internals\nThe sync design\n\n\n");
    await beat();
    await type("> [!tip] Start here\nRead [[Projects/Sync design]] first.\n\n\n");
    await beat();
    await type("Energy: $E = mc^2$, and `inline code`.\n");
    await page.waitForTimeout(1800);
  });
}

/** GIF 2: follow a wikilink, then look at the backlinks of the note you land on. */
async function linksGif(browser) {
  await recordGif(browser, "wikilinks-backlinks", async (page, mark) => {
    await openNote(page, "Projects/Robsidian launch.md");
    await parkCaret(page);
    await page.waitForTimeout(500);
    mark.start();
    await page.waitForTimeout(900);
    const link = page.locator(".cm-lp-wikilink").filter({ hasText: "Sync design" }).first();
    await link.hover();
    await page.waitForTimeout(900);
    await link.click({ modifiers: ["Control"] });
    await page.getByRole("textbox", { name: "Editing Projects/Sync design.md" }).waitFor();
    await page.waitForTimeout(700);
    await rightPanel(page, "Backlinks");
    await page.waitForTimeout(2200);
    await rightPanel(page, "Outline");
    await page.waitForTimeout(1500);
  });
}

/** GIF 3: the command palette and the quick switcher. */
async function paletteGif(browser) {
  await recordGif(browser, "palette-switcher", async (page, mark) => {
    await openNote(page, "Welcome.md");
    await page.waitForTimeout(400);
    mark.start();
    await page.waitForTimeout(500);
    await page.keyboard.press("Control+p");
    await page.getByTestId("palette").waitFor();
    await page.getByTestId("palette-input").pressSequentially("split", { delay: 140 });
    await page.waitForTimeout(900);
    await page.keyboard.press("Enter");
    await page.waitForTimeout(900);
    await page.keyboard.press("Control+o");
    await page.getByTestId("switcher").waitFor();
    await page.keyboard.type("kick", { delay: 150 });
    await page.waitForTimeout(800);
    await page.keyboard.press("Enter");
    await page.waitForTimeout(1500);
  });
}

// ---------------------------------------------------------------------------------------------

const gitSha = () => {
  if (process.env.GITHUB_SHA) return process.env.GITHUB_SHA;
  try {
    return execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
  } catch {
    return null;
  }
};

await startServer();
const browser = await chromium.launch();
try {
  const GIFS = ["live-preview-typing", "wikilinks-backlinks", "palette-switcher"];
  if (!ONLY || [...ONLY].some((n) => !GIFS.includes(n))) {
    for (const scheme of ["light", "dark"]) {
      console.log(`stills (${scheme})`);
      await stills(browser, scheme);
      await lockScreen(browser, scheme);
    }
  }
  console.log("gifs");
  if (wanted("live-preview-typing")) await typingGif(browser);
  if (wanted("wikilinks-backlinks")) await linksGif(browser);
  if (wanted("palette-switcher")) await paletteGif(browser);
} finally {
  await browser.close();
  await server?.close();
  rmSync(work, { recursive: true, force: true });
}

if (problems.length) console.warn(`page problems:\n${[...new Set(problems)].join("\n")}`);
const files = written.map((f) => ({ name: f.slice(OUT_DIR.length + 1), bytes: statSync(f).size })).sort((a, b) => a.name.localeCompare(b.name));
writeFileSync(
  join(OUT_DIR, "manifest.json"),
  `${JSON.stringify({ commit: gitSha(), generated: new Date().toISOString(), viewport: VIEWPORT, files }, null, 2)}\n`,
);
console.log(`${files.length} files in ${OUT_DIR}`);
