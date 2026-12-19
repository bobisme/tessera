# Spike 43: preregistered discovery trial

Freeze the optimizer at `e45ddd3` (integer code unchanged since `e93da27`). Commit the generator, timing harness and scoring rules before drawing one 64-bit seed from the OS. Record the first draw, keep every case and publish any harness corrections. Use seed `42` only for development. No optimizer edits, retries to improve scores, or case-specific exclusions. This tests unseen **instances** of known families. The generator authors know the optimizer. It cannot establish independent invention of new algorithm families.

## Workload

The [Rust generator](trial.rs) draws 48 cases with SplitMix64. Cases count equally, including repeated expressions and direct execution. Report unique sources separately.

| IDs | Cases | Measured input |
|---|---|---|
| 0–15 | Two to four randomly sized windows and lags | 8,192 small signed integers |
| 16–23 | Same generator with an absolute value after the first stage | 8,192 small signed integers |
| 24–31 | Three to six signed powers of pair differences, degrees 1–4 | 8,192 integers near `i64::MAX` |
| 32–39 | Corresponding powers of pair sums | 8,192 small signed integers |
| 40–47 | Identical pair product source, varied magnitude and extreme cancellation | 256 alternating signed integers |

Check the mixed interpreter against ordered reference execution on small and extreme inputs. For timed data require agreement with independent Rust. Check grouped signs as well as alternating signs for the product cases. Stop and report a mismatch. An inconclusive guard is a missed optimization even if replay succeeds.

## Comparators and scoring

- Linear: compare the selected recurrence (or ordered graph on a miss) to rolling sums and endpoint differences using two reusable buffers. The baseline verifies `|x| ≤ 12`; at most four amplification factors of 25 make unchecked arithmetic safe. The absolute value deliberately tests an optimization boundary.
- Polynomial: compare `Plan::adaptive` with checked replay on a miss to a handwritten expansion of the first four powers of a sum or difference. Rust checks the input range after optionally translating by the first element; its largest difference or sum is at most 48, so even six fourth powers over all pairs fit. Product cases use a separate Rust algorithm: find the extrema of prefix sums and check each scaled row against both extrema and the term limit.
- Time warm in-memory kernels, including range checks, allocations and fallback, excluding parsing, planning, printing and proofs. One CPU, release profile, median of seven batches after equality check and warmup, alternating order, 24 calls per batch (two for cancellation). Use the same binary for both implementations. The baselines specialize to generator domains and may exploit stronger bounds than Tessera.
- Count a selection when a recurrence beats the planner's direct cost or a moment plan passes its guards. Record recurrence order and tap count or moment and combination widths. Independently run Lean 4.36 on each selected program's export, 30 seconds per case. Report rejected or missing proofs separately. These are algebraic identities and conditional safety rules. They do not certify Rust execution or cost estimates.
- Report median per-case Tessera/Rust time ratio, wins below 0.95 and losses above 1.05, both per family and overall. Include misses in timing comparisons. Publish raw times and exact source.
