# Repeated UTF-8 indexing on one CPU

**Final.** Case `case-20p`. Reviewed only by its author, in the same session (low independence); no one else has checked it.

The [interpreter](../../../src/composite/scalars/data_plan/gather.rs) recognizes
`map(i ↦ text[i], positions)` for a captured string. The adaptive path had
lower median time on all twelve inputs. The best Rust path was faster in
each case (`concl-2q2`). These times include JSON input and formatted output.

| 16,384 requests | Source ms | Adaptive ms | Speedup | Best Rust ms |
|---|---:|---:|---:|---:|
| ASCII ascending | 8.46 | 1.78 | 4.74× | 0.13 |
| ASCII repeated last | 13.13 | 1.87 | 7.04× | 0.13 |
| ASCII random | 13.36 | 2.68 | 4.98× | 0.29 |
| Mixed ascending | 22.38 | 3.06 | 7.32× | 0.75 |
| Mixed repeated last | 43.86 | 3.57 | 12.28× | 1.00 |
| Mixed random | 25.36 | 4.04 | 6.27× | 1.06 |

Only mixed random access increased requested allocation: 8,160 bytes
across eight allocations including reallocations (`obs-1y5`). The three-query
controls improved by just 1.04–1.08× and the eight-character cases by
1.44–1.52× (`obs-22l`, `obs-2ps`). [All results](results.tsv).

## Why this avoids quadratic traversal

The cursor remembers the byte start of the last scalar. Ordered reads
advance from there; equal positions reuse that start. After two backwards
jumps in a batch of at least eight, long jumps use a table with one byte
offset per 32 scalars. It extends only as far as needed. Each new block
is traversed once to build the table, and each lookup from a checkpoint
decodes at most 32 scalars. Earlier restarts are bounded by a constant.
For `q` positions in `n` scalars, this costs O(n + q) time, with constant
auxiliary space on ascending input. Dense ASCII uses direct byte lookup.
The thresholds are heuristics. Positions remain Unicode scalar indices.

The output still materializes a sequence of runes. The interpreter visits
requests in order and attributes bounds failures to the original index
operation. Strict verification, inspection and metering keep source
execution. Native lowering is unchanged. The rewrite has differential
tests, no Lean certificate.

## Reproduce

Run on a Linux host with CPU 7 available:

```sh
cargo run --release --example rune_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
```

The [benchmark](../../../examples/rune_benchmark.rs) links the [example](../../../examples/rune-gather.tes)
once and compares data optimizations off and on with three typed Rust
implementations: a restarting cursor, a full byte-offset table and a
character vector with ASCII shortcut. The table above takes the minimum
Rust median per row. All outputs must match. Ten calibrated batches rotate
execution order. Allocation counts are collected separately. The recorded
run used `fc8cc17a` on a Threadripper 9970X, before a Clippy cleanup of
timing sample storage. Single run, synthetic inputs, no confidence intervals.
Small differences may be noise.
