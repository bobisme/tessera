# Automatic window planning

Give Tessera a single ordered pair sum, the readings and the window width. For example, these commands inspect a sparse alphabet and evaluate the eighth power of pairwise distances:

```sh
echo '-3 0 2 -3' | cargo run -q --example domain -- performance/state/b/3.tes 3
echo '-3 0 2 -3' | cargo run -q --example domain -- performance/state/b/3.tes 3 --run
```

`Program::windows(&xs, width)` is the one-shot API. `Program::infer_windows(&xs, width)` searches for a reusable `DomainPlan`. The [example](../../examples/domain.rs) uses the former for `--run` and the latter for inspection, `--lean` and `--rust`. The displayed reusable plan can differ from the one-shot choice. The existing multi-output `Plan::windows` API is unchanged.

## What gets checked

The [planner](../../src/indexed/finite.rs) collects up to 32 distinct values using a bitmap and an overflow list. It recognizes consecutive values, a constant stride or an irregular set. Finite specialization needs a complete window of width 1–4,096 and checks all ordered pairs in the observed alphabet. A value inside the range but off the stride or absent from the sparse set fails membership. On reuse the finite interpreter then replays the source in window order. Emitted finite kernels return `None` for caller replay. Moments instead guard arithmetic by magnitude.

`infer_windows` returns `None` when specialization is unavailable. The one-shot path can still run guarded powers or the ordered source. For fewer than 65,536 slides or maximum required power at most two it first tries shared powers directly. Otherwise it tries finite inference with a lookup budget of one unit per reading, capped at two million; each transition costs the number of classes. Reusable plans get the full budget. The cutoff is a heuristic.

Lean checks the actual observed alphabet against the interaction matrix and, for small cases, the lookup results. [Proof boundaries](README.md#evidence-and-limits) still apply. The scan, generated membership guards and selection policy are Rust code. [Tests](../../tests/finite.rs) cover holes, `i64` extremes, unsafe source operations, generated code, lookup collisions and mutated proofs.

## Timing evidence

All interpreter paths were compared with the ordered source on two known formulas, width 15, and five input distributions. These are new readings from known families. Every measured output matched. A win requires less than 95% of the baseline time and a loss more than 105%. Ratios below are medians of individual time ratios.

1. The [frozen trial](inference-protocol.md) at `bd56579` used [seed one](inference-seed.txt). [First results](inference.tsv): automatic planning lost all ten short cases against the old nested-vector API, with a median ratio of 2.03.
2. `0efcc1b` shared the power calculations and wrote flat results directly on cheap paths. [Replay](inference-replay.tsv) and [fresh inputs](inference-fresh.tsv) each beat both previous APIs in all 20 cases. The [additional comparison](inference-powers.tsv) on the fresh inputs showed the shared-power loop alone was faster than automatic inference on all four 4,096-reading eighth-power cases that admitted finite plans.
3. `1c88179` raised the one-shot cutoff and added a [long-stream comparison](inference-long.tsv). The [final short and medium replay](inference-final.tsv) took 0.272× the old nested API time and 0.310× the preplanned flat moment time at the median. Against the new shared-power loop the ratio was 1.020, with five losses on short eighth-power inputs and fifteen ties. These gains over earlier implementations mostly come from the loop itself.

For 131,072 readings, including planning on both sides:

| Eighth-power inputs | Automatic µs | Shared powers µs | Outcome |
|---|---:|---:|---|
| −1, 0, 1 | 803 | 1,076 | 25% faster |
| −6, 0, 6 | 950 | 1,166 | 18% faster |
| −7, 1, 4 | 993 | 1,035 | Tie |
| −2 through 2 | 1,552 | 1,072 | 45% slower |
| −17 through 17 | 1,060 | 1,030 | Tie |

All five long squared-spread cases tied shared powers. The five-value histogram regression shows that the native-kernel selection heuristic can mispredict interpreter costs. `reusable` in the TSV labels the full-budget specialization; `reuse_ns` excludes its separately measured discovery cost. `powers_ns` includes building the polynomial plan.

Reproduce the final measurements at `1c88179` using [seed two](inference-fresh-seed.txt):

```sh
cargo build --locked --release --example infer_trial
taskset -c 8 target/release/examples/infer_trial 8177332772149184672
taskset -c 8 target/release/examples/infer_trial 8177332772149184672 --long
```
