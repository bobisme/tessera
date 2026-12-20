# Can Tessera recover convex gap tariffs and evaluate them faster on this draw?

**Final.** Case `case-3hs`, closed 2026-12-20. Answer `concl-2n5`, validated by a self-review in the same session (`rev-sly`). Full case: `case/index.html`.

## Summary

Tessera recovered all 15 tariffs within 143 observations (`obs-1qa`). On one array of 512 readings, the discovered sweep beat sorted binary search for every nonzero tariff (`obs-1ss`). The corrected run's median speedup was 1.58× against binary search and 83.40× against direct pair enumeration.

## How discovery works

Suppose a pair costs one unit per step up to distance 3, four per step through 17, then seven. Tessera asks for costs at adjacent distances to measure the rate. If rates never decrease, equal endpoint rates let it skip the interval. Otherwise it bisects. The result for distance `d` is `d + 3 max(d−3,0) + 3 max(d−17,0)`.

The [solver](../../src/indexed/gaps.rs) assumes a sum over unordered pairs, zero cost at zero, nonnegative nondecreasing integer rates and a known last possible change. For each threshold `t` it sorts once across all thresholds and advances a pointer as `x` increases. Readings below `x−t` contribute `(x−t) × count − sum`. With `k` thresholds and `n` readings this takes O(n log n + kn) time.

`GapLaw::discover` returns a conjecture. `lean_bands` exports a proof obligation against independently supplied absolute rates. The [Lean identity](../../verification/Gaps.lean) assumes a permutation and correct prefix partitions. It proves the mathematical formula under those conditions. Rust uses checked i128 prediction; the pointer implementation and machine arithmetic remain outside the proof. This experimental API leaves ordinary execution unchanged.

## Findings

The [frozen protocol](protocol.md) used a last-change bound of 4096. Budgets of 32, 96 and 256 solved 6, 12 and 15 cases respectively. At 256 the median was 49 observations versus 4097 for a full scan. All three negative controls failed (`obs-os3`): the slope check caught a decrease, while Lean rejected a late increase and a cancelling bump that escaped sampling.

The [first run](first.tsv) failed on the empty tariff because Lean treated unused parameters as errors. Removing those parameters preserved every fitted formula and query count in the [replay](corrected.tsv).

`performance/gaps/summary.txt` line 1 (`obs-1qa`):
```text
Only the zero tariff changed status after the export fix.
```

## What else we considered

`hyp-1lq` was ruled out for this input. The advantage persisted against hand-written Rust using sorted prefix sums, binary search and known thresholds (`assess-1sk`). The first run gave:

`performance/gaps/summary.txt` line 7 (`obs-1ss`):
```text
binary_ns: 14/14 sweep wins, median ratio 1.50.
```

## Limits

Timings exclude discovery and proof. The two runs share inputs. Lean took up to 15.63 seconds per successful proof on replay. Test other sizes and distributions before choosing a default evaluator.

## What would change this

A mismatched tariff, invalid proof or reversed timing in the recorded comparisons would change the conclusion.

## Reproduce

Use a new output directory for each run.

```sh
python performance/gaps/check.py
cargo build --release --locked --example gap_trial
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/gap_trial 431050575538321726 target/gap-replay
```
