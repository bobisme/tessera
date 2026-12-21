# Single-literal presence in log pipelines

**Final.** Case `case-2r6`. Reviewed only by its author in the same session (low independence); no independent review.

With a reused plan, [one literal](../../../examples/log-error.tes) now
uses a prepared `memmem` finder directly. Recognizing the predicate also
enables the existing borrowed split, filter and count paths. The combined
change won all 60 reused-plan pairs. Rust had the lowest median in each
case (`concl-3nh`).

| `ERROR` in 6 of 512 lines | Prior µs | Revised µs | Rust µs | Speedup | Allocation calls |
|---|---:|---:|---:|---:|---:|
| Boolean map | 580.44 | 39.15 | 17.59 | 14.83× | 10,828 → 1,064 |
| Filter | 574.06 | 12.73 | 9.78 | 45.11× | 10,323 → 43 |
| Count | 574.16 | 11.93 | 9.16 | 48.13× | 10,318 → 29 |

The map takes an array of strings. Filter and count take a multiline
string and newline separator. On repeated `ERRO` prefixes with no match,
speedups were 7.93×, 10.26× and 10.41× respectively (`obs-qco`, `obs-3ec`,
`obs-3ae`). [All timings](medians.tsv) include JSON input and rendering.

## Planning changes the comparison

For two lines, a reused plan took 0.85–1.30 µs. Rebuilding the scalar plan
each time took 52.66–72.57 µs including execution. On this measure the
revised medians were only 1.05–1.06× faster than the prior version;
map and filter each lost one pair. The Rust control rebuilds only its
finder. The comparison does not isolate finder preparation from the rest
of scalar planning. Five pairs per case, no confidence intervals.
Project loading and linking are excluded.

## Scope and reproduction

The [recognizer](../../../src/composite/scalars/data_plan/markers.rs)
requires the complete ordered `text.find(line, "ERROR") ≠ None()`
shape, with any string literal. Dynamic queries, returned spans and
additional fallible branches retain source behavior. [Tests](../../../tests/log_markers.rs)
cover empty strings, repeated prefixes, multibyte text, combining marks,
inspection and strict execution. Native lowering is unchanged. No Lean
certificate was added.

```sh
cargo run --release --example single_marker_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
python notes/investigations/bn-37z6/summarize.py
```

The [harness](../../../examples/single_marker_benchmark.rs) checks outputs
against Rust and rotates three paths over twelve calibrated batches.
Allocation is measured separately. Process pairs alternated order on CPU 7
at `e915c9ec` and `90a1f6c9`. The second command reports medians of five
process medians per version, using the revised binary for Rust.
