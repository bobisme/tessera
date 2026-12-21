# Returning only matching UTF-8 records

**Final.** Case `case-33u`. Reviewed only by its author in the same session (low independence); no independent review.

The [filter](../../../examples/log-matches.tes) now scans borrowed slices
and copies a line only when it matches. The previous plan already skipped
the Boolean mask but built the entire sequence of input strings. The new
plan won all 18 paired timing comparisons. Rust remained faster on each
workload (`concl-2qj`).

| Input | Prior µs | Revised µs | Rust µs | Speedup | Allocation calls, prior → revised |
|---|---:|---:|---:|---:|---:|
| Two short records | 2.18 | 1.86 | 0.11 | 1.17× | 26 → 24 |
| No matches | 93.43 | 51.52 | 43.86 | 1.81× | 1,066 → 33 |
| Every 101st | 104.80 | 55.33 | 45.91 | 1.89× | 1,077 → 55 |
| Every seventh | 131.67 | 79.28 | 65.96 | 1.66× | 1,085 → 199 |
| Every seventh, `💡λ` separator | 128.14 | 77.10 | 65.69 | 1.66× | 1,085 → 199 |
| All match, CRLF | 300.71 | 259.24 | 204.50 | 1.16× | 1,090 → 1,081 |

Except for the tiny control, batches have 1,024 synthetic records.
Rare matches saved 439,040 requested bytes (`obs-1kw`); the mixed cases
saved 423,008 each (`obs-18a`). Even when every row had to be copied,
skipping the intermediate sequence saved 319,072 bytes (`obs-3hc`).
These totals include reallocations and do not measure peak memory.

## Scope and checks

The interpreter requires a private split list and mask feeding an ordered
filter with two or three literal presence tests. The selected output can
be reused. Sharing the input list retains the original split. The existing
direct count still skips output strings. [Tests](../../../tests/log_markers.rs)
compare reference, strict and optimized execution, including inspection,
empty separators, overlapping delimiters, empty needles, order and duplicates.
Native lowering is unchanged. The rewrite has no Lean certificate.

## Reproduction

```sh
cargo run --release --example log_records_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]' -- --matches
python notes/investigations/bn-zir2/summarize.py
```

The [benchmark](../../../examples/log_records_benchmark.rs) checks rendered
answers against Rust splitting with three prepared `memmem` finders and
borrowed output slices. Timings include JSON decoding and output formatting.
Each process rotates three paths over twelve calibrated batches on CPU 7.
Allocation runs separately. The [summary](medians.tsv) compares medians
of process medians at `77a68c94` and `775517eb`, alternating which ran
first. Rust timings use the revised binary. Three pairs, no confidence
intervals. Planning costs are excluded.
