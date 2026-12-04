// Runs the page in headless Chromium (Playwright) and prints the result JSON's summary.
//
//   node run-headless.mjs [query]      e.g. "engine=stub" or "engine=webllm&limit=2"
//
// WebGPU in headless Chromium without a GPU comes from SwiftShader (a CPU fallback
// adapter without shader-f16). Writes the whole result to results/<query>.json.
import { mkdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { join } from 'node:path';
import { serve } from './serve.mjs';

const require = createRequire(join(execSync('npm root -g').toString().trim(), 'x'));
const { chromium } = require('playwright');
const query = process.argv[2] ?? 'engine=stub';
const timeout = Number(process.env.TIMEOUT_MS ?? 30 * 60_000);

const server = await serve(0);
const url = `http://localhost:${server.address().port}/?auto=1&label=container-headless&${query}`;
// Behind an HTTP proxy (as in the container), the browser uses it too; the page itself
// is served on localhost, which bypasses it.
const proxyUrl = process.env.https_proxy ?? process.env.HTTPS_PROXY;
const browser = await chromium.launch({
  headless: true,
  proxy: proxyUrl ? { server: proxyUrl, bypass: 'localhost,127.0.0.1' } : undefined,
  args: ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-webgpu-adapter=swiftshader'],
});
let code = 0;
try {
  const page = await browser.newPage();
  // Network failures of the page and its worker, to name the host that failed.
  page.context().on('requestfailed', (r) => console.log('[requestfailed]', r.url().slice(0, 120), r.failure()?.errorText));
  page.context().on('response', (r) => r.status() >= 400 && console.log('[http]', r.status(), r.url().slice(0, 120)));
  page.on('pageerror', (e) => console.log('[pageerror]', e.message));
  page.on('console', (m) => m.type() === 'error' && console.log('[console]', m.text()));
  await page.goto(url);
  await page.waitForFunction(() => window.p0s2Result, null, { timeout });
  const result = await page.evaluate(() => window.p0s2Result);
  mkdirSync(join(import.meta.dirname, 'results'), { recursive: true });
  const file = join(import.meta.dirname, 'results', `${query.replace(/\W+/g, '_')}.json`);
  writeFileSync(file, JSON.stringify(result, null, 1));
  console.log(await page.$eval('#log', (e) => e.textContent));
  console.log('adapter', JSON.stringify({ ...result.machine.adapter, features: undefined }));
  console.log('model', JSON.stringify(result.model));
  console.log('memory', JSON.stringify({ ...result.memory, peak_breakdown: undefined }));
  for (const [mode, m] of Object.entries(result.modes)) console.log(mode, JSON.stringify(m.summary));
  console.log(result.ok ? 'ok' : `failed: ${result.error}`, '->', file);
  code = result.ok ? 0 : 1;
} finally {
  await browser.close();
  server.close();
}
process.exit(code);
