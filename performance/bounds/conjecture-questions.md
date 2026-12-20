# Conjecturing hard schedules

With Lean 4.36 on `PATH`, run `cargo run --example conjecture_questions`.
The [example](../../examples/conjecture_questions.rs) starts with the exact
depths of four [recursive interviews](recursive-questions.md). It supplies
no labels saying which outputs should be high.

For each component, let `p` and `s` count all strict predecessors and
successors, including indirect ones. `CutFormula::conjecture` tries
`a*p + b*s ≥ threshold` with small integer coefficients from −2 through 2.
It tries simpler coefficients first. A formula must produce a feasible
schedule on each training tree. The number of individually feasible bit
flips must equal that tree's optimal worst-case depth. Each flip requires
its own question along the original schedule's path. Flipping several
bits at once need not be feasible.

The first three training graphs have layer sizes `(1,2)`, `(2,1,1)` and
`(1,1,2)`. Every reading in a layer is at most every reading in the next.
The simplest surviving proposal is `s ≤ 1`. On `(3,1,2)` it leaves the
middle reading low, so only three readings can flip. Five questions are
necessary. Searching again with this counterexample gives `p ≥ s`.

| New layer sizes | Ordinary bounds | `s ≤ 1` | `p ≥ s` |
|---|---:|---:|---:|
| 16, 15, 1 | 6–32 | 31 | 31 |
| 16, 14, 2 | 6–32 | 16–30 | 30 |

Both formulas use the same upper-bound strategy. Ask a reading maximizing
`min(p,s)` and ask each remaining unknown component at most once. Either
answer saves at least `min(p,s)` questions. In the second example the new
formula puts all 14 middle readings high. Each of those and each of the
16 lower readings can flip individually. This closes the gap to 30.
These examples illustrate transfer; they were chosen to distinguish the rules.

## What promotion guarantees

`QuestionBook::promote` checks the training depths and runs Lean on
`formula.lean()`. For the specific coefficients, Lean proves that a high
bit remains high along an order edge as `p` increases and `s` decreases.
It applies [boundary_lower](../../verification/QuestionBook.lean) to prove
the conditional lower bound for adaptive interviews. A failed proof leaves
the book unchanged. A successful promotion is cached in that book.

`book.plan` needs no Lean process. Rust reconstructs the target order,
checks its inequalities, and finds the coordinates with only low predecessors
and high successors. `Replay::boundaries` records witnesses that improve
the lower bound. The result is exact only when the bounds meet. An open
gap can still use budgeted minimax. Rust extraction and the upper-bound
strategy are outside the Lean proof.

This search uses at most 64 binary components per block and excludes
varying edit questions. The feature vocabulary and flip argument are
built in. A failed fit says nothing about strategies outside this family.
