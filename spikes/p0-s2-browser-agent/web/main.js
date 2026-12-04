// The page: starts the worker, runs the scripted prompts in each mode, samples memory and
// writes one JSON result to paste back. Query parameters:
//   engine=webllm|stub   stub checks the plumbing without a model (not a measurement)
//   model=<WebLLM id>    default: Qwen3.5-2B q4f16_1 with shader-f16, else q4f32_1
//   modes=free,tag       free: the prompt asks for the call format; tag: also constrained
//   limit=N              run only the first N tool prompts (and all controls)
//   label=<text>         a name for this machine, also editable on the page
//   auto=1               start at once (the headless runner uses it)
const params = new URLSearchParams(location.search);
const $ = (id) => document.getElementById(id);
const log = (line) => {
  $('log').textContent += `${line}\n`;
  $('log').scrollTop = $('log').scrollHeight;
};

$('label').value = params.get('label') ?? localStorageGet('p0s2-label') ?? '';
$('engine').value = params.get('engine') ?? 'webllm';
$('modes').value = params.get('modes') ?? 'free,tag';
$('isolated').textContent = String(self.crossOriginIsolated);

function localStorageGet(key) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

// Page-wide memory: measureUserAgentSpecificMemory covers the page and its worker (it
// needs cross-origin isolation, which serve.mjs sets). It resolves at the next GC, so
// it runs as a loop beside the benchmark and keeps the peak.
const memory = { supported: !!performance.measureUserAgentSpecificMemory && self.crossOriginIsolated, samples: 0, peak: 0, peak_breakdown: null, last: null, error: null };
let sampling = false;
async function sampleLoop() {
  while (sampling && memory.supported) {
    try {
      const m = await performance.measureUserAgentSpecificMemory();
      memory.samples += 1;
      memory.last = m.bytes;
      if (m.bytes > memory.peak) {
        memory.peak = m.bytes;
        memory.peak_breakdown = m.breakdown
          .filter((b) => b.bytes > 0)
          .map((b) => ({ bytes: b.bytes, types: b.types, scope: b.attribution.map((a) => a.scope).join(',') }));
      }
    } catch (error) {
      memory.error = String(error);
      return;
    }
  }
}

let worker;
let pending = null;
function call(message) {
  return new Promise((resolve, reject) => {
    pending = { resolve, reject };
    worker.postMessage(message);
  });
}
function onMessage({ data }) {
  if (data.type === 'progress') {
    $('status').textContent = data.text;
    return;
  }
  const p = pending;
  pending = null;
  if (data.type === 'error') p?.reject(new Error(data.error));
  else p?.resolve(data.value);
}

const median = (xs) => {
  const v = xs.filter((x) => typeof x === 'number' && Number.isFinite(x)).sort((a, b) => a - b);
  if (!v.length) return null;
  const m = Math.floor(v.length / 2);
  return v.length % 2 ? v[m] : (v[m - 1] + v[m]) / 2;
};
const mean = (xs) => {
  const v = xs.filter((x) => typeof x === 'number' && Number.isFinite(x));
  return v.length ? v.reduce((a, b) => a + b, 0) / v.length : null;
};
const round = (x, d = 2) => (x == null ? null : Math.round(x * 10 ** d) / 10 ** d);
const rate = (n, d) => (d ? round(n / d, 3) : null);

