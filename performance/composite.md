# Composite programs: performance spikes 25–32

See [spikes 33–40](fusion.md) for the subsequent native optimization and updated benchmarks. The timings here describe the original compiler.

[analyze.tes](../examples/analyze.tes) mixes a pipeline, two helpers, an indexed reduction, real arithmetic and a ranked prefix:

```tessera
mean(xs) ← sum(xs) ÷ length(xs)
distance(v) ← ∑i,j (v[i] - v[j])²
analyze(xs) ←
  ys ← xs → positive
  μ ← mean(ys)
  ⟨ count: length(ys)
    mean: μ
    variance: mean((map(toF64, ys) - μ)²)
    distance: distance(ys)
    largest: ys → sort → reverse → take(3) ⟩
```

```sh
cargo run -q -- plan examples/analyze.tes
cargo run -q -- inspect examples/analyze.tes examples/stats.txt
cargo run -q -- run examples/analyze.tes examples/stats.txt
cargo run -q -- build examples/analyze.tes -o target/analyze-report
target/analyze-report < examples/stats.txt
# ⟨count: 5, mean: 3, variance: 2, distance: 100, largest: [5, 4, 3]⟩
```

Use a fresh destination in an existing directory. `build` invokes `rustc --edition 2024 -O -C target-cpu=native` and publishes the executable via a hard link. It reads whitespace-separated i64 values from stdin. Checked failures return a nonzero exit status and a generic message. Use `run` for source diagnostics. `plan examples/analyze.tes --rust` prints the standalone source. For the older pure indexed fragment, `plan --rust` still exports its array-valued kernel; `build` produces a CLI binary for either fragment.

## 25–27. One typed graph, two execution paths

The pipeline parser now accepts an indexed sum as a scalar expression over a named integer vector. `tessera::composite::Program::parse` uses the same binding, helper expansion, type checks and node arena as the ordinary language. CLI execution selects this mode for source containing `∑` and `[`. Ordinary `tessera::parse` remains the entry point for the selection verifier. Mixed graphs do not accept contract headers or issue Lean certificates.

`inspect` evaluates in source order, including both axes of every pair sum. It can be quadratic. `run` consults the [schedule](../src/composite/schedule.rs). For each source vector, the planner compares estimated scalar operations in all direct reductions with the cost of building the highest needed power and finishing the fields. These are heuristics. In this example, after filtering, direct work is estimated at `5n² + n`, shared work at `6n + 18`. Count, integer sum and distance share the filtered vector's `S0`, `S1` and `S2`. The distance formula is `2 S0 S2 − 2 S1²`.

The evaluator tracks the maximum absolute value and checked i128 sums. Each consumer must pass its own conservative i64 guard. When a summary is invalid or a guard fails, the evaluator executes that operation directly. This matters for cancellation: a final sum that fits can still overflow partway through. The native backend collects speculative wrapping moments but only reads them when the corresponding bound guarantees exactness. Both paths preserve checked fallback, which can revert to quadratic work.

The planner bypasses a sort and optional reverse only when each has a single consumer ending in strict `take`. For integer values, equal elements are indistinguishable. The [prefix implementation](../src/composite/prefix.rs) uses bounded insertion at `k ≤ 16` and `k ≤ n/8`, partition plus prefix sort up to `n/2`, and full sort above that. A short input still fails. This rule does not apply to frequency ranking with first-seen ties.

The [native backend](../src/composite/native.rs) materializes the filtered vector once. It defers real elementwise maps consumed by sums, so the centered and squared vectors need no storage in this report. It keeps the original order of floating-point additions. A length-only observation must still evaluate a potentially failing map. Count tables and contract headers are outside native coverage. There is no automatic multicore scheduling in this implementation.

## 28–29 and 31. Queries and edits

The [Rust API](../src/composite/queries.rs) takes expected usage and a workspace estimate in bytes:

