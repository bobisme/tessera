// Runs the real `tessera` command, compiled to WebAssembly, in a worker.
// Nothing is downloaded until a reader asks for a run.
import wasm from "../data/wasm.json";

const LIMIT_MS = 10_000;
const url = new URL(`${import.meta.env.BASE_URL.replace(/\/$/, "")}/wasm/tessera.wasm.gz?v=${wasm.revision}`, location.origin).href;
let worker;
let serial = 0;
const waiting = new Map();

export const supported = () => Boolean(window.Worker && window.WebAssembly && window.DecompressionStream);

/** What to say while a command runs. The first one waits for the download. */
export const busy = (verb = "Running") => (worker ? `${verb}…` : `Loading the compiler (${wasm.megabytes} MB)…`);

function stopWorker(message) {
  worker?.terminate();
  worker = undefined;
  for (const job of waiting.values()) job.fail(new Error(message));
  waiting.clear();
}

/** Run one command. Resolves to {code, stdout, stderr, ms}. */
export function tessera(args, files, stdin = "") {
  if (!worker) {
    worker = new Worker(new URL("./worker.mjs", import.meta.url), { type: "module" });
    worker.onerror = () => stopWorker("This browser could not start the compiler.");
    worker.onmessage = ({ data }) => {
      const job = waiting.get(data.id);
      if (!job) return;
      if (data.started) {
        // Time the run, not the download.
        job.timer = setTimeout(() => stopWorker("Stopped after 10 seconds."), LIMIT_MS);
        return;
      }
      clearTimeout(job.timer);
      waiting.delete(data.id);
      if (data.error) job.fail(new Error(data.error));
      else job.done(data.result);
    };
  }
  const id = ++serial;
  return new Promise((done, fail) => {
    waiting.set(id, { done, fail });
    worker.postMessage({ id, wasm: url, args, files, stdin });
  });
}

export const textOf = (result) => (result.stdout + result.stderr).replace(/(^|[\s(])\/(?=[\w-]+\.tes)/g, "$1").trimEnd();
export const timeText = (ms) => (ms < 10 ? `${ms.toFixed(1)} ms` : `${Math.round(ms).toLocaleString("en-US")} ms`);

export const el = (tag, className, text) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
};
export const press = (group, match) => {
  for (const node of group.children) node.setAttribute("aria-pressed", String(match(node)));
};
