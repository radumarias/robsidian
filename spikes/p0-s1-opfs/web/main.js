// Page side: one dedicated worker per tab. All calls go through the worker, which
// either runs them (leader) or forwards them to the leader tab's worker.
const mode = new URLSearchParams(location.search).get('mode') || 'leader';
const worker = new Worker(`./worker.js?mode=${mode}`, { type: 'module' });
const calls = new Map();
let next = 1;
const log = (m) => { document.getElementById('log').textContent += m + '\n'; };

window.events = [];
window.role = new Promise((resolve) => {
  worker.addEventListener('message', ({ data }) => {
    if (data.type === 'role') {
      document.getElementById('role').textContent = data.role;
      window.events.push(data);
      log(JSON.stringify(data));
      if (data.role !== 'starting') resolve(data);
    } else if (data.type === 'event') {
      window.events.push(data);
    } else if (data.type === 'reply') {
      const c = calls.get(data.id);
      calls.delete(data.id);
      data.ok ? c.resolve(data.value) : c.reject(new Error(data.error));
    }
  });
});

window.dbCall = (method, ...args) =>
  new Promise((resolve, reject) => {
    const id = next++;
    calls.set(id, { resolve, reject });
    worker.postMessage({ id, method, args });
  });
