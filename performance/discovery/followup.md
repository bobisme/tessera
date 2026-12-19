# Follow-up protocol

After the [first draw](first/results.tsv), optimize the interpreter, freeze the changes, replay seed `5325092514242400733` as a regression set, then draw one new seed. Keep both runs, including misses and regressions. Seed 42 remains the development input. No further optimizer edits between scored runs.

Use the [original scoring rules](protocol.md). The only harness changes since `1330472` are routing the timed window call through the interpreter's new `window_kernel`, reporting its selected plan and requesting an export for every newly supported choice. `rolling` uses a single writable vector. Slashes delimit independently optimized regions and intervening maps. The generator, Rust comparators, input sizes, timing loop and Lean timeout remain unchanged. Compare replay case IDs, source text and input lengths with the published first draw before reporting changes.

Count a Lean pass only when the entire export checks. Exports for mixed pipelines include a rolling identity through the pointwise maps and sparse identities for each linear region. These are separate integer theorems. They do not check the cost decision, memory reuse or the Rust bounds implementation.

## Results

Revision `084fb26`, CPU 8 on a Threadripper 9970X, Rust 1.100.1, Lean 4.36.0. All output and error comparisons passed. All 48 cases selected optimized plans in both runs, and Lean accepted all 96 exports. The original replay matches every case ID, family, input length and source. The fresh draw contains 41 distinct programs. Only the pair product expression appeared in both draws, repeated eight times per draw with different inputs.

Median per-case Tessera time divided by specialized Rust time. Lower is better. Wins require a ratio below 0.95, losses above 1.05. There were no ties.

| Family | Original | Replay | Fresh | Fresh wins / losses |
|---|---:|---:|---:|---:|
| Windows and lags | 2.010 | 1.253 | 1.268 | 0 / 16 |
| Windows with `abs` | 6.771 | 1.241 | 1.244 | 0 / 8 |
| Pair differences near `i64::MAX` | 1.122 | 1.237 | 1.221 | 2 / 6 |
| Pair sums near zero | 1.272 | 1.329 | 1.235 | 0 / 8 |
| Alternating pair products | 181.352 | 0.479 | 0.479 | 8 / 0 |
| **All** | **2.010** | **1.228** | **1.232** | **10 / 38** |

[Original data](first/results.tsv) · [Replay](replay/results.tsv) · [Fresh draw](second/results.tsv)

- **Order-sensitive bounds:** For a polynomial `Σ aⱼ(x)yʲ`, [the guard](../../src/indexed/safety.rs) tracks the extrema of ordered prefixes of each inner power. It scales both endpoints by each outer coefficient and adds the exact total of earlier rows. When all inner totals vanish, it bounds the outer coefficients once. The alternating products then avoid quadratic replay. Grouping the same values by sign still exposes the first overflow. The Rust comparator checks extrema per row, explaining why the zero-row shortcut can beat it.
- **Rolling and regional plans:** Both draws used rolling updates on all 24 window cases. The [planner](../../src/composite/recurrence/regions.rs) reuses one buffer, preserves map order and passes a safe magnitude bound through each region. It retains sparse candidates and live edit indexes. On replay, median per-case speedups against the original Tessera timings were 1.61× for linear chains and 5.15× across `abs`. Rust still won every window case.
- **Regressions:** Replay cases 24–29, 31, 33, 37 and 38 took over 5% longer than the original Tessera timings. This is a comparison across runs, so it cannot isolate a code change from host variation. The two fresh wins outside the product family (25 and 27) simplify to odd powers of differences, whose sums cancel. The trial gives little evidence of a broad advantage over specialized Rust.

From a checkout of `084fb26`, use new output directories:

```sh
mise x lean@4.36.0 -- python3 performance/discovery/run.py target/replay --seed 5325092514242400733
mise x lean@4.36.0 -- python3 performance/discovery/run.py target/second --seed 18191431116673793711
```
