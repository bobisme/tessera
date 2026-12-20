# Sharing observations across competing families

At 11 observations the [previous learned order](../routing/README.md) solved 16 of 32 tasks. A shared grid solved **24 of 32** on both replay and a new draw. It recovered all eight previously lost cases. The same nine interpolation inputs and two validation inputs worked for all three represented families. The fourth family needed the general fallback.

## Why the same questions work

Each factor leaves a symmetric quotient to determine. At total degree six a quadratic factor leaves nine unknown coefficients. The previous implementation independently chose nine linearly independent rows for each system. Switching factors could require additional inputs.

[`FactorIndex::shared`](../../src/indexed/laws/factor/shared.rs) tries each input against every unfinished system. It keeps the input only when it adds an independent equation to **all** of them. Smaller systems use prefixes of the same grid. Preparation can fail if this greedy rule stalls; `FactorIndex::new` remains available for independent grids.

```rust
let index = FactorIndex::shared(&factors, 6)?;
let result = index.discover(11, oracle)?;
```

`discover` tries factors in supplied order. `fixed` and `adaptive` collect distinct integral fits of the same size, starting with the smallest systems. Both require agreement with all cached answers, at least two validation inputs and a single surviving polynomial within that size. They abstain on unresolved ambiguity. `adaptive` minimizes the sum of squared prediction bucket sizes over unused validation inputs. The source check and Lean obligations still apply. Finite agreement does not prove uniqueness across all formulas.

## Frozen results

The [protocol](protocol.md) and [judge](../../examples/factor_trial.rs) were frozen at `bf2c0f8`. [Replay inputs](../routing/first.txt) · [Replay traces](replay.tsv) · [Seed](seed.txt) · [New draw](first.txt) · [New traces](first.tsv). The new draw contains 31 distinct answers, four also seen on replay. These are generated tasks from the same families. The second half forces all singleton answers at `[1]` to zero.

Cells show **solves / total observations** including unsuccessful searches. Median times are µs per search at budget 24, excluding preparation, proofs and execution.

| Draw and half | Search | 11 | 16 | 24 | Median µs |
|---|---|---:|---:|---:|---:|
| Replay, first | Original | 4 / 176 | 12 / 204 | 16 / 220 | 18.15 |
| | Learned + singleton | 8 / 172 | 12 / 196 | 16 / 212 | 15.58 |
| | Shared | 12 / 172 | 12 / 184 | 16 / 204 | 19.02 |
| | Fixed | 12 / 172 | 12 / 184 | 16 / 204 | 19.04 |
| | Adaptive | 12 / 172 | 12 / 184 | 16 / 204 | 16.78 |
| Replay, forced zero | Original | 4 / 176 | 12 / 204 | 16 / 220 | 19.27 |
| | Learned + singleton | 8 / 176 | 12 / 196 | 16 / 212 | 16.52 |
| | Shared | 12 / 172 | 12 / 184 | 16 / 204 | 18.36 |
| | Fixed | 12 / 172 | 12 / 184 | 16 / 204 | 18.08 |
| | Adaptive | 12 / 172 | 12 / 184 | 16 / 204 | 18.17 |
| New, first | Original | 4 / 176 | 12 / 204 | 16 / 220 | 17.68 |
| | Learned + singleton | 8 / 173 | 12 / 196 | 16 / 212 | 16.36 |
| | Shared | 12 / 172 | 12 / 184 | 16 / 204 | 17.01 |
| | Fixed | 12 / 172 | 12 / 184 | 16 / 204 | 16.86 |
| | Adaptive | 12 / 172 | 12 / 184 | 16 / 204 | 16.85 |
| New, forced zero | Original | 4 / 176 | 12 / 204 | 16 / 220 | 17.98 |
| | Learned + singleton | 8 / 176 | 12 / 196 | 16 / 212 | 15.46 |
| | Shared | 12 / 172 | 12 / 184 | 16 / 204 | 17.14 |
| | Fixed | 12 / 172 | 12 / 184 | 16 / 204 | 17.21 |
| | Adaptive | 12 / 172 | 12 / 184 | 16 / 204 | 17.27 |

At 24 observations the learned order was faster at the median in each half. Shared preparation took 167 µs on [replay](replay-index.txt) and 146 µs on the [new draw](first-index.txt), each measured once. The independent index took 152 and 136 µs respectively, medians of 11 builds.

All 192 fixed/adaptive trace pairs were identical. The improvement comes from the shared grid. In a separate post-trial regression test, a deliberately chosen polynomial difference vanishes on `[0,1]` and both fixed checks. Adaptive validation chooses a distinguishing input and finishes in three observations; fixed requires four. This constructed example is excluded from the scores.

All 960 rows are retained. Both baseline arms reproduced the earlier 192 decisions. Lean accepted 32 proof files per run, reusing identical proofs within a task. No returned conjecture failed its source or proof check.

```sh
python performance/shared/check.py
python performance/routing/draw.py 638472110334729665 | cmp - performance/shared/first.txt
cargo build --release --locked --example factor_trial
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/routing/first.txt target/shared-replay shared
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/shared/first.txt target/shared-first shared
```

Choose fresh proof directories. Traces go to stdout; setup costs go to stderr.