// One prompt's verdicts.
function grade(item, run, isTool) {
  const first = run.calls[0];
  const firstCalls = first?.parsed.calls ?? [];
  const valid = (c) => c.name === 'search_notes' && c.problems.length === 0;
  const allCalls = run.calls.flatMap((c) => c.parsed.calls);
  const answer = run.output ?? '';
  const out = {
    id: item.id,
    ok: run.error == null,
    error: run.error,
    model_calls: run.calls.length,
    called_tool_first_turn: firstCalls.length > 0,
    valid_call_first_turn: firstCalls.length > 0 && firstCalls.every(valid),
    call_form: firstCalls[0]?.form ?? null,
    unreadable_blocks: run.calls.reduce((n, c) => n + c.parsed.unreadable.length, 0),
    invalid_calls: allCalls.filter((c) => !valid(c)).map((c) => ({ name: c.name, arguments: c.arguments, problems: c.problems })),
    queries: run.tools.map((t) => t.query),
    widened: run.tools.some((t) => t.widened),
    wall_ms: Math.round(run.wall_ms),
    log_events: run.log.events,
    log_bytes: run.log.bytes,
    log_kinds: run.log.kinds,
    answer: answer.slice(0, 300),
  };
  if (isTool) {
    out.found_expected_note = run.tools.some((t) => t.hits.includes(item.expect_path));
    out.answer_has_fact = item.expect_any.some((k) => answer.toLowerCase().includes(k.toLowerCase()));
  }
  out.calls = run.calls.map((c) => ({
    prompt_tokens: c.prompt_tokens,
    completion_tokens: c.completion_tokens,
    prefill_tps: round(c.stats?.prefill_tokens_per_s, 1),
    decode_tps: round(c.stats?.decode_tokens_per_s, 1),
    ttft_s: round(c.stats?.time_to_first_token_s, 3),
    e2e_s: round(c.stats?.e2e_latency_s, 3),
    wall_ms: Math.round(c.wall_ms),
    finish_reason: c.finish_reason,
    raw: c.raw.slice(0, 400),
  }));
  return out;
}

function summarize(tool, control) {
  const calls = [...tool, ...control].flatMap((r) => r.calls);
  const n = tool.length;
  return {
    tool_prompts: n,
    control_prompts: control.length,
    runs_ok: tool.filter((r) => r.ok).length + control.filter((r) => r.ok).length,
    tool_call_rate: rate(tool.filter((r) => r.called_tool_first_turn).length, n),
    valid_call_rate: rate(tool.filter((r) => r.valid_call_first_turn).length, n),
    qwen_xml_form_rate: rate(tool.filter((r) => r.call_form === 'qwen_xml').length, n),
    found_expected_note_rate: rate(tool.filter((r) => r.found_expected_note).length, n),
    answer_has_fact_rate: rate(tool.filter((r) => r.answer_has_fact).length, n),
    control_false_call_rate: rate(control.filter((r) => r.called_tool_first_turn).length, control.length),
    prefill_tps_median: round(median(calls.map((c) => c.prefill_tps)), 1),
    decode_tps_median: round(median(calls.map((c) => c.decode_tps)), 1),
    decode_tps_mean: round(mean(calls.map((c) => c.decode_tps)), 1),
    ttft_s_median: round(median(calls.map((c) => c.ttft_s)), 3),
    ttft_s_first_call_median: round(median(tool.map((r) => r.calls[0]?.ttft_s)), 3),
    prompt_tokens_median: median(calls.map((c) => c.prompt_tokens)),
    completion_tokens_median: median(calls.map((c) => c.completion_tokens)),
    prompt_wall_ms_median: Math.round(median(tool.map((r) => r.wall_ms)) ?? 0),
    log_events_median: median(tool.map((r) => r.log_events)),
    log_bytes_median: median(tool.map((r) => r.log_bytes)),
    model_ms_median: Math.round(median(tool.map((r) => r.calls.reduce((n, c) => n + c.wall_ms, 0))) ?? 0),
  };
}

