# Spikes 11–18: what information pays for itself?

The strongest result is that **one algebraic transformation produced both a linear algorithm and a cheap update rule**. For the sum of squared differences over all ordered pairs of 4,096 values, the derived plan was 82× faster than the direct double loop. Sliding that calculation across windows of 128 values was another application of the same summary. Maintaining it was 46× faster than rebuilding the linear plan for each window.

Two different levels of evidence:

- **11–13** compile or schedule real Tessera graphs in the experimental harness.
- **14–18** test proposed operations in standalone Rust. The algebra planner takes expressions in a small postfix language. Grouped queries use hand-written candidate kernels. Neither feature is available through `tessera run`.

## Reproduce

From the repository root, run sequentially. Replace core 8 if necessary.

```sh
taskset -c 8 python3 performance/run.py buffers
taskset -c 8 python3 performance/run.py laws
taskset -c 8 python3 performance/run.py groups
taskset -c 8 uv run performance/engines.py
```

The last command consumes the preceding Rust build. It pins DuckDB 2.0.1, Polars 2.2.0 and NumPy 2.5.5. See [the first round](README.md#reproduce) for machine, flags and sampling details. Measurements were taken on the same Threadripper 9970X during development between `d7787ad` and `9740f7f`. For part of the run the verification source was being edited, so the harness used `TESSERA_LIB` pointing to an extracted `d7787ad` copy of `src/lib.rs`. The default reads the working tree.

All tables report warm medians. The harness also prints p10 and p90. Each CPU sample lasts at least 10 ms. Short timings include loop and clock overhead. Input construction, compilation and planning are excluded unless explicitly stated. These are repeatable experiments on synthetic inputs, not predictions for arbitrary applications.

## 11–12. Keep the producer's range and fuse independent sums

```tessera
twice(a) ← a + a
f(xs) ← ⟨total: sum (twice xs) ∥ energy: sum (twice(xs)²)⟩
```

The [emitter](emit.rs) derives a magnitude bound of 65,536 after doubling a signed 16-bit value. It bounds the square by 2³² and each partial sum by length times the lane bound. A failed bound requests fallback. The `Widened` producer keeps its i64 storage private and supplies a known range by construction. Widening is performed before timing, so the comparison isolates what it costs to **forget** that range after widening.

| ns/input | 16,384 | 1,048,576 | 8,388,608 |
| --- | ---: | ---: | ---: |
| Checked i64, separate loops | 0.649 | 0.646 | 0.656 |
| Fused i64, rediscover range by scanning | 0.075 | 0.122 | 0.244 |
| Fused i64, range from producer | 0.037 | 0.061 | 0.131 |
| i16, known range, separate loops | 0.056 | 0.055 | 0.055 |
| i16, known range, fused | 0.040 | 0.038 | 0.038 |

At 1M elements, keeping the fact halved the time with identical storage. With both inputs already narrow, fusion removed 31% of elapsed time. Inspect `pair_fused` in `target/performance/generated.rs`: both accumulators share one doubled lane. The experiment explicitly requests fusion and checks that all maps are vector-only integer expressions. General scheduling still needs to identify dependencies such as a reduction feeding a later map.

## 13. Reuse at last use

[buffers.rs](buffers.rs) counts consumers of each graph value, including output fields and repeated operands. An owned buffer becomes available when its last edge is consumed. An elementwise operation reads both inputs at index `i` before overwriting either. This rule would be unsafe for arbitrary gathers or views.

```tessera
f(xs) ←
  y ← xs + xs
  z ← y - xs
  ⟨a: z + y ∥ b: y - z⟩
```

At 1,048,576 elements, scheduling the same four checked maps with three slots instead of five reduced vector capacity from 40 to 24 MiB and time from 6.747 to 5.224 ns/input. At 8,388,608 elements, time fell from 6.525 to 4.584. Both paths include cloning the caller's input and allocating the pool. Capacity excludes the caller's copy and allocator overhead. The harness checks aliasing, retained inputs, empty arrays and overflow against reference execution. It compares failure versus success, not diagnostics.

## 16. Discover a cheaper algorithm by separating indices

[laws.rs](laws.rs) takes an expression `P(x,y)` made from two variables and `+`, `−`, `×`. The question is `Σᵢ Σⱼ P(xs[i], xs[j])`, including self-pairs. Define `Sₖ = Σᵢ xs[i]ᵏ`, so `S₀ = n`. Expand the expression by distributivity. Each term `c xᵃ yᵇ` contributes exactly `c Sₐ Sᵦ`. Because both axes range over the same input, `Sₐ Sᵦ` and `Sᵦ Sₐ` can be combined. Cancel zero coefficients. The remaining powers determine which moments the evaluator must build.

| Expression | Derived result | Direct | Derived | Speedup |
| --- | --- | ---: | ---: | ---: |
| `xy` | `S₁²` | 91.437 | 0.611 | 150× |
| `(x−y)²` | `2 S₀ S₂ − 2 S₁²` | 116.002 | 1.408 | 82× |
| `(xy+x)(y−x)` | `S₁² − S₀ S₂` | 169.319 | 1.413 | 120× |

Times are ns per **original input element**, `n=4096`. The direct baseline is a compiled nested Rust loop with an inlined expression, no pair matrix and no per-pair interpreter dispatch. The derived times include building the summaries. At `n=16`, the squared-distance win was only 1.9×. The third expression was especially revealing: its cubic terms vanish across all ordered pairs even though individual evaluations contain cubic work.

This is a specialized optimizer for polynomial sums. It has no rule named after any of the three workloads. It does require the separation law, exact integer arithmetic, a full Cartesian product and independent indices. A triangular pair set or floating-point evaluation would require different reasoning. Large expressions can expand considerably before simplification.

**Safety and tests.** Inputs are i8. Bound each variable by 128, add bounds for `+` and `−`, multiply for `×`, and reject intermediates outside signed i64 magnitude. The final pre-cancellation envelope times `n²` must also fit. This bounds direct partial sums and the contributions of the factored terms, including before cancellation. For squared distance, the limit is 11,863,283 elements. Rejection means the transformation lacks permission; the experiment returns `None`. This argument has not been mechanized in Lean.

The trial checks all 432 expression trees of the shape `(a op b) op (c op d)` over two variables and three operations on three inputs each. It also checks the three benchmark formulas on each of 3,906 vectors of length 0–5 over `[-128, -1, 0, 1, 127]`, plus large inputs and rejection cases.

## 17. Maintain the same answer after edits

Replacing `a` by `b` subtracts `aᵏ` and adds `bᵏ` to each retained moment. A sliding window uses the outgoing and incoming elements in exactly those roles. For these three plans the persistent state is two or three i64 counters, in addition to the input and plan.

| Expression | Rebuild 32,768 values (ns) | One edit + answer (ns) | Rebuild per window (ns) | Roll per window (ns) |
| --- | ---: | ---: | ---: | ---: |
| Product | 19,696 | 23.3 | 95.1 | 2.67 |
| Squared difference | 45,990 | 24.1 | 186.3 | 4.09 |
| Mixed | 46,016 | 24.1 | 189.2 | 4.12 |

Each edit sample includes locating and changing a value. Clock overhead is substantial at this scale. For each expression the trial checks 128 individual edits and the final timed state against a rebuild. The window test compares all 32,641 outputs at width 128, including output allocation for both plans. Window timings amortize the clock cost. These updates assume fixed length and a known old value.

## 14–15. Choose storage for the question being asked

[groups.rs](groups.rs) compares two queries. One counts distinct keys. The other keeps positive amounts and returns count and sum per key, with unspecified group order. Keys are u32 with a known domain, amounts cycle from −128 through 128, and bounded lengths keep sums in range. Dense grouping uses 16 bytes per possible key; a presence bitmap needs one bit. Both pay for initialization and scanning. The hash alternatives use Rust's standard collections.

| 65,536 rows, ns/row | Dense groups | Hash groups | Bitmap distinct | Hash distinct |
| --- | ---: | ---: | ---: | ---: |
| 8-bit domain | 0.390 | 3.988 | 0.378 | 7.365 |
| 16-bit | 1.282 | 13.829 | 0.330 | 9.071 |
| 20-bit | 7.840 | 13.606 | 0.463 | 8.987 |
| 22-bit | 45.056 | 13.621 | 0.486 | 8.975 |
| 26-bit | excluded | 13.598 | 2.423 | 8.967 |

At 22 bits the same input favors hashing for groups and a bitmap for distinct count. The dense table alone would take 64 MiB; the bitmap needs 512 KiB. Explicit limits exclude dense tables above 64 MiB and bitmaps above 8 MiB. The sparse fallback is a hash table. Neither result needs first-seen ordering.

### External comparison

| 1,048,576 rows, ns/row | Rust candidate | DuckDB | Polars |
| --- | ---: | ---: | ---: |
| 8-bit domain | 0.385 dense | 2.920 | 2.631 |
| 16-bit | 0.660 dense | 5.956 | 6.975 |
| 32-bit | 20.265 hash | 21.718 | 10.294 |

[engines.py](engines.py) validates every output row after sorting outside timing. The comparison is single-threaded, with preloaded data, a prepared SQL statement and a lazy Polars query. Python timings include dispatch and collecting output into NumPy; Rust returns a native vector. This asymmetry matters especially for large results. The specialized Rust kernel gets a domain guarantee and one fixed query. The small-domain wins justify exploring that specialization in Tessera. On wide keys Polars was about twice as fast as this prototype.

## 18. Can local measurements predict the winner?

Two trials. The first times both eligible candidates on a separate input of the same size and width, alternating order and taking one median of five samples per candidate after warmup. Calibration for both queries together cost 80–132 ms at 1M rows for the narrow cases. That is too expensive to repeat on each call.

The second fits a line for each grouping strategy from two measurements at 65,536 rows: elapsed time versus number of possible keys, using widths 16 and 22. It then predicts the winner at widths 17–21 on fresh keys and repeats with 15 of every 16 keys mapped into a 16-key hot set. Training cost 32 ms. **Nine of ten choices matched the faster measured plan.** The miss was skewed 20-bit input: dense took 411 µs versus 311 µs for hashing, a 1.32× penalty.

The model has only been tested on this CPU at a fixed row count. The miss suggests tracking observed cardinality or skew when a producer can supply it cheaply. Range alone tells us whether a representation fits, not how often a hash lookup will hit a hot key.

## What belongs in the compiler first?

Keep producer bounds and last-use information on the typed graph. They already help with programs Tessera can parse. For the next language experiment, add a way to express independent indexed reductions and expose the resulting summary in `plan`. A decisive test would be deriving the mixed expression from ordinary source, explaining the cancellation and arithmetic guard, then reusing that same summary across edits. The current prototype demonstrates those steps only in the separate expression language.
