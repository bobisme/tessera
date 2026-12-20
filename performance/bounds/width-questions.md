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
