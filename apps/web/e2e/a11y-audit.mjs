// P5-09a's check (docs/design/hardening.md): an automated accessibility audit with axe-core over the
// main screens, in light and in dark, that fails on any violation of the WCAG 2.1 A and AA rules.
// Screens: the first-run vault picker, the open vault with a note in the editor, every built-in panel
// in the left and the right sidebar, the command palette, the quick switcher, settings (with an error
// report shown), the "something went wrong" notice and the vault delete dialog. It also checks that
// dialogs and panels can be reached and left with the keyboard.
// Usage: pnpm build && node e2e/a11y-audit.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const { AxeBuilder } = require("@axe-core/playwright");
const PORT = 4480; // not one of the other e2e scripts' ports: other worktrees run them too
const base = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

// WCAG 2.1 A and AA, and nothing else: best-practice rules are advice, not conformance. No rule is disabled.
// `color-contrast` runs, in both themes.
const TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"];
const DISABLED_RULES = []; // keep empty; a rule listed here needs a comment saying why and a line in docs/design/hardening.md

const browser = await chromium.launch();
const failures = [];
let screens = 0;

async function audit(page, name, theme) {
  // Let animations and async renders settle before reading the page.
  await page.waitForTimeout(150);
  const results = await new AxeBuilder({ page }).withTags(TAGS).disableRules(DISABLED_RULES).analyze();
  screens++;
  for (const v of results.violations) {
    const nodes = v.nodes.map((n) => `      ${n.target.join(" ")}\n        ${n.failureSummary?.split("\n").join("\n        ")}`).join("\n");
    failures.push(`[${theme}] ${name}: ${v.id} (${v.impact}): ${v.help}\n${nodes}`);
  }
}

