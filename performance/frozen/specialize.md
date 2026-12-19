# Single-core specialization, spikes 46–51

Same [50 programs](cases.txt), [handwritten Rust](base.rs) and [frozen
protocol](PROTOCOL.md) as [41–45](README.md). The development runs informed
the optimizations, so these programs are familiar to the compiler authors.
The compiler itself sees only the program. The score compares generated Rust
with the suite's Rust expressions on one Threadripper 9970X core, rustc
1.100.1, native CPU features, 4,096 i64s, including output formatting.
Those expressions assume bounded input. They have no independent expert review.

## Scorecard

All 50 parsed, exported, matched the reference checks and finished within 2×
in **all six trials**. A win means a reported Tessera/Rust ratio below 1.
The medians below are across all 50 ratios in each run.

| Build | Wins, runs 1 / 2 / 3 | Median ratios | Won in all three | ≥10% less time in all three |
|---|---|---|---:|---:|
| [41–45](README.md) | 6 / 6 / 5 | 1.281 / 1.291 / 1.297 | — | — |
| Default | 32 / 31 / 31 | 0.9565 / 0.953 / 0.8875 | 31 | 23 |
| Trained | 31 / 31 / 33 | 0.900 / 0.869 / 0.8805 | 30 | 25 |

Both builds reached 30 wins on each run. The default missed the 0.90
median target twice. The trained results met it at reported precision.
Treat close wins cautiously: an earlier default variant using masked
subtraction for positive differences won 29 cases in each of three runs.
Training kept Auto on 43 programs. Across cases the median trained/default
Tessera time was 1.0015 (using each case's median time across three runs).
There is little evidence of a general speedup from training here.

For the default build the median ratio across runs was 0.390 for
`cash_peak`, 0.296 for `anomaly_excursion` and 0.614 for `rolling_risk`.
The two previous misses, `log_distinct` and `puzzle_checksum`, reached
1.192 and 0.960. Rust retained an advantage on row reductions, especially
`image_dark` (1.297) and `image_light` (1.288), and on `distance_all` (1.265).

[Raw measurements and training decisions](specialize/): case, Rust µs,
Tessera µs, ratio and verdict. `uv run performance/frozen/score.py` audits
the checked-in rows, including roster order and rounding consistency.

## Try it

```sh
cargo run -q -- plan examples/trends.tes
seq 1 4096 | cargo run -q -- build examples/trends.tes -o target/trained --train -
seq 1 10 | target/trained
sh performance/frozen/repeat.sh 8
uv run performance/frozen/score.py target/specialize
mise x lean@4.36.0 -- lean target/frozen/Algebra.lean
mise x lean@4.36.0 -- cargo test --test composite -- --include-ignored
```

Choose an available core in place of 8. The script overwrites the trial in
`target/frozen` and records results under `target/specialize`. Each build
is timed three times. For the trained build, see `choices.log` for the
selected schedules. Training uses 3,840 different elements from the same
generator (indices 4,352 through 8,191). Training and timing use disjoint
segments of the same sequence. Training and compilation time are excluded.

## How the plans work

* **46–47.** `plan` reports the length, interval and cardinality bound of the
  initial linear chain. A sufficiently narrow interval allows a single-word
  key set without a runtime span check. Otherwise the set speculates on a
  small range and checks for outliers. For stable frequency rankings, count
  backwards and overwrite each key's position on every visit. The last store
  identifies its first appearance. Pack count, position and key for sorting.
  Outliers or long inputs retain the dense or hash-table fallback. Full sorts
  can use counting sort for small observed spans.
* **48.** Map and difference reductions collect the magnitude guard in the
  same pass. Check the omitted tail as well as the elements visited by the
  fused loop. Wrapping intermediates are speculative until the bounds pass.
  A failed bound triggers checked evaluation, including original windows
  which could overflow even when their differences fit.
* **49–50.** The finite schedule search includes materialization, separate
  and fused guards, blocked selection, mirrored pairs and AVX-512 paths.
  A parallel prefix within each eight-element vector handles scans and
  overlapping windows. For small ranks each lane can retain its own top k:
  each discarded value already has k peers at least as good in that lane.
  The final merge examines at most 8k values. Feature detection, minimum
  lengths and masked tails keep a portable path available. There is no
  general instruction-cost model or exhaustive search.
* **51.** `build --train INPUT` performs offline autotuning. It compiles
  distinct source variants, compares each formatted answer with materialized
  execution on the profile, rotates timing order over seven batches of at
  least 1 ms and rebuilds the fastest median candidate. Training failure
  aborts the build. The result accepts new inputs and retains runtime checks.
  The choice can lose after recompilation or when data changes. There is no
  background recompilation or persistent profile service.

The Lean export still checks integer identities only. Differential tests
exercise native code, short inputs, partial tiles, signed extremes, ties,
and overflow replay. SIMD loads, lane selection, packing and compiler
correctness remain outside the proof. This trial does not compare against a
second suite, tuned parallel implementations, or GPU execution.
