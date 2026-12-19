# Spike 43: held-out algorithm discovery

**[Follow-up results](followup.md#results):** after adding rolling updates and order-sensitive arithmetic checks, Tessera selected plans for every replay and fresh case. The fresh median time ratio was 1.23× Rust.

In the original trial Tessera selected an optimized plan on **30 of 48 cases**. All 48 passed the output and failure comparisons. Lean accepted every selected plan's export. Against specialized Rust, Tessera won once, lost 47 times and took **2.01×** as long at the median. Even among the 30 selected plans, the median time ratio was 1.40.

The [protocol](protocol.md), [generator and Rust baselines](trial.rs) and [runner](run.py) were committed at `1330472` before drawing the [seed](first/seed.txt). The first draw is the reported run. No cases were removed. There are 41 distinct source strings: the eight cancellation cases deliberately reuse one expression with different data. This measures generalization to new instances within known families. The benchmark authors knew the optimization rules.

## First draw

[Raw source, plans, times and Lean outcomes](first/results.tsv) · CPU 8, AMD Ryzen Threadripper 9970X, rustc 1.100.1 release, Lean 4.36.0. Each ratio is the median of individual Tessera/Rust ratios. Lower is better. Wins and losses use a 5% margin.

| Family | Selected | Lean passed | Median ratio | Wins | Losses |
|---|---:|---:|---:|---:|---:|
| Windows and lags | 14/16 | 14/14 | 2.01 | 0 | 16 |
| Windows with `abs` | 0/8 | — | 6.77 | 0 | 8 |
| Pair differences near `i64::MAX` | 8/8 | 8/8 | 1.12 | 0 | 8 |
| Pair sums near zero | 8/8 | 8/8 | 1.27 | 1 | 7 |
| Alternating pair products | 0/8 | — | 181.35 | 0 | 8 |

`direct` means ordered execution. `d3:8` means a third difference with eight nonzero weights. `I32:I64` means 32-bit running moments and 64-bit combination. Lean replay covers exact algebraic identities and conditional arithmetic theorems. The comparisons test the Rust code separately. Timing excludes parsing, planning, rendering and proof checking. The handwritten loops exploit bounds specific to each family. The trial makes no comparison to Tessera's separate native compiler.

## What the misses tell us

1. **Input order matters for safety.** In cases 40–47, alternating `−v, v` keeps each row's running sum within `±v²`. Grouping the same inputs by sign can overflow. The absolute mass guard loses that distinction. Tessera replays 65,536 terms; the Rust loop checks the extrema of inner prefix sums for each row. For `x[i] * x[j]`, each partial row equals `x[i]` times an input prefix sum. Checking both scaled endpoints plus the previous rows' total is sufficient. A useful next experiment is to derive such bounds for separable polynomials.
2. **Rolling sums need to compete with higher differences.** The planner compares sparse differences against direct evaluation. All 14 selected recurrences lost to rolling Rust. Cases 8 and 15 kept the direct plan and also lost. In cases 16–23, `abs` prevents whole-chain linearization. Optimizing the linear segments separately could preserve rolling updates on either side.
3. **The sole win was degenerate.** In case 32, four identical fourth powers cancel completely. Tessera eliminates the moment work once it checks the input range. The Rust baseline still collects lower powers. There is no evidence of a speed advantage on the remaining pair polynomials.

Keep this draw for regression tests. Any optimization inspired by these results needs a fresh draw for a generalization claim.

## Reproduce

From the repository root at `1330472`, use a new output directory. Change `--cpu` if CPU 8 is unavailable.

```sh
mise x lean@4.36.0 -- python3 performance/discovery/run.py \
  target/discovery-replay --cpu 8 --seed 5325092514242400733
```

Omit `--seed` for a new draw. The runner writes the seed and current revision before running the test. The deterministic cases and plan choices should reproduce on the frozen revision. Timings depend on the host.
