# Counting nonempty fields without copying each string

**Final.** Case `case-2ih`. Reviewed only by its author, in the same session (low independence); no one else has checked it.

## Answer

For all five inputs, fusion reduced median interpreter time and requested allocation bytes. Hand-written Rust remained faster throughout (`concl-2qf`). The largest gain came from thousands of adjacent separators. A single long field gained little (`obs-12e`).

| Input | Plain µs | Fused µs | Rust µs | Plain / fused |
|---|---:|---:|---:|---:|
| Six bytes | 1.749 | 1.025 | 0.071 | 1.71× |
| 8,192 separators | 2,172.962 | 24.468 | 19.637 | 88.81× |
| One 64 KiB field | 10.784 | 9.347 | 7.767 | 1.15× |
| Unicode fields | 1,275.538 | 53.315 | 24.167 | 23.92× |
| Tab-separated log fields | 1,580.213 | 91.533 | 53.643 | 17.26× |

Unicode requested bytes fell from 4,217,694 to 64,838 (`obs-3ey`). The log input needed 33 allocation calls versus 12,348 before fusion (`obs-2lv`). [Raw results](results.tsv) include reallocations at the requested new size. Totals are cumulative; they do not measure peak memory.

## Reproduce

From the repository root on Linux, choose an available CPU:

```sh
cargo run --release --example field_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
```

The [benchmark](../../../examples/field_benchmark.rs) ran on CPU 7 of a Threadripper 9970X. It links the [program](../../../examples/field-count.tes) once, comparing ordinary execution to the same plan with data optimizations disabled. Each measured call includes JSON decoding and result formatting. Rust decodes directly to two owned strings, then uses `split`, `trim`, `filter` and `count`. The harness checks equal output, calibrates batches, rotates order over nine rounds and counts allocations separately. The recorded run preceded a Clippy cleanup of the calibration loop.

## Scope and limits

Synthetic inputs, one machine, no independent repetitions across hosts. These are literal delimiters without quoting or escaping. The interpreter recognizes a specific checked graph and borrows the pieces. It asks whether any scalar in a piece lies outside Unicode White_Space. Only such pieces survive trimming. Input decoding and interpreter bookkeeping still allocate. The original error branch handles an empty separator. Retained fields, inspection, strict verification and metered execution keep the original path. Native code generation is unchanged. The rewrite has differential tests and no Lean certificate.
