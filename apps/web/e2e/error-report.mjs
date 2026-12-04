// P5-09a's check (docs/design/hardening.md): an error report holds no note content. A note with a
// distinctive title, path and text is open in the editor; errors that quote all three are thrown (a core
// error that names the note's path, a script error whose message is the note's text, a rejection with the text
// as its reason); the report the user reads in Settings is then searched for every one of those strings.
// It also checks the report has the allow-listed fields, that it is not stored, and that nothing is sent anywhere.
// Usage: pnpm build && node e2e/error-report.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4481; // not one of the other e2e scripts' ports: other worktrees run them too
const base = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const TITLE = "Dentist appointment for Marigold";
const PATH = `Journal/${TITLE}.md`;
const BODY = "zebra-quartz-7731 my secret diary entry";
const TYPED = "quokka-lantern-4408";
const LEAKS = [TITLE, PATH, BODY, TYPED, "Marigold", "zebra", "quartz", "diary", "Journal", "quokka", "lantern"];

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await ctx.newPage();
  page.setDefaultTimeout(20_000);
  const origin = new URL(base).origin;
  const outside = [];
  page.on("request", (r) => {
    const u = r.url();
    if (!u.startsWith(origin) && !u.startsWith("data:") && !u.startsWith("blob:")) outside.push(u);
  });
  await page.goto(new URL("?e2e", base).href);
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByTestId("open-file").waitFor();

  // A note with the distinctive path and text, open in the editor, with more text typed into it.
  await page.evaluate(([path, text]) => window.__robsidianCore.request({ type: "createNote", path, text }), [PATH, BODY]);
  await openFromTree(page, PATH);
  await page.locator(".cm-content").first().click();
  await page.keyboard.type(` ${TYPED}`);
  assert.ok((await page.locator(".cm-content").first().innerText()).includes(TYPED), "the note is open in the editor");
  assert.equal(await page.getByTestId("error-notice").count(), 0, "no report before an error");

  // Errors that quote the note.
  const quoted = await page.evaluate(
    async ([path, text, typed, title]) => {
      const core = window.__robsidianCore;
      // A core error naming the note's path: the error itself leaks it.
      let message = "";
      try {
        await core.request({ type: "createNote", path, text });
      } catch (e) {
        message = e.message + JSON.stringify(e.error);
      }
      // The same, left unhandled; a script error with the note as its message; a rejection with the text as reason.
      setTimeout(() => void core.request({ type: "createNote", path, text }), 0);
      setTimeout(() => {
        throw Object.assign(new TypeError(`cannot render "${title}": ${text} ${typed}`), { path, text });
      }, 0);
      setTimeout(() => void Promise.reject(text + typed), 0);
      return message;
    },
    [PATH, BODY, TYPED, TITLE],
  );
  assert.ok(quoted.includes("Marigold"), `the core error does name the note, so the test means something: ${quoted}`);

  const notice = page.getByTestId("error-notice");
  await notice.waitFor();
  await page.getByRole("button", { name: "View report" }).click();
  const textarea = page.getByTestId("error-report-text");
  await textarea.waitFor();
  const text = await textarea.inputValue();

  // The report has the allow-listed fields and the three errors.
  const reports = text.split(/\n(?=\{)/).map((r) => JSON.parse(r));
  assert.ok(reports.length >= 3, `three reports: ${reports.length}`);
  const FIELDS = ["appVersion", "code", "date", "errorName", "frames", "kind", "origin", "platform", "reportVersion", "retryable", "source"];
  for (const r of reports) {
    assert.deepEqual(Object.keys(r).sort(), FIELDS);
    assert.match(r.appVersion, /^\d+\.\d+\.\d+/);
    assert.equal(r.platform, "linux");
    assert.match(r.date, /^\d{4}-\d{2}-\d{2}$/);
  }
  assert.ok(reports.some((r) => r.origin === "core" && r.kind === "alreadyExists"), "the core error is there by kind");
  assert.ok(reports.some((r) => r.origin === "script" && r.errorName === "TypeError" && r.source === "error"), "the script error is there by class");
  assert.ok(reports.some((r) => r.source === "unhandledrejection" && r.origin === "script"), "the rejection is there");
  assert.ok(reports.some((r) => r.frames.some((f) => /^[\w-]+\.js$/.test(f.file) && f.line > 0)), "a stack frame names a bundle file and line");

  // No note text, title, path or typed text anywhere in it, and none in what the page stored.
  for (const leak of LEAKS) assert.ok(!text.includes(leak), `the report holds ${JSON.stringify(leak)}`);
  const stored = await page.evaluate(() => JSON.stringify({ ...localStorage }));
  assert.ok(!stored.includes('"errorName"') && !stored.includes("frames"), "the report is not stored");

  // Copy: the clipboard gets the same text. Clear: the report is gone.
  await ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin });
  await page.getByRole("button", { name: "Copy report" }).click();
  await page.getByRole("status").filter({ hasText: "Copied" }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), text);
  await page.getByRole("button", { name: "Clear" }).click();
  await page.getByTestId("error-reports-empty").waitFor();

  // Nothing was sent: no request left the origin.
  assert.deepEqual(outside, [], "no request left the app's origin");
  console.log(`PASS error report: ${reports.length} reports for errors that quote a note's title, path and text hold none of it; allow-listed fields only; kept in memory; nothing sent`);
} finally {
  await browser.close();
  await server?.close();
}
