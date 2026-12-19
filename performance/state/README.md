# Spikes 48–51: discovering rolling state

**Learning helped the controlled example and changed none of the six blind results.** All six generated kernels matched the ordered source, and Lean accepted all six distinct exports. Specialized Rust won five cases. The generated kernel won the sixth against a seven-bin histogram.

## Try a discovery

```sh
cargo run -q --example sliding
cargo run -q --example sliding -- --lean | mise x lean@4.36.0 -- lean --stdin
cargo run -q --example sliding -- --rust
```

The [example](../../examples/sliding.rs) trains on a pair product of `x² − x` and transfers to different powers. With one attempt the untrained search maintains two sums, `A = ∑x²` and `B = ∑x³`, then returns `A² − 2AB + B²`. With the learned priority it maintains just `U = ∑(x² − x³)` and returns `U²`. In both cases the window width stays fixed. On a slide, remove the outgoing feature value before adding the incoming one.

This example was designed to exercise transfer. The [tests](../../tests/state.rs) also start from an expanded expression without an explicit factor and discover `∑(x + x²)`.

## What is learned

`indexed::Program::discover_windows(budget)` takes one ordered pair sum. Starting with the active powers in its moment formula, the [search](../../src/indexed/state.rs) tries replacing a statistic `A` by `U = A + cB`, with `c` in `1, −1, 2, −2`. It substitutes `U − cB` for `A`, collects products and discards unused statistics. It expands each cheaper candidate back into the original moment variables to check equality. The search accepts the best strict improvement per round, up to 4,096 trials. A local optimum can prevent discoveries requiring several steps.

`WindowRules::learn` accumulates the decrease in the [cost estimate](protocol.md) by relative exponent gap and multiplier. `save` and `load` persist those priorities. `search_windows` uses them to order attempts. The candidate grammar is fixed; the learned information is which changes to try first. Training uses estimated work, so a smaller score does not guarantee faster code.

`WindowState::windows` checks a sufficient bound for source operations, rolling updates and output arithmetic, then replays original windows in order if uncertain. `rust()` emits an optional fast path; callers must replay on `None`. These are explicit library APIs. The default window implementation is unchanged.

`lean()` exports the actual candidate readout against the checked ordered fold, conditional on valid source terms and prefix evidence. [Sliding.lean](../../verification/Sliding.lean) proves the remove/add law for any integer feature and the coordinate substitution identity. The Rust guard, generated machine code, learning policy and cost estimate are outside these proofs. A test perturbs the readout by one and requires rejection.

## Blind exam

The [protocol](protocol.md), [training data](train.txt) and optimizer were frozen at `8be4c81`. Two independent agents supplied [set A](a/notes.md) and [set B](b/notes.md), including their own Rust baselines, committed at `5ab46fe` before the [seed](seed.txt) was drawn. Every case is included. The same [learned priorities](rules.json) were used for every target.

Median µs for 4,074 complete windows on 4,096 readings. CPU 8, Threadripper 9970X, `rustc -O`. Cold and warm each allow four attempts. Long allows 256 with learning. [Raw scores](first.tsv) include search time, proof time, formulas, state size and trial counts.

| Task | Sums | Rust | Existing windows | Cold | Warm | Long |
|---|---:|---:|---:|---:|---:|---:|
| A1 Energy fluctuation | 2 | 4.10 | 120.30 | 7.04 | 7.05 | 7.06 |
| A2 Energy-weighted spread | 3 | 4.85 | 123.93 | 8.07 | 8.07 | 8.06 |
| A3 Cubic response contrast | 8 | 10.85 | 140.18 | 14.22 | 14.22 | 14.21 |
| B1 Energy-weighted separation | 6 | 8.26 | 132.05 | 11.48 | 11.48 | 11.56 |
| B2 Signed energy contrast | 3 | 5.73 | 125.31 | 8.17 | 8.24 | 8.13 |
| B3 Extreme spread | 8 | 23.85 | 137.89 | 14.86 | 14.87 | 14.86 |

The three generated kernels were byte-identical within each task. The warm median per-task time ratio was 1.41× specialized Rust. The existing interpreter took 13.35× the warm kernel time at the median, including nested allocation and flattening. That comparison measures code generation and representation overhead. It cannot be attributed to learned priorities. Rust could assume bounded inputs; Tessera checked its guard. Each distinct proof ran once (443–959 ms).

## Why more search made no difference

In each blind formula, every active moment appears in just one product, counting a square as one product. For example A1 is `2w S4 − 2 S2²`. Its derivatives in the two changing sums are `2w` and `−4 S2`, independent as polynomials for positive width `w`. In general each derivative in this pattern is a nonzero multiple of a different coordinate or the fixed width. A representation with fewer linear statistics would have a nonzero direction along which the answer never changes. Independence rules that out.

This argument concerns formal moment identities with linear statistics. It leaves room for other representations, especially on the seven-value exam alphabet. In all six cases each feature also has just one monomial and the output uses the minimum number of products needed to mention all active coordinates.

**Post-exam replay:** `899bd3c` recognizes this sufficient condition and skips search. With unchanged [inputs and scoring](replay.tsv) all 18 generated kernels stayed byte-identical to their original versions. Median warm planning time fell from 2.63 to 0.92 µs and long-budget planning from 22.20 to 0.95 µs. These are retrospective results.

## Replay

Use the current harness in `performance/state` and build a separate checkout at `8be4c81` for the blind results or `899bd3c` for the post-exam optimization.

```sh
# In the separate checkout
cargo build --release --locked
# In this directory, using a fresh output path
mise x lean@4.36.0 -- python3 exam.py /path/to/checkout/target/release /new/output 10101594788735519991
python3 collect.py /new/output
```
