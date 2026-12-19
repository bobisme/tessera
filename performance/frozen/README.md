# Performance 41–45: frozen programs

For subsequent results on these same cases see [spikes 46–51](specialize.md).

The [protocol](PROTOCOL.md) and [50 cases](cases.txt) were committed at
`377b643` before compiler work. Each row is a small array program paired with
a Rust expression. This is an in-house microbenchmark suite. It measures
operations inside applications, including row-major image differences and
frequency queries. It does not exercise a general image type, joins, file I/O
or complete application workflows. The optimizer has no access to the case
list. We used the measured losses to prioritize general rules.

## Scorecard

On one Threadripper 9970X core with rustc 1.100.1, the original compiler
supported 12/50 and met the 2× threshold on 3/50. Adding missing stages
and frequency exports brought coverage to 50/50 and the score to 11/50.
After optimization, **48/50 met the threshold in each of three runs**.
The cross-case median of Tessera time divided by Rust time was 1.281,
1.291 and 1.297. Tessera was faster on 6, 6 and 5 cases respectively.

Raw [run 1](v1-1.tsv), [run 2](v1-2.tsv), [run 3](v1-3.tsv): columns are
case name, Rust µs, Tessera µs, ratio, and verdict. Two misses persisted:

| Case | Rust µs, run 1 | Tessera µs | Ratio |
| --- | ---: | ---: | ---: |
| `log_distinct` | 0.1255 | 0.3401 | 2.709 |
| `puzzle_checksum` | 2.2289 | 4.9101 | 2.203 |

Rust knows the key range in advance. Tessera checks the span before using
a bitmap. The checksum also materializes absolute values and ranked keys.

Supplementary scalar queries, µs per call, on the same inputs:

| Query | NumPy | Polars | DuckDB | CBQN | Tessera, run 1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Distinct keys | 44.136 | 117.645 | 254.088 | 1.919 | 0.340 |
| Sparse absolute sum | 1.495 | 43.322 | 185.316 | **0.173** | 0.249 |
| Pairwise squared distance | 2.980 | 67.863 | 328.793 | 0.353 | 0.239 |

[The separate comparison](engines.py) checks scalar values and times warm
queries, including Python dispatch for the first three columns. It uses a
prepared SQL statement and a prebuilt Polars expression. Tessera includes
formatting. These measurements are sensitive to fixed overhead at 4,096
elements and do not establish engine throughput at scale.

## Try the compiler

```sh
cargo run -q -- plan examples/trends.tes
cargo run -q -- build examples/trends.tes -o target/trends
seq 1 10 | target/trends
# ⟨rises: 3, total: 21, energy: 147, spread: 0⟩
```

For this example, consecutive seven-day totals differ by the incoming
reading minus the outgoing reading. Native execution can skip building
both the windows and the filtered array. It needs only the count, sum
and sum of squares of positive differences. A failed bound sends execution
back to the checked graph, even when the differences alone would fit.
`inspect` enumerates each pair directly; `run` uses the graph interpreter;
`build` enables native stream extraction. Use an unused output path.

* **41.** [Stage descriptors](../../src/composite/stages.rs) supply the name,
  width, shape description, arithmetic envelope, update description, failure
  and estimated cost. `lagDiff k` subtracts the earlier endpoint, `windowSum k`
  sums overlapping complete windows, `rowSum k` sums disjoint complete rows
  and drops a partial tail, and `scanSum` emits inclusive prefix sums. Widths
  must be positive. `abs` rejects the signed minimum. These extensions use
  the composite frontend. The existing contract verifier has a separate
  supported fragment.
* **42–43.** [Stream extraction](../../src/composite/stream.rs) takes the union
  of powers actually needed by indexed consumers, counts and sums. It also
  fuses fixed-shape integer arithmetic and reverse operations into multiple
  sum consumers. Integer top-k has bounded storage for small k. A sole length
  observation of ranked frequency keys needs just a key set; small key spans
  use a bitmap. Observable rankings preserve first occurrence on ties.
  Other shapes and unsupported consumers retain the materialized kernel.
* **44.** [Bounded equality saturation](../../src/composite/extract.rs)
  enumerates equivalent window/difference chains and removes unit windows.
  It prefers fewer materializations, then lower estimated work. This is a
  small finite search with a 128-expansion budget and a 64-stage cutoff.
  Both original and selected bounds must pass. A selected plan that cannot
  stream falls back to conventional lowering.
* **45.** Rolling sums subtract the outgoing item and add the incoming item.
  For editable summaries and ranked indexes, the planner derives the
  contribution of a single item through chains of `positive`, `abs` and
  `sign`. The same projection supports prefix tables for ranges. Operations
  with overlapping dependencies can still require replay on edits.

## Reproduce

```sh
taskset -c 8 cargo run -q --example frozen
mise x lean@4.36.0 -- lean target/frozen/Algebra.lean
mise x lean@4.36.0 -- cargo test --test composite -- --include-ignored
BQN=/path/to/BQN taskset -c 8 uv run performance/frozen/engines.py
```

[The driver](../../examples/frozen.rs) writes individual `.tes` programs,
generated Rust, the comparison executable and the Lean export under
`target/frozen/`. It checks the direct interpreter on 512 inputs and
generated code against the handwritten Rust on 512 and 4,096. All output
strings must match. The baselines in [base.rs](base.rs) use bounded-input
assumptions, including direct addressing and a one-word set for small keys.
They are independently written implementations, with no external expert
review. The harness aborts on result disagreement.

Lean checks all 14 indexed formulas over arbitrary integer lists, plus
[general lemmas](../../verification/Streams.lean) for rolling updates,
window and difference exchange, result lengths, masking, ranks and edits.
The test also mutates the sliding identity and requires rejection. These are
mathematical identities. Linking each rewrite use to a checked derivation,
proving machine bounds, and verifying the Rust implementation, including
bitmaps and generated loops, remain outside the proof boundary.
