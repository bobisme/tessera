// Runs every example with the real `tessera` and saves its output.
//
//   bun run record                   write src/examples/outputs.json
//   bun scripts/record.mjs --check   fail if any output would change
//
// Uses $TESSERA, or target/release/tessera in this checkout, or the one on PATH.
import { existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { examples } from "../src/examples/examples.mjs";

const www = resolve(import.meta.dir, "..");
const built = join(www, "../target/release/tessera");
const tessera = process.env.TESSERA ?? (existsSync(built) ? built : Bun.which("tessera"));
if (!tessera) throw new Error("build Tessera first, or set TESSERA to its path");
const check = process.argv.includes("--check");
const lean = Boolean(process.env.TESSERA_LEAN ?? Bun.which("lean"));

const path = join(www, "src/examples/outputs.json");
const saved = existsSync(path) ? await Bun.file(path).json() : {};
const outputs = {};
const problems = [];
const cache = join(www, "node_modules/.cache");
mkdirSync(cache, { recursive: true });

for (const [id, example] of Object.entries(examples)) {
  if (example.lean && !lean) {
    if (saved[id] === undefined) problems.push(`${id}: needs Lean, and nothing is recorded yet`);
    else outputs[id] = saved[id];
    console.log(`skipped ${id}: Lean is not installed`);
    continue;
  }
  const dir = mkdtempSync(join(cache, "example-"));
  try {
    for (const [name, text] of Object.entries(example.files)) await Bun.write(join(dir, name), text);
    const run = Bun.spawnSync([tessera, ...example.args.split(" ")], {
      cwd: dir,
      stdin: Buffer.from(example.stdin ?? ""),
      env: { ...process.env, NO_COLOR: "1", TERM: "dumb" },
    });
    const expected = example.exit === undefined ? 0 : example.exit;
    const all = (run.stdout.toString() + run.stderr.toString()).replaceAll(`${dir}/`, "").trimEnd();
    if (expected !== null && run.exitCode !== expected) {
      problems.push(`${id}: exit ${run.exitCode}, expected ${expected}\n${all}`);
      continue;
    }
    let text = all;
    if (example.pick) text = example.pick(run.stdout.toString());
    if (example.keep) text = all.split("\n").filter((line) => example.keep.test(line)).join("\n");
    if (!text) problems.push(`${id}: nothing left to show from\n${all.slice(0, 1500)}`);
    outputs[id] = text;
    if (check && saved[id] !== text)
      problems.push(`${id}: output changed\n--- recorded\n${saved[id]}\n--- now\n${text}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
// The primitive catalogue, for the operations page.
const catalogue = join(www, "src/data/primitives.json");
const { primitives } = JSON.parse(Bun.spawnSync([tessera, "primitives", "--json"]).stdout.toString());
const listed = `${JSON.stringify(primitives.map(({ name, glyphs, signature, laws, failures, effects, targets }) => ({ name, glyphs, signature, laws, failures, effects, targets })), null, 1)}\n`;
if (check && (!existsSync(catalogue) || (await Bun.file(catalogue).text()) !== listed)) problems.push("src/data/primitives.json is out of date");
if (!check && !problems.length) await Bun.write(catalogue, listed);
if (!check && !problems.length) await Bun.write(path, `${JSON.stringify(outputs, null, 1)}\n`);
if (problems.length) {
  console.error(problems.join("\n\n"));
  process.exit(1);
}
console.log(`${Object.keys(outputs).length} examples ${check ? "match" : "recorded"}`);
