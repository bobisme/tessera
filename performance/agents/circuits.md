# Spikes 45–47: discovering, reusing and compiling shift circuits

The [overlap example](../../examples/overlap.tes) combines two paths through a graph:

```tessera
f(x) ←
  total ← x → windowSum(16)
  change ← x → windowSum(8) → lagDiff(8)
  total + change
```

Write the sums of the first and second eight readings as A and B. The calculation is `(A + B) + (B − A)`, which equals `2B` in exact arithmetic. The input can still overflow while computing A. For example, `i64::MAX` followed by 1 and fourteen zeros must fail.

```sh
cargo run -q -- plan examples/overlap.tes
cargo run -q -- plan examples/overlap.tes --lean | mise x lean@4.36.0 -- lean --stdin
cargo run -q --release --example transfer
```

## What the search finds

The [planner](../../src/composite/circuit.rs) first checks that each path is linear and corresponding vectors have equal length. Running a unit impulse through this restricted graph gives every coefficient, including zeros. A shift `E` reads one position ahead. The search divides the coefficient polynomial by trial factors `1 ± Eᵈ`, retaining exact divisions that reduce the number of nonzero coefficients. It compares the cost of a residual dot product and the shifted additions with a fixed estimate for the source.

In this example the residual reads offsets 8 and 9 with weight 2 each. Adding a copy shifted by 2 and then a copy of that result shifted by 4 covers offsets 8 through 15. The search sees the coefficients; it has no rule for recognizing the two half sums.

The limits are 32 nodes, 64 coefficients, 2,048 attempted divisions and a single vector output. Eligible graphs combine windows, lag differences and equal-length vector additions or subtractions. This expands the earlier chain search to branching graphs. The factor grammar and cost estimate are human choices. The trial demonstrates bounded discovery within this representation; optimality and invention of new algorithm families remain open.

## What gets checked and reused

Forward expansion must reproduce every original weight. A magnitude guard bounds both the source operations (including intermediate window sums) and the candidate. On guard failure the original checked graph runs. Lean checks equality of the two concrete kernel lists and their dot products over arbitrary integer sequences. The graph translation, input guard, memory updates and generated Rust remain outside that theorem. [Tests](../../tests/circuits.rs) include a changed coefficient that Lean must reject, a corrupted recipe, cancellations hiding source overflow, unequal shapes and typed native inputs.

`Program::parse_with_circuits` accepts an explicit `CircuitLibrary` and a division budget. `save` and `load` persist up to 32 factor sequences as JSON. The library stores no input bounds or prior approvals. The target recomputes its own residual by exact division, rechecks the coefficients and constructs a fresh guard. A cheaper valid recipe bypasses further search, so it can miss an even cheaper solution. Ordinary `parse` starts with an empty library.

The [transfer experiment](../../examples/transfer.rs) learned `[[[2,1],[4,1]]]` from the example above. For each width 1–32, it then doubled the output of a width-8 window followed by a window of that width. Each target started with the same saved library and zero new search attempts. Widths **1–5** gained a selected circuit over an empty library. The other 27 stayed on the normal path because the candidate failed the cost cutoff. Every target matched reference execution on empty, small signed and overflow inputs. This deliberately related set measures transfer of a factor sequence. It is separate from the held-out benchmark.

## Native results

`NativePlan::Auto` emits constant offsets, inlines factors up to eight terms, and executes remaining stages in place. The comparison uses [handwritten Rust](native_trial.rs) that computes `2B` directly and trusts the generator's range of −500 to 500. Tessera checks its bound on each call. Compilation, parsing and I/O are excluded. The formatted columns include conversion of the full vector into a named result.

Median µs per call, Threadripper 9970X, CPU 8, `rustc -O`, 11 rotating batches (64 raw calls or two formatted calls), revision `5daa43c`:

| Inputs | Tessera raw | Rust raw | Tessera formatted | Checked graph formatted | Rust formatted |
|---:|---:|---:|---:|---:|---:|
| 8,192 | 6.04 | 3.48 | 98.55 | 140.76 | 95.84 |
| 131,072 | 99.72 | 55.63 | 1,752.63 | 2,476.62 | 1,758.57 |

Before inlining (`6a621e4`) Tessera's raw times were 7.88 and 129.22 µs. The final raw kernel still took **1.79×** Rust time at the larger size. Formatting accounts for most of the wall time and obscures that gap. This is one development example chosen to illustrate cancellation.

```sh
taskset -c 8 cargo test --test circuits circuit_trial -- --ignored --nocapture
```
