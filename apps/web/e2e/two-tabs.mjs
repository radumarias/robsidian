// Proves P1-01d's "Done when": two browser tabs edit one note in one OPFS vault and converge;
// when the leader tab closes, the other serves requests within 250 ms plus the open.
//
// Tab A opens a vault and leads it (it holds the vault's Web Lock and runs the core). Tab B
// opens the same vault and follows: its worker forwards to A over BroadcastChannel. Both type
// into one note at the same time, with real keystrokes, and must end with the same text holding
// both. Then A closes. B's worker gets the lock, starts a core with a new epoch, and its page
// opens the vault again. The worker records when the lock came, how long the open took, and
// when B's page got its first other reply; the test asserts that the time from closing A to
// that reply, less the open, is at most 250 ms. B types on, a third tab follows B and sees the
// same text. When the third tab reloads, B drops its old client (found by the tab's client
// lock). After B closes and the third tab reloads, the text is still there.
//
// Usage: pnpm --filter web build && node e2e/two-tabs.mjs
// Starts a vite preview itself unless E2E_URL is set (OPFS needs a secure context: 127.0.0.1
// is one). E2E_TAKEOVER_MS changes the 250 ms bound. Set E2E_SHOT=/path.png for a screenshot.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree, row } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4397;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const shot = process.env.E2E_SHOT;
const BOUND_MS = Number(process.env.E2E_TAKEOVER_MS ?? 250);
const NOTE = "Shared.md";

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const browser = await chromium.launch();
try {
  // One context is one browser profile: its tabs share OPFS, IndexedDB, Web Locks and
  // BroadcastChannel.
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const problems = [];
  const open = async () => {
    const page = await ctx.newPage();
    page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
    page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
    return page;
  };
  /** The relay's roles and takeover timings, from the page's core worker. */
  const relay = async (page) => {
    const worker = page.workers().find((w) => w.url().includes("worker"));
    assert.ok(worker, "the page has its core worker");
    return worker.evaluate(() => JSON.parse(JSON.stringify(self.robsidianRelay)));
  };
  const role = async (page) => Object.values((await relay(page)).roles)[0];
  const vaultId = (stats) => Object.keys(stats.roles)[0];
  const docText = (page) => page.evaluate(() => document.querySelector(".cm-content").cmTile.root.view.state.doc.toString());
  const editor = (page) => page.getByRole("textbox", { name: `Editing ${NOTE}` });
  /** The note is open, loaded from the core and every edit answered. */
  const synced = (page) => page.locator(".cm-editor[data-doc-sync='synced']").waitFor({ timeout: 15_000 });
  const until = async (check, what, pages) => {
    let last;
    for (let i = 0; i < 200; i++) {
      last = await Promise.all(pages.map(docText));
      if (check(last)) return last;
      await new Promise((r) => setTimeout(r, 50));
    }
    assert.fail(`${what}: ${JSON.stringify(last)}`);
  };
  const openNote = async (page) => {
    await page.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15_000 });
    await openFromTree(page, NOTE);
    await editor(page).waitFor();
    await synced(page);
  };

  // Tab A: a new vault with one note, and some text in it.
  const a = await open();
  await a.goto(url);
  await a.getByTestId("vault-picker").waitFor({ timeout: 15_000 });
  await a.getByLabel("Create your first vault").fill("Shared");
  await a.getByRole("button", { name: "Create vault" }).click();
  const tree = a.getByRole("tree", { name: "Files" });
  await tree.waitFor({ timeout: 15_000 });
  await tree.click({ button: "right", position: { x: 100, y: 390 } });
  await a.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
  const name = a.getByRole("textbox", { name: "Rename Untitled" });
  await name.fill("Shared");
  await name.press("Enter");
  await row(a, NOTE).waitFor();
  await openNote(a);
  await editor(a).click();
  await a.keyboard.type("middle");
  await synced(a);
  assert.equal(await role(a), "leader");

  // Tab B opens the same vault (the last one opened in this profile) and follows A.
  const b = await open();
  await b.goto(url);
  await openNote(b);
  assert.equal(await role(b), "follower", "the second tab follows");
  assert.equal(await docText(b), "middle", "the follower reads the note through the leader");

  // Both type at once: A at the end, B at the start, key by key.
  await editor(a).click();
  await a.keyboard.press("Control+End");
  await editor(b).click();
  await b.keyboard.press("Control+Home");
  await Promise.all([a.keyboard.type(" then A wrote this", { delay: 15 }), b.keyboard.type("B wrote this then ", { delay: 15 })]);
  const [both] = await until(([x, y]) => x === y && x.includes("A wrote this") && x.includes("B wrote this"), "the tabs converge", [a, b]);
  assert.equal(both, "B wrote this then middle then A wrote this");
  await synced(a);
  await synced(b);

  // A closes. B takes over: its worker gets the lock, starts a core, and B opens the vault again.
  const closedAt = Date.now();
  await a.close();
  let takeover;
  for (let i = 0; i < 200 && !takeover?.servedAt; i++) {
    takeover = (await relay(b)).takeovers[0];
    if (!takeover?.servedAt) await new Promise((r) => setTimeout(r, 25));
  }
  assert.ok(takeover?.servedAt, `the follower served nothing after the leader closed: ${JSON.stringify(takeover)}`);
  assert.equal(takeover.role, "leader");
  assert.equal(await role(b), "leader", "the follower leads now");
  const lockMs = takeover.at - closedAt;
  const servedMs = takeover.servedAt - closedAt;
  const takeoverMs = servedMs - takeover.openMs;
  console.log(
    `takeover: lock after ${lockMs} ms, vault open ${takeover.openMs} ms, first reply after ${servedMs} ms; ` +
      `${takeoverMs} ms plus the open (bound ${BOUND_MS} ms)`,
  );
  assert.ok(takeoverMs <= BOUND_MS, `takeover took ${takeoverMs} ms plus the open, over ${BOUND_MS} ms`);

  // B's editor works on: the note reopened in the new core, and an edit is applied there.
  await editor(b).click();
  await b.keyboard.press("Control+End");
  await b.keyboard.type(", and B went on");
  await synced(b);
  const final = "B wrote this then middle then A wrote this, and B went on";
  assert.equal(await docText(b), final);

  // A third tab follows B, the new leader, and sees the same text.
  const c = await open();
  await c.goto(url);
  await openNote(c);
  assert.equal(await role(c), "follower");
  assert.equal(await docText(c), final);
  assert.deepEqual((await relay(b)).clients, { [vaultId(await relay(b))]: 2 }, "B serves itself and C");
  // C reloads: its old worker dies, and B drops that client when C's client lock comes to it.
  await c.reload();
  await openNote(c);
  assert.equal(await docText(c), final);
  for (let i = 0; i < 100 && Object.values((await relay(b)).clients)[0] !== 2; i++) await new Promise((r) => setTimeout(r, 25));
  assert.equal(Object.values((await relay(b)).clients)[0], 2, "the reloaded tab's old client was dropped");

  // B closes too; C takes over. After a reload of C the text is still there, from OPFS.
  await b.close();
  await c.getByTestId("switch-vault").waitFor();
  for (let i = 0; i < 200 && (await role(c)) !== "leader"; i++) await new Promise((r) => setTimeout(r, 25));
  assert.equal(await role(c), "leader", "the third tab leads after the second closes");
  await c.reload();
  await openNote(c);
  assert.equal(await docText(c), final, "the converged text is in the vault");

  if (shot) await c.screenshot({ path: shot });
  assert.deepEqual(problems, []);
  console.log("PASS two-tabs: two browser tabs edit one note in one OPFS vault and converge; the follower takes over when the leader closes");
} finally {
  await browser.close();
  await server?.close();
}
