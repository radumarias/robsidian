// Checks P1-06a's "A 10,000-line note scrolls smoothly": loads a generated 10,000-line note of
// mixed Markdown into the editor, scrolls it top to bottom in fixed steps, one step per
// frame, and reports frame times, long tasks and the Live Preview plugin's build times. Then
// it does the same in source mode as a baseline, and types a few characters to time edits.
//
// Usage: pnpm --filter web build && node e2e/live-preview-perf.mjs
// Starts `vite preview` itself unless E2E_URL is set. PERF_STEP sets the pixels per frame
// (default 120, a quick wheel or trackpad fling at 60 Hz). PERF_CPU_SLOWDOWN=4 runs the page
// on a CPU throttled 4 times, to stand in for a slower machine. PERF_JSON=/path.json writes
// the numbers.
//
// Frame time is the main thread's work per frame: from the frame's start to a message posted
// in it, which runs after the frame's rendering. Frame intervals are capped by vsync at
// 16.7 ms, so they are reported only as dropped frames (an interval over 1.5 frames).
// Fails when the Live Preview p95 frame time is 16.7 ms or more. Numbers from a container
// are not the reference laptop's; run it there for the row's sign-off.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { writeFileSync } from "node:fs";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4177;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const STEP = Number(process.env.PERF_STEP ?? 120);
const SLOWDOWN = Number(process.env.PERF_CPU_SLOWDOWN ?? 1);
const BUDGET_MS = 1000 / 60;
const LINES = 10_000;

/** A note of exactly `LINES` lines that uses most of what Live Preview will render. */
function bigNote() {
  const out = ["# A long note", ""];
  for (let i = 0; out.length < LINES; i++) {
    out.push(
      `## Section ${i}`,
      "",
      `Paragraph ${i} with *emphasis*, **strong text**, \`inline code\`, a [link](https://example.com/${i}), a [[Wiki link ${i}|alias]] and ~~struck~~ words, long enough that it wraps onto a second line in the editor column at the usual width.`,
      "",
      "- item one with **bold**",
      "- item two with *italic*",
      "\t- nested item",
      `- [ ] task ${i}`,
      "- [x] done task",
      "",
      "> A quote with *emphasis*",
      "> and a second line",
      "",
      "```js",
      `const value = ${i};`,
      "console.log(value * 2);",
      "```",
      "",
      "| Column | Value | Note |",
      "|---|---|---|",
      `| row ${i} | **${i * 2}** | *ok* |`,
      "",
      `### Sub ${i} with inline math $x^${i % 9}$ and ==highlight==`,
      "1. first",
      "2. second",
      "",
    );
  }
  out.length = LINES;
  out[LINES - 1] = "The last line.";
  return out.join("\n");
}

