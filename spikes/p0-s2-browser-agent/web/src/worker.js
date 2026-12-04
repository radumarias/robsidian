// The dedicated worker: the Rust agent (Rig, rig-durable on OPFS, robsidian-core) and
// the WebLLM engine run here together. OPFS sync access handles exist only in a
// dedicated worker, and WebGPU is available in one, so the model call is an in-process
// promise: nothing leaves the device but the one-time download of the model files.
import * as webllm from '@mlc-ai/web-llm';
import init, { open_session, run_prompt } from '../pkg/p0_s2_browser_agent.js';

// --- GPU buffer accounting -------------------------------------------------------------
// WebGPU reports no memory use, so every buffer the engine creates is counted here:
// bytes live now and the peak. Textures are not used by WebLLM's kernels.
const gpu = { live: 0, peak: 0, buffers: 0 };
if (self.GPUDevice) {
  const create = GPUDevice.prototype.createBuffer;
  const sizes = new WeakMap();
  GPUDevice.prototype.createBuffer = function (descriptor) {
    const buffer = create.call(this, descriptor);
    sizes.set(buffer, descriptor.size);
    gpu.live += descriptor.size;
    gpu.buffers += 1;
    gpu.peak = Math.max(gpu.peak, gpu.live);
    const destroy = buffer.destroy.bind(buffer);
    buffer.destroy = () => {
      if (sizes.has(buffer)) {
        gpu.live -= sizes.get(buffer);
        sizes.delete(buffer);
      }
      destroy();
    };
    return buffer;
  };
}

const heap = () => (performance.memory ? performance.memory.usedJSHeapSize : null);
let heapPeak = 0;
const sampleHeap = () => {
  const h = heap();
  if (h != null) heapPeak = Math.max(heapPeak, h);
  return h;
};

let engine = null;

// The stub engine checks the plumbing (Rig loop, parsing, the tool, the OPFS log, the
// JSON) without a model. It is not a measurement and the page labels it so.
function stubComplete(request) {
  const messages = request.messages;
  const last = messages[messages.length - 1].content;
  const hasTools = messages[0].role === 'system' && messages[0].content.startsWith('# Tools');
  let content;
  if (last.includes('<tool_response>')) {
    const path = /"path":"([^"]+)"/.exec(last);
    content = path ? `It is in your note ${path[1]}.` : 'I found no note about that.';
  } else if (hasTools && !/times|Translate|haiku|capital/.test(last)) {
    const words = last.replace(/[?'.,]/g, '').split(/\s+/).filter((w) => w.length > 4);
    const query = words.sort((a, b) => b.length - a.length)[0] ?? last;
    content = `<tool_call>\n<function=search_notes>\n<parameter=query>\n${query}\n</parameter>\n</function>\n</tool_call>`;
  } else {
    content = 'A stub answer.';
  }
  return {
    choices: [{ index: 0, message: { role: 'assistant', content }, finish_reason: 'stop' }],
    usage: { prompt_tokens: 0, completion_tokens: 0, extra: { stub: true } },
  };
}

self.p0s2Complete = async (requestJson) => {
  const request = JSON.parse(requestJson);
  const reply = engine ? await engine.chat.completions.create(request) : stubComplete(request);
  sampleHeap();
  return JSON.stringify(reply);
};

async function adapterInfo() {
  if (!navigator.gpu) return { webgpu: false };
  const adapter = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' });
  if (!adapter) return { webgpu: true, adapter: null };
  const info = adapter.info ?? {};
  return {
    webgpu: true,
    vendor: info.vendor,
    architecture: info.architecture,
    device: info.device,
    description: info.description,
    is_fallback_adapter: info.isFallbackAdapter ?? null,
    shader_f16: adapter.features.has('shader-f16'),
    features: [...adapter.features].sort(),
    max_buffer_size: adapter.limits.maxBufferSize,
    max_storage_buffer_binding_size: adapter.limits.maxStorageBufferBindingSize,
  };
}

async function storageUsage() {
  try {
    return (await navigator.storage.estimate()).usage ?? null;
  } catch {
    return null;
  }
}

async function load({ engine: kind, model, adapter }) {
  if (kind === 'stub') return { id: 'stub', engine: 'stub' };
  if (!adapter.webgpu || adapter.adapter === null) throw new Error('WebGPU is not available');
  const id = model || (adapter.shader_f16 ? 'Qwen3.5-2B-q4f16_1-MLC' : 'Qwen3.5-2B-q4f32_1-MLC');
  const record = webllm.prebuiltAppConfig.model_list.find((m) => m.model_id === id);
  if (!record) throw new Error(`${id} is not in WebLLM 0.2.89's prebuilt list`);
  const cachedBefore = await webllm.hasModelInCache(id).catch(() => null);
  const usageBefore = await storageUsage();
  const progress = [];
  const t0 = performance.now();
  engine = await webllm.CreateMLCEngine(id, {
    initProgressCallback: (report) => {
      progress.push({ t_ms: Math.round(performance.now() - t0), p: report.progress, text: report.text });
      self.postMessage({ type: 'progress', text: report.text, progress: report.progress });
    },
  });
  const loadMs = performance.now() - t0;
  const usageAfter = await storageUsage();
  sampleHeap();
  return {
      id,
      engine: 'webllm',
      webllm_version: '0.2.89',
      model_url: record.model,
      model_lib: record.model_lib,
      vram_required_mb: record.vram_required_MB,
      context_window_size: record.overrides?.context_window_size ?? null,
      cached_before: cachedBefore,
      load_ms: Math.round(loadMs),
      storage_usage_before: usageBefore,
      storage_usage_after: usageAfter,
      gpu_buffers_after_load: gpu.live,
      worker_heap_after_load: heap(),
      progress_first_last: [progress[0], progress[progress.length - 1]],
  };
}

self.onmessage = async ({ data }) => {
  try {
    if (data.type === 'init') {
      await init({ module_or_path: new URL('../pkg/p0_s2_browser_agent_bg.wasm', import.meta.url) });
      self.postMessage({ type: 'adapter', value: await adapterInfo() });
    } else if (data.type === 'load') {
      self.postMessage({ type: 'loaded', value: await load(data) });
    } else if (data.type === 'open') {
      self.postMessage({ type: 'opened', value: JSON.parse(await open_session(JSON.stringify(data.settings))) });
    } else if (data.type === 'run') {
      const value = JSON.parse(await run_prompt(data.prompt, data.runId));
      value.gpu_buffers_live = gpu.live;
      value.worker_heap = sampleHeap();
      self.postMessage({ type: 'ran', value });
    } else if (data.type === 'stats') {
      self.postMessage({
        type: 'stats',
        value: { gpu_buffers_peak: gpu.peak, gpu_buffers_live: gpu.live, gpu_buffers_created: gpu.buffers, worker_heap_peak: heapPeak || null },
      });
    }
  } catch (error) {
    self.postMessage({ type: 'error', error: String(error?.stack ?? error?.message ?? error) });
  }
};
