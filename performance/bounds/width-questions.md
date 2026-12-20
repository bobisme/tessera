# Optimal questions for uneven layers

Run `cargo run --release --example width_questions`. In a complete layered
order every bit in a layer is at most every bit in the next. The widths
count movable components after collapsing fixed offsets. Layers can have
any positive widths. The [example](../../examples/width_questions.rs)
compares worst-case question counts using two ways of searching the
representative chain, with identical follow-up questions.

| Widths | Midpoint | Optimal |
|---|---:|---:|
| 4, 4, then six singletons | 10 | 8 |
| 1, 3, 1, 6, 2, 4, 1 | 9 | 8 |
| 128, 128, then 4,094 singletons | 267 | 256 |

```rust
if let Some(plan) = book.by_width(&set, block)? {
    plan.verify(&set, block)?;
    let mut answers = Vec::new();
    while let Some((output, values)) = plan.next(&answers)? {
        answers.push(ask_user(output, values)?);
    }
}
```

`depth()` is the optimal worst-case question count. `cut_costs()` gives
the follow-up costs in order, including both ends. As in the
[alternating shortcut](proof-rounds.md), the planner requires binary
windows and excludes varying edit questions. Unsupported blocks return
`None`. There is no bit-mask limit. Use `layered` for the separate
minimum proof-round question on blocks of up to 64 components.

## Reduction to an alphabetic minimax tree

Choose one representative per layer. Their normalized bits are sorted,
so the number of leading zeroes identifies a cut. The cut can be anywhere
from 0 to the number of layers. Each question splits this ordered list
into two intervals. A tree preserving this leaf order is called alphabetic.

For a cut `j`, let `c[j]` be the sum of `width − 1` over its neighboring
layers (only one layer at an endpoint). Once the cut is known, all other
layers are fixed. Both neighboring representatives must have been asked,
since each distinguishes the cut from an adjacent cut. Finishing these
layers costs at most `c[j]`. The objective is to minimize the largest
`leaf depth + c[j]`.

Why does this cover strategies that interleave arbitrary questions?
Restrict any correct strategy to the schedules where each layer is uniform.
Every cut has such a schedule. Keep the nodes that split the remaining
cuts, contracting questions with only one possible answer on these
schedules. The resulting tree is alphabetic. On each path, at most one
split question comes from a given layer: all later questions in the
same layer have a known answer on uniform schedules.

On the uniform schedule for cut `j`, every bit in either neighboring
layer can flip individually. The original strategy must ask all of them
to distinguish these alternatives. At least `c[j]` of those questions
were contracted. Thus every strategy pays at least the alphabetic
objective, and representative search followed by checking the neighbors
attains it.

## Why order matters

Think of a depth `d` binary tree as an interval of `2^d` slots. Cut `j`
requires an aligned block of size `2^c[j]`. Place these blocks left to
right, rounding the current end up to a multiple of the next size before
adding it. Greedy placement ends no later than any valid placement.
The smallest enclosing power of two gives the optimal depth as its exponent.

For widths `[1,1,1,2,1]`, the block sizes are `[1,1,1,2,2,1]`. They sum
to eight, but the first size-two block must start at four. The final end
is nine, so three questions cannot suffice. This also explains the
`[3,3,4]` result in the [proof-round example](proof-rounds.md).

The [compiler](../../src/bounds/conflict/weighted/optima/interview/book/widths.rs)
uses a stack of exponents, merging aligned sibling blocks and omitting
padding questions. The checker computes the end independently using a
set of binary digit positions and checks every cut path against the
resulting budget. Neither needs to materialize giant powers of two.
After layer extraction the tree construction is linear in the layer
count; the ordered-set check takes at most `O(n log n)` time.

[Lean](../../verification/QuestionBook.lean) proves the repeated-question
count given distinct split layers and required readings (`charge_repeats`),
and the packing bound for a projected interview (`ordered_capacity`).
The projection from actual interviews, Rust extraction, construction and
replay are outside those proofs. [Tests](../../tests/bounds_interview.rs)
check all 247 connected layered layouts through eight readings, compare
larger instances with interval dynamic programming, and exercise a cut
with cost 254.

## Missing comparisons

`book.anchored(&set, block)` accepts a larger family. In each layer,
one reading must be comparable to **every** reading in both neighboring
layers. Call this reading the anchor. The endpoints need only one side.
`by_width` continues to require complete layers.

Run `cargo run --release --example sparse_questions`. The
[example](../../examples/sparse_questions.rs) uses widths `[3,3,3]`.

| Adjacent comparisons | Structure | Optimal worst case |
|---:|---|---:|
| 18 | Complete | 6 |
| 10 | One shared middle anchor | 6 |
| 10 | Different middle representatives on each side | 7 |

The second graph admits 40 schedules, up from 22 in the complete graph.
The proof of optimality has two parts:

1. Adding all missing forward comparisons yields a subset of the legal
   schedules. Its optimal depth is a lower bound for the sparse problem.
2. Search the anchors using the same ordered tree. All readings before
   the last low anchor must be low; all readings after the first high
   anchor must be high. This leaves the same two neighboring layers and
   the same question budget. Ask the remaining lower readings first.
   A high answer fixes only its actual upper neighbors. Ask every
   remaining upper reading.

These bounds agree for arbitrary widths. The recognizer checks distinct
immediate neighbors, so duplicate edges and long links cannot supply a
missing comparison. Longer links already follow through intermediate
anchors. The stored strategy retains the adjacent edges for replay and
target verification. At 128 layers of width 32 the example needs only
8,001 of 130,048 possible adjacent comparisons for an exact 70-question
interview.

The third graph moves `3 → 7` and `3 → 8` to `5 → 7` and `5 → 8` (zero-based
output indices). In `000 110 111`, each of outputs `1,2,3,4,5,7,8` can
flip individually. This forces seven questions. The [test](../../tests/bounds_interview.rs)
checks the flips and solves both graphs by explicit decision trees.
`anchored` returns `None` here. A missing anchor is a reason to fall
back; by itself it proves no increase in cost.

Lean checks the subset argument (`completion_lower`), localization
(`anchored_outside`) and the follow-up rule (`sparse_finish`). Rust
recognition and the ordered-tree proof boundaries above still apply.
