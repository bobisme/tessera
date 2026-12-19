# Retrieving pairs of learned laws

`LawPairs::discover` now filters the combinations it tries. `discover_exhaustive` keeps the previous traversal as a reference. The same six probes, integer solver, source checks and Lean obligations apply to both. On a second draw of the [crossover](../composition/README.md), median per-query time fell **77% for book A** and **14% for book B**.

## How the filter works

Each pattern predicts a vector of answers to six probes. Given observed answers `y`, search for two patterns `a,b` and nonzero signed integer coefficients `u,v` satisfying `u·a + v·b = y`.

The [index](../../src/indexed/laws/pairs/projection.rs) stores each vector modulo 257. For a query, choose a coordinate `k` where `y[k]` is nonzero modulo 257. Map each pattern `x` to the vector `y[k]·x − x[k]·y`. This sends `y` to zero, so a solution must give `u·A + v·B = 0` for the two mapped vectors. At least one coefficient is nonzero modulo 257 because `y` is nonzero. If both vectors are nonzero, dividing each by its first nonzero component must therefore yield the same direction.

The search groups equal directions in buckets. It checks every candidate in the same order as the original nested loops. A zero vector can match any direction, so its bucket is merged into the scan in insertion order. If the whole target vanishes modulo 257, search uses the original traversal. Hash collisions only add integer checks. Memory is linear in the number of patterns. Worst-case work remains quadratic when directions coincide or filtering is unavailable.

## Evidence

Code and [protocol](protocol.md) were frozen at `09bcb5d`. [Replay](replay.tsv) uses the original tasks. The [second draw](first.txt) uses [this seed](seed.txt); four of its sixteen generated formulas repeat earlier results and six controls are intentionally unchanged. [Second-draw timings](first.tsv). The table reports the median of individual indexed/exhaustive time ratios. A win requires a ratio below 0.95 and a loss above 1.05.

| Tasks | Patterns | Queries | Median ratio | Wins / ties / losses |
|---|---:|---:|---:|---:|
| Replay A | 87 | 22 | 0.245 | 22 / 0 / 0 |
| Replay B | 15 | 22 | 0.850 | 19 / 3 / 0 |
| Second draw A | 87 | 22 | 0.231 | 22 / 0 / 0 |
| Second draw B | 15 | 22 | 0.858 | 19 / 3 / 0 |
| Synthetic stress, replay seed | 600 | 24 | 0.016 | 18 / 6 / 0 |
| Synthetic stress, second seed | 600 | 24 | 0.016 | 18 / 6 / 0 |

On the twelve new formulas alone, ratios were 0.135 for A and 0.768 for B. For the synthetic cases with both multipliers divisible by 257, the median ratio was 1.000 on both draws. The synthetic workload tests retrieval under deliberately chosen conditions. It does not measure general synthesis or execution speed. One-time index construction is excluded: [replay](replay-index.txt) and [second draw](first-index.txt) list book, pattern count and nanoseconds.

All 136 timed comparisons matched the exhaustive report exactly, including multipliers, first matching indices, counterexample and observation count. All 220 [replay judge decisions](replay-judge.tsv) matched the [original](../composition/first.tsv) except timing fields. The [second judge run](first-judge.tsv) also retained all 220 decisions. Every arm solved every case at 64 observations. Lean accepted 22 source proofs per run. These proofs establish the discovered identities; Rust differential tests check the retrieval implementation, including 512 generated queries and duplicate or degenerate patterns.

## Reproduction

```sh
cargo build --release --locked --example retrieval_trial --example law_trial
python performance/composition/draw.py 815718467581332062 | cmp - performance/retrieval/first.txt
taskset -c 8 target/release/examples/retrieval_trial performance/composition/first.txt 42
taskset -c 8 target/release/examples/retrieval_trial performance/retrieval/first.txt 815718467581332062
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial compose \
  performance/retrieval/first.txt target/retrieval-first \
  performance/laws/book.json performance/composition/book-b.json
```

Use a new output directory. To replay the earlier judge, substitute `performance/composition/first.txt` and a separate output directory.
