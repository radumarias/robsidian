// Proves the colour palettes: each can be picked from Settings (radio group, with the keyboard) and
// from the command palette, changes --accent and the page background, keeps working with light and
// dark, survives a reload, and picking `default` restores the original colours.
// Usage: pnpm --filter web build && node e2e/theme-palettes.mjs   (starts `vite preview` unless E2E_URL is set)
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4470; // not one of the other e2e scripts' ports: other worktrees run them too
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1", "--bypass-lock"], {
    stdio: process.env.E2E_DEBUG ? "inherit" : "ignore",
    detached: true,
  });
  let up = false;
  for (let i = 0; i < 100 && !up; i++) {
    try {
      up = (await fetch(url)).ok;
    } catch {
      /* not listening yet */
    }
    if (!up) await new Promise((r) => setTimeout(r, 200));
  }
  assert.ok(up, "vite preview did not start; run `pnpm --filter web build` first");
}

// Expected computed colours: [light accent, light page background, dark accent, dark page background].
const EXPECTED = {
  default: ["rgb(124, 92, 214)", "rgb(255, 255, 255)", "rgb(167, 139, 250)", "rgb(30, 30, 30)"],
  rust: ["rgb(183, 65, 14)", "rgb(253, 250, 246)", "rgb(240, 112, 60)", "rgb(29, 25, 23)"],
  ocean: ["rgb(11, 106, 134)", "rgb(246, 250, 252)", "rgb(79, 195, 220)", "rgb(17, 26, 33)"],
  forest: ["rgb(37, 111, 59)", "rgb(249, 251, 246)", "rgb(107, 207, 138)", "rgb(22, 28, 23)"],
  rose: ["rgb(184, 43, 87)", "rgb(255, 250, 251)", "rgb(244, 121, 156)", "rgb(31, 22, 24)"],
};
const NAMES = { default: "Default", rust: "Rust", ocean: "Ocean", forest: "Forest", rose: "Rose" };

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);
  await page.getByTestId("open-file").waitFor();

  const colours = () =>
    page.evaluate(() => ({
      accent: getComputedStyle(document.documentElement).getPropertyValue("--accent").trim(),
      bg: getComputedStyle(document.body).backgroundColor,
      attr: document.documentElement.getAttribute("data-palette"),
    }));
  // `--accent` is the custom property as written (hex); compare through the colour it resolves to.
  const resolved = (hex) => page.evaluate((h) => {
    const el = document.createElement("i");
    el.style.color = h;
    document.body.append(el);
    const c = getComputedStyle(el).color;
    el.remove();
    return c;
  }, hex);
  const expectColours = async (id, mode, what) => {
    const [la, lb, da, db] = EXPECTED[id];
    const got = await colours();
    assert.equal(await resolved(got.accent), mode === "dark" ? da : la, `${what}: ${id} ${mode} accent`);
    assert.equal(got.bg, mode === "dark" ? db : lb, `${what}: ${id} ${mode} background`);
    assert.equal(got.attr, id === "default" ? null : id, `${what}: data-palette`);
  };

  const openSettings = async () => {
    await page.keyboard.press("Control+,");
    await page.getByRole("heading", { name: "Settings" }).waitFor();
  };
  const closeSettings = async () => {
    await page.keyboard.press("Escape");
    await page.getByRole("heading", { name: "Settings" }).waitFor({ state: "detached" });
  };
  const runFromPalette = async (query) => {
    await page.keyboard.press("Control+p");
    await page.getByTestId("palette").waitFor();
    await page.getByTestId("palette-input").fill(query);
    await page.keyboard.press("Enter");
    await page.getByTestId("palette").waitFor({ state: "detached" });
  };
  const setThemeMode = async (mode) => {
    await openSettings();
    await page.locator(".settings select").first().selectOption(mode);
    await closeSettings();
  };

  // 0. A fresh profile: the default palette, the original colours, no attribute.
  await expectColours("default", "light", "fresh");

  // 1. Picking from Settings. The picker is a radio group of five, named by palette.
  await openSettings();
  const group = page.getByRole("group", { name: "Colours" });
  assert.deepEqual(await group.getByRole("radio").evaluateAll((r) => r.map((e) => e.value)), Object.keys(NAMES));
  assert.ok(await group.getByRole("radio", { name: "Default" }).isChecked(), "default is checked first");
  await closeSettings();

  for (const id of Object.keys(NAMES)) {
    await openSettings();
    await page.getByRole("radio", { name: NAMES[id] }).check();
    assert.ok(await page.getByRole("radio", { name: NAMES[id] }).isChecked());
    await closeSettings();
    await expectColours(id, "light", "settings");
  }

  // Keyboard: focus the checked radio and move with the arrow keys (rose -> default wraps around).
  await openSettings();
  await page.getByRole("radio", { name: "Rose" }).focus();
  await page.keyboard.press("ArrowRight");
  assert.ok(await page.getByRole("radio", { name: "Default" }).isChecked(), "arrow key moved to the next radio");
  await closeSettings();
  await expectColours("default", "light", "keyboard");

  // 2. Picking from the command palette.
  for (const id of ["rust", "ocean", "forest", "rose", "default"]) {
    await runFromPalette(`Theme: Use ${NAMES[id]} colours`);
    await expectColours(id, "light", "palette command");
  }
  // The commands are listed under their names.
  await page.keyboard.press("Control+p");
  await page.getByTestId("palette-input").fill("Theme: Use");
  const listed = await page.locator('[data-testid="palette"] .picker-name').allTextContents();
  for (const id of Object.keys(NAMES)) assert.ok(listed.includes(`Theme: Use ${NAMES[id]} colours`), `${id} listed: ${listed}`);
  await page.keyboard.press("Escape");

  // 3. Palette and light/dark are independent: every palette in forced dark, then forced light.
  await setThemeMode("dark");
  for (const id of Object.keys(NAMES)) {
    await runFromPalette(`Theme: Use ${NAMES[id]} colours`);
    await expectColours(id, "dark", "forced dark");
  }
  await setThemeMode("light");
  for (const id of Object.keys(NAMES)) {
    await runFromPalette(`Theme: Use ${NAMES[id]} colours`);
    await expectColours(id, "light", "forced light");
  }
  // Following the system: a dark system gets the dark variant of the chosen palette.
  await setThemeMode("system");
  await page.emulateMedia({ colorScheme: "dark" });
  for (const id of Object.keys(NAMES)) {
    await runFromPalette(`Theme: Use ${NAMES[id]} colours`);
    await expectColours(id, "dark", "system dark");
  }
  await page.emulateMedia({ colorScheme: "light" });
  await expectColours("rose", "light", "system light");

  // 4. The choice survives a reload, in light and in dark, and is applied before the app renders.
  await runFromPalette("Theme: Use Ocean colours");
  await page.waitForTimeout(400); // debounce of the stored settings
  await page.reload();
  await page.getByTestId("open-file").waitFor();
  await expectColours("ocean", "light", "after reload");
  await setThemeMode("dark");
  await page.waitForTimeout(400);
  await page.reload();
  await page.getByTestId("open-file").waitFor();
  await expectColours("ocean", "dark", "after reload (dark)");
  await openSettings();
  assert.ok(await page.getByRole("radio", { name: "Ocean" }).isChecked(), "the picker shows the stored palette");
  await closeSettings();

  // 5. Settings stored before palettes existed (and unknown palette names) read as the default.
  // Seeded into a fresh context before the app loads: the open page would write its own state back.
  for (const [label, palette] of [["migrated", undefined], ["unknown palette", "neon"]]) {
    const old = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
    await old.addInitScript(
      ([key, p]) => {
        const settings = { theme: "dark", fontSize: 15 };
        if (p) settings.palette = p;
        localStorage.setItem(key, JSON.stringify({ v: 1, settings }));
      },
      ["robsidian.shell.v1", palette],
    );
    const oldPage = await old.newPage();
    await oldPage.goto(url);
    await oldPage.getByTestId("open-file").waitFor();
    assert.equal(await oldPage.evaluate(() => document.documentElement.getAttribute("data-palette")), null, label);
    assert.equal(await oldPage.evaluate(() => getComputedStyle(document.body).backgroundColor), "rgb(30, 30, 30)", label);
    await old.close();
  }

  // 6. Default restores the original colours: the dark page background is rgb(30, 30, 30).
  await runFromPalette("Theme: Use Rust colours");
  await expectColours("rust", "dark", "before restore");
  await runFromPalette("Theme: Use Default colours");
  assert.equal((await colours()).bg, "rgb(30, 30, 30)");
  assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--bg-secondary").trim()), "#262626");

  assert.deepEqual(problems, []);
  console.log("PASS colour palettes: settings, palette commands, light/dark, reload, default restores the original colours");
} finally {
  await browser.close();
  if (server?.pid) process.kill(-server.pid);
}
