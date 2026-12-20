# Reusing factor interpolation systems

Follow-up: [choosing a family](../routing/README.md) tests learned ordering and an early divisibility check separately.

On a new draw, preparing the [learned family search](../groups/README.md) once reduced median per-query time by **78%** compared with rebuilding it. Preparing the general polynomial solver reduced its time by **73%**. Setup affects the choice: over 24 queries the prepared general solver was still 30 µs cheaper in total, while the learned search needed 102 fewer observations.

## What is reusable?

The factor and degree bound determine the interpolation grid, independent rows and elimination steps. They do not depend on oracle answers. [`FactorIndex`](../../src/indexed/laws/factor.rs) stores the resulting sparse equations. Each search starts with a fresh answer cache, substitutes observations in the original order and stops a fit at the first nonintegral or oversized coefficient. Elimination errors are deferred until the search reaches that factor with a sufficient budget.

```rust
let unit = Factor::unit();
let groups = book.factor_families();
let mut factors: Vec<_> = groups.iter().map(|g| &g.factor)
    .filter(|f| f.coefficients().len() <= 7).collect();
factors.push(&unit);
let index = FactorIndex::new(&factors, 6)?;
for program in programs {
    let result = index.discover(24, |xs| program.reference(xs).map(|v| v[0]))?;
    if let Some(fit) = result.fit {
        // Still a conjecture: require the original source before compiling.
        let plan = fit.law.compile(&program);
    }
}
```

The index borrows the factors. Rebuild it when changing the degree, library or search order. The implementation preserves the ranking and query sequence. It does not learn a new ranking or skip oracle calls.

## Matched comparison

The [protocol](protocol.md) and [runner](../../examples/factor_trial.rs) were frozen at `166fce6`. The general solver uses the unit factor. The family search tries the same eight mined factors in the same order, then the unit factor. Both use the sparse solver; the baseline builds each system when needed. At budget 24 all methods solved every case. Below, ratios are medians of prepared/rebuilt time per query, excluding setup. Each subset had all wins under the predeclared 5% threshold, with no ties or losses.

| Run | Solver | First 18, represented | Last 6, unseen | All 24 | Setup µs | Total µs rebuilt → prepared including setup |
|---|---|---:|---:|---:|---:|---:|
| Replay | General | 0.256 | 0.375 | 0.292 | 46.57 | 1562 → 519 |
| Replay | Families | 0.235 | 0.179 | 0.221 | 138.30 | 1886 → 554 |
| New draw | General | 0.253 | 0.384 | 0.273 | 45.94 | 1623 → 525 |
| New draw | Families | 0.230 | 0.179 | 0.219 | 140.24 | 1914 → 555 |

Totals sum the 24 per-query median timings and add one median build for the prepared path. On the new workload the family index recovers its own preparation cost in roughly three queries at the measured average savings. Comparing the two **prepared** methods, the family search took 415 µs across the 24 queries versus 479 µs for general search before setup. Its larger setup cost reverses that result for this batch. On both draws the family search used 330 observations versus 432. At budget 16 it solved 18/24; the general solver needs 18 observations to start.

All 288 paired reports matched. All 144 replay decisions, observation counts and formulas matched the previous study. Each draw included 23 distinct answers; no answer repeated across draws. Lean accepted 42 proof files per draw, reusing identical proof text within tasks. [Tests](../../tests/factors.rs) additionally compare query traces and injected oracle errors. Search timings exclude group mining, Lean and final program execution.

[Replay](replay.tsv) · [Replay setup](replay-index.txt) · [Seed](seed.txt) · [New inputs](first.txt) · [New timings](first.tsv) · [New setup](first-index.txt)

```sh
python performance/prepared/check.py
python performance/groups/draw.py 16696385393872155872 | cmp - performance/prepared/first.txt
cargo build --release --locked --example factor_trial
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/groups/first.txt target/prepared-replay prepared
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/prepared/first.txt target/prepared-first prepared
```

Choose fresh proof directories. The runner prints TSV to stdout and index details to stderr.
