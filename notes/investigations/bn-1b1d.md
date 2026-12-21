# Runtime substring search with a fixed exclusion

**Final.** Case `case-o8j`, conclusion `concl-2a3`, validated by self-review in the same session (`rev-3l6`).

The [interpreter](../../src/composite/scalars/data_plan/markers.rs) prepares
the forbidden literal once per plan. It prepares the required query only
when its test is reached on a sufficiently long row. Each map invocation
borrows its own query and preserves the written order of the two tests.

All 120 paired comparisons improved. Prepared Rust had the lowest median
throughout. Plans were reused. The held-out sample comes from one repository.
Timings include borrowed splitting and output handling.

## Single-core results

Median microseconds per call with the query first (`obs-xoj`, `obs-t9m`):

| Workload | Previous | Revised | Rust | Speedup |
|---|---:|---:|---:|---:|
| Filter two rows | 5.61 | 2.66 | 0.46 | 2.11× |
| Filter 506 of 512 rows | 1,304.13 | 71.53 | 54.43 | 18.23× |
| Filter six errors among 512 rows | 591.36 | 19.08 | 16.45 | 31.00× |
| Filter 512 errors, excluding 506 health checks | 1,401.36 | 20.96 | 18.76 | 66.85× |
| Filter task titles | 941.37 | 21.95 | 18.99 | 42.89× |
| Count task titles | 1,011.36 | 20.35 | 16.87 | 49.69× |

Among 790 pinned task titles, 19 contained `array` and 17 of those omitted
`native`. Counting them took 31 allocation calls, down from 16,334. With
the exclusion first, the title filter took 24.35 µs and the two-row filter
took 1.88 µs (`obs-1yj`, `obs-t9m`). [All comparisons](bn-1b1d/medians.tsv)
include both predicate orders and repeated prefixes. Each timing includes
JSON, per-call query preparation and rendering. Allocation counts are separate.

## Reproduction

```sh
cargo run --release --example actionable_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]' -- --runtime
cargo run --release --example actionable_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]' -- --runtime --history
python notes/investigations/bn-1b1d/summarize.py
```

The [benchmark](../../examples/actionable_benchmark.rs) checks answers against
Rust and execution with data optimizations disabled. The second command
reads task titles at `716414c2261f` outside the timed calls. The implementation
was committed before measuring those titles. Five pairs alternated order
on CPU 7 at `f39376e6` and `7c737cc6`. Each TSV combines both commands under
one header. The summary compares medians of process medians, using the
revised Rust control. A reversed pair or unequal answer would change the result.

[Tests](../../tests/log_markers.rs) cover changing queries, nested scopes,
empty and oversized strings, Unicode, strict execution, inspection and lazy
failures. Native lowering is unchanged. This rewrite has no Lean certificate.