```rust
use tessera::composite::{Program, Workload};
let report = Program::parse("f(x) ← ⟨top: x → sort → reverse → take 2 ∥ energy: ∑i x[i]²⟩")?;
let mut live = report.live(vec![2, 4, 4, 7, 9, 3], Workload {
    reads: 100, edits: 10, bytes: 8192,
});
assert_eq!(live.replace(4, 1)?, "⟨top: [7, 4], energy: 95⟩");
```

`Program::ranges(xs, ranges, bytes)` takes half-open input intervals. If total visits exceed twice the input length and the table fits, it builds prefix moments and subtracts endpoint rows. `live` retains small summaries and optionally a counted `BTreeMap` for rank queries. It estimates the cost of repeated scans versus building and editing an ordered index, budgeting 64 bytes per input item for that index. These estimates exclude allocator overhead, input ownership and output memory. A zero budget forces recomputation.

Both apply to raw input and a direct `positive` filter. An edit removes the old contribution and adds the new one. A failed edit restores the input and rebuilds state. The high-water magnitude bound can be conservative after removing an outlier. If all fields are covered, execution can skip reading the full vector. The five-field report still rescans for ordered variance. Neither constant-time updates nor constant-time ranges apply to every program.

## 30. Separable, non-polynomial features

[separable.tes](../examples/separable.tes) uses `∑i,j abs(xs[i]) × abs(xs[j])` and sign products. The frontend factors a uniform feature on every read into one vector transformation per source and feature. The ordinary polynomial planner then acts on the resulting vector. Two absolute-value sums share the same transformation. `abs(i64::MIN)` fails. This experiment handles `abs` and `sign` uniformly applied to individual reads. Mixed features inside one reduction and `abs(xs[i] - xs[j])` are outside this grammar.

## 32. Measurements and checks

```sh
cargo test --test composite
taskset -c 8 python3 performance/run.py reports
```

[The harness](reports.rs) checks generated output against hand-written Rust and compares nine timed batches of at least 15 ms each on a Threadripper 9970X. Inputs are `73i mod 251 − 125`. All timings below are warm medians in microseconds, including output formatting, excluding compilation, input generation, CLI startup and text parsing. The hand-written baselines assume these inputs fit; generated code includes guards. The direct baseline uses a nested pair loop and a full sort. The tuned baseline uses the same algebraic identity and tracks three largest values.

| Input elements | Direct Rust | Tuned Rust | Graph | Compiled report |
| ---: | ---: | ---: | ---: | ---: |
| 64 | 0.589 | 0.323 | 1.721 | 0.487 |
| 4,096 | 120.296 | 3.200 | 21.952 | 5.144 |
| 65,536 | skipped | 46.043 | 460.321 | 67.198 |

At 4,096 inputs the compiled report was 23× faster than the direct baseline and took 61% longer than the tuned implementation. At 64 elements the direct loop was already competitive. The timing gap depends on input size and on how many values survive filtering.

Two separate repeated-query trials used 65,536 input elements:

| Workload | Recompute | 8 MiB workspace |
| --- | ---: | ---: |
| 128 sum and distance intervals of length 32,768, including prefix construction | 17,684 µs | 473 µs |
| Build live energy and top-three state, including input clone | 77 µs | 825 µs |
| Replace one value and return energy and top three | 146 µs | 0.536 µs |

The extra build cost paid back after about six edits here. This input has few distinct values. More distinct keys can increase index cost. These figures do not describe the five-field variance report.

The [integration suite](../tests/composite.rs) covers CLI builds and execution, shared and observable sort producers, reference agreement for multiple cutoffs and both orders, retained duplicate keys, range boundaries, invalid edits, conservative overflow replay, and independent enumeration of the transformed pair sums. Six generated programs are compiled together and checked against the direct graph for values or failure. These tests are empirical evidence. The standalone integer identities from [spike 21](indexed.md) do not certify the mixed compiler, real arithmetic or generated executable.
