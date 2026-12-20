# Choosing which family to try first

Follow-up: [shared interpolation grids](../shared/README.md) recover the eight lost cases by making the same questions useful to competing families.

At 11 observations, learning from earlier source matches raised the fresh score from **8/32 to 16/32**. It also lost all eight cases the original order solved. At 16 observations both orders solved 24/32; at 24 they solved all 32. Use the [router](../../src/indexed/laws/factor/router.rs) explicitly when that tradeoff suits the workload.

```rust
let mut router = index.router();
for p in training {
    router.learn(&p)?;
}
let result = router.discover(16, oracle)?;
```

`learn` credits the first source-matching fit in the original index order. Repeated polynomials count once. `ranking()` exposes factors and counts. `ranked` uses frequency order alone, while `discover` also checks whether the singleton `[1]` rules out a factor. An untrained router keeps the original order among non-unit factors. The unit fallback stays last. The original `FactorIndex::discover` remains unchanged.

For an integral residual `Q` and factor `F`, twice the singleton score equals `F(1,1) Q(1,1)`. A nonzero `F(1,1)` must divide twice the score; a zero factor requires a zero score. The observation is charged once and reused. The router defers it if the current fit would need the full budget and would not otherwise ask it. Passing this test gives no proof. Compilation still requires the source; the judge additionally checks Lean and ordered execution.

## What changed at 11 questions?

The [training tasks](../groups/first.txt) gave six distinct hits each to `x²+xy+y²` and `x²+3xy+y²`, but only five to `(x−y)²` because one formula repeated. The first two families can share queries. Moving them ahead of `(x−y)²` gained sixteen fresh cases and lost eight. The eight losses all belonged to `(x−y)²`. Screening alone did not change the success count. The learned ranking depends on the training mix and which factor receives credit for an ambiguous match.

## Results

The [protocol](protocol.md), [generator](draw.py) and [judge](../../examples/factor_trial.rs) were frozen at `7e72f14` before the [seed](seed.txt). The [new draw](first.txt) contains 30 distinct answers in 32 cases, none shared with training or replay. The last 16 cases deliberately give zero on `[1]`. The fourth family in each half was absent from training.

Each cell gives **solves / total observations**, including unsuccessful attempts. The last column is the median paired time ratio versus the original prepared family order at budget 24. Lower is faster.

| Inputs | Policy | 11 | 16 | 24 | Ratio |
|---|---|---:|---:|---:|---:|
| Replay | Original | 6 / 264 | 18 / 302 | 24 / 330 | 1.000 |
| | Screen | 6 / 264 | 18 / 284 | 24 / 312 | 0.966 |
| | Rank | 12 / 264 | 18 / 290 | 24 / 318 | 0.952 |
| | Both | 12 / 254 | 18 / 290 | 24 / 318 | 0.930 |
| | Unit only | 0 / 0 | 0 / 0 | 24 / 432 | 1.256 |
| Fresh | Original | 4 / 176 | 12 / 204 | 16 / 220 | 1.000 |
| | Screen | 4 / 176 | 12 / 194 | 16 / 210 | 0.944 |
| | Rank | 8 / 176 | 12 / 196 | 16 / 212 | 0.906 |
| | Both | 8 / 172 | 12 / 196 | 16 / 212 | 0.892 |
| | Unit only | 0 / 0 | 0 / 0 | 16 / 288 | 1.187 |
| Forced zero | Original | 4 / 176 | 12 / 204 | 16 / 220 | 1.000 |
| | Screen | 4 / 176 | 12 / 208 | 16 / 224 | 1.004 |
| | Rank | 8 / 176 | 12 / 196 | 16 / 212 | 0.967 |
| | Both | 8 / 176 | 12 / 196 | 16 / 212 | 0.949 |
| | Unit only | 0 / 0 | 0 / 0 | 16 / 288 | 1.220 |

The unit solver declines budgets below 18 without reading. On the first fresh half the combined method's median ratio improved while its summed search time increased slightly (355.93 versus 355.16 µs). On the forced-zero half screening alone spent four extra observations. Training took 819 µs on the fresh run and 874 µs on replay, excluded from search timing along with setup, Lean and execution. The observed batch savings do not repay training.

## Corrections and reproduction

The [initial replay](replay.tsv) and [initial draw](first.tsv) have a split timing field. Eight fresh proof files exceeded Lean's recursion limit, affecting 40 decisions. [Correction details](correction.md) explain the changes at `8a1ae9b`. All 840 decisions retained their formulas and observation counts. Lean accepted 42 replay and 56 fresh proof files after correction. All 144 original baseline decisions matched the prior study.

[Corrected replay](replay-corrected.tsv) · [Replay ranking](replay-index-corrected.txt) · [Corrected draw](first-corrected.tsv) · [Draw ranking](first-index-corrected.txt)

```sh
python performance/routing/check.py
python performance/routing/draw.py 1234586963557878137 | cmp - performance/routing/first.txt
cargo build --release --locked --example factor_trial
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/prepared/first.txt target/routing-replay routing
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/routing/first.txt target/routing-first routing
```

Use fresh proof directories. Timings go to stdout; preparation and training details go to stderr.
