// Runs `tessera` commands off the main thread, so a slow program can be
// stopped without freezing the page. Loads the compiler on the first command.
import { runCommand } from "./wasi.mjs";

let loading;

async function load(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`could not load Tessera (HTTP ${response.status})`);
  let bytes = new Uint8Array(await response.arrayBuffer());
  // Some servers unpack .gz files themselves.
  if (bytes[0] === 0x1f && bytes[1] === 0x8b) {
    const unpacked = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
    bytes = new Uint8Array(await new Response(unpacked).arrayBuffer());
  }
  return WebAssembly.compile(bytes);
}

onmessage = async ({ data: { id, wasm, args, files, stdin } }) => {
  try {
    loading ??= load(wasm);
    const module = await loading;
    postMessage({ id, started: true });
    postMessage({ id, result: runCommand(module, args, { files, stdin }) });
  } catch (error) {
    if (!(error instanceof WebAssembly.RuntimeError)) loading = undefined;
    postMessage({ id, error: String(error.message ?? error) });
  }
};