const stats = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const q = (p) => (s.length ? s[Math.min(s.length - 1, Math.floor(p * s.length))] : 0);
  const r = (x) => Math.round(x * 100) / 100;
  return { n: s.length, p50: r(q(0.5)), p95: r(q(0.95)), p99: r(q(0.99)), max: r(s.at(-1) ?? 0) };
};

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], {
    stdio: "ignore",
    detached: true,
  });
  let up = false;
  for (let i = 0; i < 50 && !up; i++) {
    try {
      up = (await fetch(url)).ok;
    } catch {
      await new Promise((r) => setTimeout(r, 200));
    }
  }
  assert.ok(up, "vite preview did not start; run `pnpm --filter web build` first");
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  if (SLOWDOWN > 1) {
    const cdp = await ctx.newCDPSession(page);
    await cdp.send("Emulation.setCPUThrottlingRate", { rate: SLOWDOWN });
  }
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.addInitScript(() => {
    // The plugin pushes each build's duration here (TIMINGS_GLOBAL in livepreview/plugin.ts).
    window.__robsidianLivePreviewTimings = [];
    window.__longTasks = [];
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) window.__longTasks.push(e.duration);
    }).observe({ type: "longtask", buffered: true });
    // Frames whose work took over 50 ms, where Chromium reports them.
    window.__longFrames = [];
    try {
      new PerformanceObserver((list) => {
        for (const e of list.getEntries()) window.__longFrames.push(e.duration);
      }).observe({ type: "long-animation-frame", buffered: true });
    } catch {
      /* not supported */
    }
  });
  await page.goto(url);
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await page.locator('[role="treeitem"][data-path="Welcome.md"]').click();
  await page.locator(".cm-content").waitFor();

  // Load the note through the editor's own view (see e2e/editor.mjs for `cmTile`).
  const note = bigNote();
  const loadMs = await page.evaluate((text) => {
    const view = document.querySelector(".cm-content").cmTile.root.view;
    const t0 = performance.now();
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text }, selection: { anchor: 0 } });
    return performance.now() - t0;
  }, note);
  assert.equal(await page.evaluate(() => document.querySelector(".cm-content").cmTile.root.view.state.doc.lines), LINES);
  // Let the background parse finish and the page settle.
  await page.waitForTimeout(1500);

  /** Scroll top to bottom, one step per animation frame; returns frame intervals and counters. */
  const scrollPass = () =>
    page.evaluate(async (step) => {
      const scroller = document.querySelector(".cm-scroller");
      scroller.scrollTop = 0;
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      window.__robsidianLivePreviewTimings.length = 0;
      window.__longTasks.length = 0;
      window.__longFrames.length = 0;
      const frames = [];
      const work = [];
      // A message posted from a frame callback is handled after that frame's rendering
      // (CodeMirror's measure and update, our plugin, style, layout, paint), so its arrival
      // minus the frame's start time is the main thread's work for the frame.
      const channel = new MessageChannel();
      let frameStart = 0;
      channel.port1.onmessage = () => work.push(performance.now() - frameStart);
      const started = performance.now();
      let last = started;
      let atBottom = 0;
      await new Promise((resolve) => {
        const tick = (now) => {
          frames.push(now - last);
          last = now;
          frameStart = now;
          channel.port2.postMessage(0);
          const max = scroller.scrollHeight - scroller.clientHeight;
          if (scroller.scrollTop >= max - 1) atBottom++;
          // A few frames at the bottom, so the last viewport change is measured too.
          if (atBottom > 10) return resolve();
          scroller.scrollTop = Math.min(max, scroller.scrollTop + step);
          requestAnimationFrame(tick);
        };
        requestAnimationFrame((now) => {
          last = now;
          requestAnimationFrame(tick);
        });
      });
      const lines = [...document.querySelectorAll(".cm-line")];
      channel.port1.close();
      return {
        frames,
        work,
        seconds: (performance.now() - started) / 1000,
        builds: [...window.__robsidianLivePreviewTimings],
        longTasks: [...window.__longTasks],
        longFrames: [...window.__longFrames],
        scrollHeight: scroller.scrollHeight,
        lastLine: lines.at(-1)?.textContent,
      };
    }, STEP);

  const summarize = (r) => ({
    frameWorkMs: stats(r.work),
    frameIntervalMs: stats(r.frames),
    droppedFrames: r.frames.filter((f) => f > 1.5 * BUDGET_MS).length,
    longTasks: { count: r.longTasks.length, maxMs: Math.round(Math.max(0, ...r.longTasks)) },
    longAnimationFrames: r.longFrames.length,
    pluginBuildMs: stats(r.builds),
    seconds: Math.round(r.seconds * 10) / 10,
    scrollHeightPx: r.scrollHeight,
  });

  const live = await scrollPass();
  assert.equal(live.lastLine, "The last line.", "the scroll reached the end of the note");
  const liveSummary = summarize(live);
  // Hidden syntax off the cursor proves Live Preview was on while scrolling.
  assert.ok(await page.locator(".cm-editor.cm-live-preview").count(), "Live Preview was on");
  assert.ok(live.builds.length > 0, "the plugin rebuilt while scrolling");

  // Typing in the middle of the note: the plugin rebuilds on every keystroke.
  await page.evaluate(() => {
    const view = document.querySelector(".cm-content").cmTile.root.view;
    const line = view.state.doc.line(5000);
    view.dispatch({ selection: { anchor: line.to }, scrollIntoView: true });
    view.focus();
  });
  await page.waitForTimeout(300);
  await page.evaluate(() => (window.__robsidianLivePreviewTimings.length = 0));
  await page.keyboard.type(" typed *words* here", { delay: 20 });
  const typingBuilds = stats(await page.evaluate(() => window.__robsidianLivePreviewTimings));

  // The same scroll in source mode, as a baseline: what CodeMirror costs without Live Preview.
  await page.keyboard.press("Control+e");
  await page.locator(".cm-editor.cm-source-mode").waitFor();
  const source = summarize(await scrollPass());

  const report = {
    note: { lines: LINES, chars: note.length, loadDispatchMs: Math.round(loadMs) },
    stepPx: STEP,
    cpuSlowdown: SLOWDOWN,
    livePreview: liveSummary,
    typingPluginBuildMs: typingBuilds,
    sourceMode: { frameWorkMs: source.frameWorkMs, droppedFrames: source.droppedFrames, longTasks: source.longTasks },
    machine: "this run's machine; not the reference laptop",
  };
  console.log(JSON.stringify(report, null, 2));
  if (process.env.PERF_JSON) writeFileSync(process.env.PERF_JSON, JSON.stringify({ ...report, liveFrames: live.frames }, null, 2));

  assert.deepEqual(problems, [], "no page errors");
  const { frameWorkMs, droppedFrames } = liveSummary;
  assert.ok(frameWorkMs.p95 < BUDGET_MS, `p95 frame time ${frameWorkMs.p95} ms is not under ${BUDGET_MS.toFixed(1)} ms`);
  console.log(
    `PASS a ${LINES}-line note scrolls with p95 frame time ${frameWorkMs.p95} ms (budget ${BUDGET_MS.toFixed(1)} ms), ${droppedFrames} dropped frames of ${liveSummary.frameIntervalMs.n}`,
  );
} finally {
  await browser.close();
  if (server?.pid) {
    try {
      process.kill(-server.pid);
    } catch {
      /* already gone */
    }
  }
}
