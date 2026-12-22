// Writes src/data/frozen.json: the 50-program comparison against
// handwritten Rust that the benchmarks page charts.
//
//   (in the Tessera repo)  sh performance/frozen/repeat.sh <core>
//   (in www/)              bun scripts/bench.mjs [path/to/tessera]
//
// Uses the three default (untrained) runs. Each case is the median of its
// three runs.
import { $ } from "bun";
import { cpus } from "node:os";
import { join, resolve } from "node:path";
import { statSync } from "node:fs";

const repo = process.argv[2] ?? resolve(import.meta.dir, "../..");
const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const mid = s.length >> 1;
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
};

const files = [1, 2, 3].map((n) => join(repo, "target/specialize", `default-${n}.tsv`));
const runs = await Promise.all(
  files.map(async (f) =>
    (await Bun.file(f).text()).trim().split("\n").map((l) => l.split("\t")),
  ),
);
if (runs.some((r) => r.length !== 50 || r.some((row, i) => row[0] !== runs[0][i][0]))) {
  console.error("expected three complete 50-case runs in the same order");
  process.exit(1);
}

const cases = runs[0].map((row, i) => {
  const at = (col) => median(runs.map((r) => Number(r[i][col])));
  return { name: row[0], rust: at(1), tessera: at(2), ratio: at(3) };
});
cases.sort((a, b) => a.ratio - b.ratio);

// Bar heights are a share of the tallest ratio, with room for at least 2×.
const top = Math.max(2, ...cases.map((c) => c.ratio));
for (const c of cases) {
  c.height = +((c.ratio / top) * 100).toFixed(2);
  c.ratio_text = c.ratio.toFixed(2);
  c.rust_text = c.rust.toFixed(3);
  c.tessera_text = c.tessera.toFixed(3);
}

const data = {
  as_of: statSync(files[2]).mtime.toLocaleDateString("en-CA"),
  // The commit that was checked out when the first run finished, not whatever
  // has landed since.
  head: (
    await $`git -C ${repo} log -1 --format=%h --before=${statSync(files[0]).mtime.toISOString()}`.text()
  ).trim(),
  cpu: cpus()[0].model.replace(/\s+\d+-Cores?\s*$/, "").trim(),
  one_at: +((1 / top) * 100).toFixed(2),
  two_at: +((2 / top) * 100).toFixed(2),
  faster: cases.filter((c) => c.ratio < 1).length,
  within_two: cases.filter((c) => c.ratio <= 2).length,
  median: median(cases.map((c) => c.ratio)).toFixed(2),
  faster_by_run: runs.map((r) => r.filter((row) => Number(row[3]) < 1).length),
  cases,
};

await Bun.write("src/data/frozen.json", JSON.stringify(data, null, 1) + "\n");
console.log(
  `${data.faster}/50 faster, ${data.within_two}/50 within 2×, median ${data.median}× at ${data.head}`,
);
