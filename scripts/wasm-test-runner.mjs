#!/usr/bin/env node
// A cargo runner for wasm32 tests that drives a real browser with Playwright instead of
// WebDriver. wasm-bindgen-test-runner serves the test page (NO_HEADLESS mode, which also
// sets up `run_in_dedicated_worker` tests); this script opens it in a headless browser,
// waits for the summary line, prints the output and exits with the result.
//
//   CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER="node scripts/wasm-test-runner.mjs" \
//     cargo test -p robsidian-core --target wasm32-unknown-unknown --features test-util \
//     --test storage_browser
//
// Environment: BROWSER = chromium (default) | firefox | webkit, as Playwright names them;
// WASM_BINDGEN_TEST_TIMEOUT = seconds to wait for the run (default 900).
// Needs `wasm-bindgen-test-runner` at the version of the `wasm-bindgen` crate, and the
// `playwright` package with its browsers (found through NODE_PATH or a local install).
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';

const require = createRequire(import.meta.url);
const playwright = require('playwright');
const engine = playwright[process.env.BROWSER ?? 'chromium'];

const freePort = () =>
  new Promise((resolve) => {
    const server = createServer();
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

const port = await freePort();
const runner = spawn(process.env.WASM_BINDGEN_TEST_RUNNER ?? 'wasm-bindgen-test-runner', process.argv.slice(2), {
  env: { ...process.env, NO_HEADLESS: '1', WASM_BINDGEN_TEST_ADDRESS: `127.0.0.1:${port}` },
  stdio: ['ignore', 'pipe', 'inherit'],
});
let early = '';
runner.stdout.on('data', (d) => (early += d));
const exited = new Promise((resolve) => runner.on('exit', (code) => resolve(code ?? 1)));

// http://127.0.0.1 is a secure context, which OPFS needs.
const url = `http://127.0.0.1:${port}/`;
for (let i = 0; ; i++) {
  try {
    if ((await fetch(url)).ok) break;
  } catch {}
  if (runner.exitCode !== null) {
    // Nothing to serve, e.g. "no tests to run!".
    process.stdout.write(early);
    process.exit(await exited);
  }
  if (i > 1200) {
    console.error('wasm-test-runner: the test server did not start');
    runner.kill();
    process.exit(1);
  }
  await new Promise((r) => setTimeout(r, 100));
}

const browser = await engine.launch();
const page = await browser.newPage();
page.on('pageerror', (e) => console.error('[pageerror]', e.message));
await page.goto(url);
const limitMs = Number(process.env.WASM_BINDGEN_TEST_TIMEOUT ?? 900) * 1000;
const started = Date.now();
let text = '';
for (;;) {
  text = await page.evaluate(() => document.getElementById('output')?.textContent ?? '');
  if (/test result: (ok|FAILED)/.test(text)) break;
  if (Date.now() - started > limitMs) {
    text += '\nwasm-test-runner: timed out';
    break;
  }
  await new Promise((r) => setTimeout(r, 250));
}
console.log(text);
await browser.close();
runner.kill();
process.exit(/test result: ok\./.test(text) ? 0 : 1);
