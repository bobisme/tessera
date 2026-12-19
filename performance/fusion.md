# Fused positive reports: performance spikes 33–40

The source of [analyze.tes](../examples/analyze.tes) is unchanged. `tessera build`
and the mixed `plan --rust` export now specialize a family of positive-filter
reports. `run` still evaluates the scheduled graph, and `inspect` is the direct
oracle.

```sh
cargo run -q -- plan examples/analyze.tes
cargo run -q -- build examples/analyze.tes -o target/fused-report
target/fused-report < examples/stats.txt
cargo test --test composite
taskset -c 8 python3 performance/run.py reports
taskset -c 8 python3 performance/run.py reports calibrate
taskset -c 8 python3 performance/run.py reports holdout
```

## What changed

33. The [benchmark](reports.rs) retains the original direct and tuned Rust
baselines. A separate AVX-512 Rust implementation computes vector moments
and checks whether each block can improve third place before updating a
scalar leaderboard. All three assume valid, bounded inputs. The generated
program still checks short inputs and arithmetic.
34. The [compiler](../src/composite/fusion.rs) follows typed edges, including
unused bindings. It requires a positive filter on the input, descending
top 1–3, and supported consumers: count, sum, guarded indexed formulas
using moments through degree two, division by count, centered squares
and their sum. Exposing a raw intermediate vector keeps the generic path.
The scalar plan and integer-only SIMD plan need no temporary vector.
35. The [SIMD implementation](../src/composite/positive.rs) processes eight
i64s per block, accumulating positive counts, sums, squares and maxima.
For ordered variance, [compress stores](https://doc.rust-lang.org/core/arch/x86_64/fn._mm512_mask_compressstoreu_epi64.html)
pack the selected values into a buffer with capacity for the full input.
The second pass uses the source order of subtractions, squares and additions.
36. Each lane retains its largest k keys with min/max operations. A discarded
key already has k keys at least as large in its lane. Merging the lane winners
therefore gives the global top k including multiplicities. Zero pads incomplete
lanes; the positive count must reach k.
37. One variant multiplies signed 32-bit halves into 64-bit products. A
full-width maximum checks the assumption before use. The default uses i64.
Speculative wrapping moments are consumed only after the sum and original
per-expression bounds pass. Guard failure replays the generic checked kernel,
which can take quadratic time. The nonempty count and bounded integer mean
keep the centered squares and their total finite for an addressable i64 slice.
38. At 4,096 elements an initial comparison measured 5.74 µs for scalar fusion,
5.04 µs for SIMD with a filtered rescan, 1.70 µs for packed narrow products and
1.70 µs for packed full-width products. Removing the allocation cost more
than it saved on this variance workload.
39. `reports calibrate` minimizes the sum of each chosen time divided by the
best time at that size over ten training sizes from 16 to 16,384. The local
fit selected scalar below 32 elements and packed i64 above. The threshold is
embedded in generated code; calibration is offline and can vary between runs.
Without x86-64 AVX-512F and DQ the kernel uses scalar fusion. Integer reports
skip packing regardless of the fitted variance policy.
40. `reports holdout` checks five distributions on a different length and
a second graph, [peaks.tes](../examples/peaks.tes). The graph combines energy,
pair products, sum and top two. Its reference enumerates pairs. These are
held out of calibration; they are small, synthetic workloads.

## Measurement

Threadripper 9970X, CPU 8, rustc 1.100.1, release with `target-cpu=native`.
Warm microseconds per full formatted report, median of nine batches of at
least 15 ms. Includes temporary allocation and output construction; excludes
compilation, process startup, parsing and input generation. The original
distribution is `73i mod 251 − 125`. The independent SIMD baseline is
compiled only when the compiler target supports the required instructions.

| Elements | Direct Rust | Tuned Rust | SIMD Rust | Generic native | Fused native |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 0.579 | 0.326 | 0.252 | 0.503 | 0.268 |
| 4,096 | 119.749 | 3.227 | 1.788 | 4.991 | 1.693 |
| 65,536 | skipped | 50.015 | 25.665 | 74.773 | 22.996 |

At 4,096 elements the second through eighth sorted batch times were
1.693–1.695 µs for fused native, 1.786–1.788 for SIMD Rust and 3.222–3.231
for tuned Rust. SIMD Rust won at 64. The 1.5 µs stretch goal remains open.
Cycle sampling with `perf record` on an initial packed variant put about
46% of samples on the centered-square expression. Reassociating the
floating-point sum could change the report.

Held-out trials, 4,099 elements per row, same units:

| Input | Tuned Rust | SIMD Rust | Fused analyze | Generic peaks | Fused peaks |
| --- | ---: | ---: | ---: | ---: | ---: |
| Sparse positives | 1.521 | 1.018 | 0.909 | 1.579 | 0.416 |
| Mixed signs | 3.720 | 2.042 | 1.919 | 4.357 | 0.422 |
| Dense positives | 6.615 | 2.974 | 2.842 | 7.061 | 0.418 |
| Ascending | 7.364 | 5.172 | 2.546 | 10.497 | 0.406 |
| All equal | 4.875 | 2.640 | 2.507 | 5.098 | 0.374 |

The SIMD Rust comparator frequently updates its leaderboard on ascending
input. Its other margins are smaller. These numbers compare specific
implementations on one CPU. The compiler emits Rust itself, and a handwritten
implementation could adopt the same lane strategy. The differential tests
exercise guard rejection, short takes, duplicate ranks, signed extremes and
all SIMD tail lengths. This backend has no Lean certificate.