try {
  for (const theme of ["light", "dark"]) {
    // 1. First run: a fresh profile, no vault yet. The picker with its create form.
    {
      const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: theme });
      const page = await ctx.newPage();
      page.setDefaultTimeout(20_000);
      await page.goto(base);
      await page.getByRole("heading", { name: "Robsidian" }).waitFor();
      const input = page.getByLabel("Create your first vault");
      await input.waitFor();
      await audit(page, "first run (vault picker)", theme);
      // Keyboard only: Tab reaches the name field and the Create button, Enter creates the vault.
      await page.keyboard.press("Tab");
      assert.ok(await input.evaluate((el) => el === document.activeElement), "the vault name field is first in the tab order");
      await page.keyboard.press("Tab");
      assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Create vault");
      await page.keyboard.press("Enter");
      await page.getByTestId("open-file").waitFor();
      await page.locator('aside[aria-label="Left sidebar"]').waitFor();

      // The vault list with a delete confirmation, after a reload.
      await page.getByTestId("switch-vault").click();
      await page.getByTestId("vault-picker").waitFor();
      await audit(page, "vault picker with a vault", theme);
      await page.getByRole("button", { name: "Delete My vault" }).click();
      const dialog = page.getByRole("alertdialog");
      await dialog.waitFor();
      assert.ok(await dialog.getByRole("button", { name: "Cancel" }).evaluate((el) => el === document.activeElement), "the delete dialog takes focus");
      await audit(page, "delete vault dialog", theme);
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "detached" });
      await ctx.close();
    }

    // 2. The sample vault: a note in the editor, every panel, the overlays and settings.
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: theme });
    const page = await ctx.newPage();
    page.setDefaultTimeout(20_000);
    const problems = [];
    page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
    await page.goto(new URL("?vault=sample&e2e", base).href);
    await page.getByTestId("open-file").waitFor();
    const paths = await page.locator('aside[aria-label="Left sidebar"] [role="treeitem"]').evaluateAll((els) => els.map((e) => e.dataset.path));
    assert.ok(paths.length > 0, "the sample vault has files");
    const note = paths.find((p) => p.endsWith(".md")) ?? paths[0];
    await openFromTree(page, note);
    await page.locator(".cm-content").first().waitFor();
    await audit(page, "vault open with a note", theme);

    // The other colour palettes: the shell with the command palette open (the tinted selected row) and the sidebar panels' text.
    for (const id of ["rust", "ocean", "forest", "rose"]) {
      await page.evaluate((p) => document.documentElement.setAttribute("data-palette", p), id);
      await audit(page, `palette ${id}: vault open with a note`, theme);
      await page.keyboard.press("Control+p");
      await page.getByTestId("palette").waitFor();
      await audit(page, `palette ${id}: command palette`, theme);
      await page.keyboard.press("Escape");
      await page.getByTestId("palette").waitFor({ state: "detached" });
    }
    await page.evaluate(() => document.documentElement.removeAttribute("data-palette"));

    // Every built-in panel, on its own side, through the ribbon buttons.
    for (const side of ["Left", "Right"]) {
      const ribbon = page.getByRole("toolbar", { name: `${side} sidebar panels` });
      const names = await ribbon.getByRole("button", { pressed: false }).evaluateAll((bs) => bs.map((b) => b.getAttribute("aria-label")));
      const all = names.concat(await ribbon.getByRole("button", { pressed: true }).evaluateAll((bs) => bs.map((b) => b.getAttribute("aria-label"))));
      assert.ok(all.length >= 5, `${side} ribbon lists panels: ${all}`);
      for (const label of all) {
        if (/^(Show|Hide) /.test(label)) continue;
        const btn = ribbon.getByRole("button", { name: label, exact: true });
        // Keyboard: focus the ribbon button and press Enter.
        if (await page.getByRole("complementary", { name: `${side} sidebar` }).count() === 0) await ribbon.getByRole("button", { name: new RegExp(`^Show ${side.toLowerCase()} sidebar`) }).click();
        await btn.focus();
        await page.keyboard.press("Enter");
        assert.equal(await btn.getAttribute("aria-pressed"), "true", `${side} panel ${label} opens from the keyboard`);
        await audit(page, `${side.toLowerCase()} sidebar: ${label}`, theme);
      }
    }

    // The command palette and the quick switcher: a labelled dialog, focus in the field, Escape closes and gives focus back.
    for (const [keys, testId, label] of [["Control+p", "palette", "Command palette"], ["Control+o", "switcher", "Quick switcher"]]) {
      await page.locator(".cm-content").first().focus();
      await page.keyboard.press(keys);
      const dlg = page.getByTestId(testId);
      await dlg.waitFor();
      assert.ok(await dlg.getByRole("combobox").evaluate((el) => el === document.activeElement), `${label} takes focus`);
      await page.keyboard.type("a");
      await audit(page, label, theme);
      await page.keyboard.press("Escape");
      await dlg.waitFor({ state: "detached" });
      assert.ok(await page.evaluate(() => !!document.activeElement?.closest(".cm-editor")), `${label} gives the focus back to the editor: ${await page.evaluate(() => document.activeElement?.outerHTML.slice(0, 120))}`);
    }

    // An error: a core error quoting the note's path, as an unhandled rejection; the notice and the report in settings.
    await page.evaluate(() => {
      const core = window.__robsidianCore;
      void core.request({ type: "readText", id: "00000000-0000-0000-0000-000000000000" });
    });
    await page.getByTestId("error-notice").waitFor();
    await audit(page, "error notice", theme);
    await page.getByRole("button", { name: "View report" }).click();

    // Settings: a modal dialog, with the report; Escape closes it.
    const settings = page.getByRole("dialog", { name: "Settings" });
    await settings.waitFor();
    await page.getByTestId("error-report-text").waitFor();
    await audit(page, "settings with an error report", theme);
    await page.keyboard.press("Escape");
    await settings.waitFor({ state: "detached" });
    await page.keyboard.press("Control+,");
    await settings.waitFor();
    await page.getByRole("button", { name: "Clear" }).click();
    await audit(page, "settings", theme);
    await page.keyboard.press("Escape");
    assert.ok(problems.length === 0 || problems.every((p) => /readText|notFound|invalid/i.test(p)), problems.join("\n"));
    await ctx.close();
  }
  if (failures.length) {
    console.error(`${failures.length} accessibility violation(s):\n${failures.join("\n")}`);
    process.exitCode = 1;
  } else {
    console.log(`PASS accessibility audit: ${screens} screens x WCAG 2.1 A/AA with axe-core, no violation (light and dark)`);
  }
} finally {
  await browser.close();
  await server?.close();
}
