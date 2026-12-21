# Filtering and counting log lines

**Final.** Case `case-2s5`. Reviewed only by its author in the same session (low independence); no independent review.

The largest gain came from `table.filterRows`. The old plan already skipped
the Boolean mask, but interpreted each predicate. Reusing the compiled
marker search reduced its mixed batch from 3.40 ms to 106 µs (`obs-20w`).
Prepared Rust remained faster on every workload (`concl-1uf`).

| Mixed batch | Prior µs | Revised µs | Rust µs | Speedup | Requested bytes saved |
|---|---:|---:|---:|---:|---:|
| Sequence filter | 109.06 | 103.09 | 59.21 | 1.06× | 213,008 |
| Sequence count | 101.77 | 89.03 | 45.68 | 1.14× | 251,088 |
| Table filter | 3,404.20 | 106.33 | 68.38 | 32.02× | 4,287,342 |

The ordinary filter already used compiled search. Removing its private
mask saved the same bytes for every large batch (`obs-33f`). A sole
`length` consumer can also skip collecting matching rows. When every
row matched, counting saved 532,096 bytes (`obs-1so`).

The [example](../../../examples/log-filter.tes) uses two sequence entries
and a scoped table entry. Only adjacent private masks derived from the
same sequence qualify for ordinary filter fusion. Shared rows still
materialize, and the table path retains its origin checks. Source-sensitive
policies and native lowering are unchanged. Differential tests cover
duplicates, order, Unicode, shared masks and rows, foreign inputs, lazy
errors and inspection. There is no Lean certificate for this rewrite.

## Measurements

The [harness](../../../examples/log_filter_benchmark.rs) freezes 1,024
synthetic UTF-8 lines per large batch, with every ninth line matching
in the mixed case, plus all hits, no hits and a three-line control.
It checks the same rendered output from source, planned execution and
Rust using three prepared `memmem` finders. Full calls include JSON and
formatting. Planning is excluded. Allocation requests are cumulative,
measured separately from timing.

Each binary rotates three paths over twelve calibrated batches on CPU 7.
The [summary](medians.tsv) compares median planned times across three
processes per version (`423d509b`, `4c55558d`), alternating which runs
first. Rust times use the revised binary. Only three pairs per workload.
Some ordinary filter and count pairs regressed. For example, the first
mixed count rose from 102 to 137 µs. No confidence intervals.

```sh
cargo run --release --example log_filter_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
python notes/investigations/bn-2rda/summarize.py
```

The second command recomputes the summary from the six retained TSVs.