async function start() {
  $('start').disabled = true;
  const label = $('label').value.trim();
  try {
    localStorage.setItem('p0s2-label', label);
  } catch {}
  const engine = $('engine').value;
  const modes = $('modes').value.split(',').map((m) => m.trim()).filter(Boolean);
  const limit = Number(params.get('limit') ?? 0);
  const [vault, prompts] = await Promise.all([fetch('vault.json').then((r) => r.json()), fetch('prompts.json').then((r) => r.json())]);
  const toolPrompts = limit ? prompts.tool.slice(0, limit) : prompts.tool;
  const result = {
    spike: 'P0-S2',
    format: 1,
    engine,
    note: engine === 'stub' ? 'stub engine: no model ran; checks the plumbing only, not a measurement' : undefined,
    started_at: new Date().toISOString(),
    machine: {
      label,
      user_agent: navigator.userAgent,
      platform: navigator.userAgentData?.platform ?? navigator.platform,
      hardware_concurrency: navigator.hardwareConcurrency,
      device_memory_gb: navigator.deviceMemory ?? null,
      cross_origin_isolated: self.crossOriginIsolated,
    },
    modes: {},
  };
  worker = new Worker('build/worker.js', { type: 'module' });
  worker.onmessage = onMessage;
  worker.onerror = (e) => pending?.reject(new Error(`worker: ${e.message}`));
  sampling = true;
  sampleLoop();
  try {
    log(`loading ${engine} ...`);
    const adapter = await call({ type: 'init' });
    result.machine.adapter = adapter;
    log(`adapter: ${adapter.vendor} ${adapter.architecture} ${adapter.description ?? ''} f16=${adapter.shader_f16} fallback=${adapter.is_fallback_adapter}`);
    const model = await call({ type: 'load', engine, model: params.get('model'), adapter });
    result.model = model;
    log(`model: ${JSON.stringify(model)}`);
    for (const mode of modes) {
      const settings = {
        model_id: model.id,
        mode,
        temperature: 0,
        max_tokens: 256,
        enable_thinking: false,
        max_turns: 4,
        log_db: 'p0-s2-agent.db',
        notes: vault,
      };
      const opened = await call({ type: 'open', settings });
      log(`[${mode}] session ${JSON.stringify(opened)}`);
      const tool = [];
      const control = [];
      for (const [list, isTool, out] of [[toolPrompts, true, tool], [prompts.control, false, control]]) {
        for (const item of list) {
          $('status').textContent = `${mode}: ${item.id} ${item.prompt}`;
          const run = await call({ type: 'run', prompt: item.prompt, runId: `${mode}-${item.id}-${Date.now()}` });
          const graded = grade(item, run, isTool);
          out.push(graded);
          const c = graded.calls[0];
          log(`[${mode}] ${item.id} ${graded.ok ? 'ok' : 'FAIL'} call=${graded.valid_call_first_turn} note=${graded.found_expected_note ?? '-'} fact=${graded.answer_has_fact ?? '-'} ${graded.wall_ms} ms prefill=${c?.prefill_tps} decode=${c?.decode_tps} | ${graded.answer.slice(0, 80)}`);
        }
      }
      result.modes[mode] = { settings: { ...settings, notes: vault.length }, session: opened, summary: summarize(tool, control), tool, control };
      log(`[${mode}] summary ${JSON.stringify(result.modes[mode].summary)}`);
    }
    result.worker = await call({ type: 'stats' });
    result.ok = true;
  } catch (error) {
    result.ok = false;
    result.error = String(error?.message ?? error);
    log(`ERROR ${result.error}`);
  }
  sampling = false;
  result.memory = {
    page_and_worker_peak_bytes: memory.peak || null,
    page_and_worker_last_bytes: memory.last,
    measure_supported: memory.supported,
    samples: memory.samples,
    measure_error: memory.error,
    peak_breakdown: memory.peak_breakdown,
    gpu_buffers_peak_bytes: result.worker?.gpu_buffers_peak ?? null,
    worker_js_heap_peak_bytes: result.worker?.worker_heap_peak ?? null,
  };
  result.finished_at = new Date().toISOString();
  const json = JSON.stringify(result, null, 1);
  $('result').value = json;
  $('status').textContent = result.ok ? 'done: copy the JSON below' : `failed: ${result.error}`;
  window.p0s2Result = result;
  $('start').disabled = false;
}

$('start').onclick = start;
$('copy').onclick = async () => {
  await navigator.clipboard.writeText($('result').value);
  $('copy').textContent = 'Copied';
};
$('save').onclick = () => {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([$('result').value], { type: 'application/json' }));
  a.download = `p0-s2-${($('label').value || 'machine').replace(/\W+/g, '-')}.json`;
  a.click();
};
if (params.get('auto') === '1') start();
