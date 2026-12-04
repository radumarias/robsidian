// Checks the structural tag of `tag` mode (src/qwen.rs, `structural_tag`) with the same
// xgrammar build WebLLM 0.2.89 uses (@mlc-ai/web-xgrammar 0.1.27), without a model:
// the grammar must accept free text, a well-formed call, and text before a call, and
// reject a call with an unknown parameter or a missing required one. Run: node tag-check.mjs
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname } from 'node:path';

// The package is a UMD bundle inside a "type": "module" package, and its Emscripten
// loader needs CommonJS: evaluate it as CommonJS.
const require = createRequire(import.meta.url);
const file = require.resolve('@mlc-ai/web-xgrammar');
const module = { exports: {} };
new Function('exports', 'module', 'require', '__filename', '__dirname', readFileSync(file, 'utf8'))(
  module.exports, module, require, file, dirname(file));
const { Grammar, Testings } = module.exports;

const parameters = {
  type: 'object',
  properties: {
    query: { type: 'string', description: 'One to three keywords' },
    limit: { type: 'integer', description: 'How many notes, 1 to 5 (default 3)' },
  },
  required: ['query'],
};
const tag = {
  type: 'structural_tag',
  format: {
    type: 'triggered_tags',
    triggers: ['<tool_call>'],
    tags: [{ type: 'tag', begin: '<tool_call>\n<function=search_notes>\n', content: { type: 'qwen_xml_parameter', json_schema: parameters }, end: '\n</function>\n</tool_call>' }],
  },
};
const grammar = await Grammar.fromStructuralTag(JSON.stringify(tag));
// Written as Qwen3.5 writes a call (src/qwen.rs, module docs).
const call = (body) => `<tool_call>\n<function=search_notes>\n${body}</function>\n</tool_call>`;
const cases = [
  ['free text', 'Ottawa is the capital of Canada.', true],
  ['call, query only', call('<parameter=query>\nsourdough\n</parameter>\n'), true],
  ['call, query and limit', call('<parameter=query>\nLisbon hotel\n</parameter>\n<parameter=limit>\n3\n</parameter>\n'), true],
  ['text, then call', 'Let me search.\n' + call('<parameter=query>\nboiler\n</parameter>\n'), true],
  ['unknown parameter', call('<parameter=path>\nx.md\n</parameter>\n'), false],
  ['missing required query', call('<parameter=limit>\n3\n</parameter>\n'), false],
  ['limit not an integer', call('<parameter=query>\nx\n</parameter>\n<parameter=limit>\nthree\n</parameter>\n'), false],
  ['unknown function', '<tool_call>\n<function=read_note>\n<parameter=path>\nx\n</parameter>\n</function>\n</tool_call>', false],
];
let failed = 0;
for (const [name, text, want] of cases) {
  const got = await Testings.isGrammarAcceptString(grammar, text);
  if (got !== want) failed += 1;
  console.log(`${got === want ? 'ok  ' : 'FAIL'} ${name}: accepted=${got}`);
}
process.exit(failed ? 1 : 0);
