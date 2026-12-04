// Static server for the page: http://localhost is a secure context (OPFS and WebGPU need
// one), and COOP/COEP make the page cross-origin isolated so that
// performance.measureUserAgentSpecificMemory works. Run: node serve.mjs [port] [host]
// (host 0.0.0.0 to reach it from a phone; see docs/spikes/P0-S2.md for the secure-context
// caveat).
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, normalize } from 'node:path';

const root = join(import.meta.dirname, 'web');
const types = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json',
  '.wasm': 'application/wasm',
};
export function serve(port = 0, host = '127.0.0.1') {
  const server = createServer(async (req, res) => {
    const path = normalize(new URL(req.url, 'http://x').pathname).replace(/^[/\\]+/, '') || 'index.html';
    if (path.split(/[/\\]/).includes('..')) return res.writeHead(404).end();
    try {
      const body = await readFile(join(root, path));
      res.writeHead(200, {
        'content-type': types[extname(path)] ?? 'application/octet-stream',
        'cache-control': 'no-store',
        'cross-origin-opener-policy': 'same-origin',
        'cross-origin-embedder-policy': 'require-corp',
      });
      res.end(body);
    } catch {
      res.writeHead(404).end();
    }
  });
  return new Promise((r) => server.listen(port, host, () => r(server)));
}
if (process.argv[1] === import.meta.filename) {
  const s = await serve(Number(process.argv[2] ?? 8080), process.argv[3] ?? '127.0.0.1');
  console.log(`open http://localhost:${s.address().port}/`);
}
