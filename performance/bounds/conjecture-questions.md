# Conjecturing hard schedules

With Lean 4.36 on `PATH`, run `cargo run --example conjecture_questions`.
The [example](../../examples/conjecture_questions.rs) starts with one solved
[recursive interview](recursive-questions.md): one binary reading below
two others. Tessera generates the next three training problems itself.

For each component, let `p` and `s` count all strict predecessors and
successors, including indirect ones. `CutFormula::conjecture` tries
`a*p + b*s ≥ threshold` with small integer coefficients from −2 through 2.
It tries simpler coefficients first. A formula must produce a feasible
schedule on each training tree. The number of individually feasible bit
flips must equal that tree's optimal worst-case depth. Each flip requires
its own question along the original schedule's path. Flipping several
bits at once need not be feasible.

## Choosing the next problem

`CutFormula::challenge` considers a center with `a` lower readings and
`b` upper readings. Each lower reading must be at most the center, which
must be at most each upper reading. The generator tries positive `a,b` in
increasing total size. It counts valid flips directly and skips cases where
no other fitted candidate improves the current score. For promising graphs
it compiles the inequalities, solves the interview from scratch and verifies
the tree. It returns a graph only if the current formula misses the exact
depth and a new fit attains it while explaining all prior examples.

| Current prediction for high | Generated `(a, 1, b)` | Valid flips | Exact depth |
|---|---|---:|---:|
| `s = 0` | (2, 1, 1) | 2 | 3 |
| `s ≤ 1` | (3, 1, 2) | 3 | 4 |
| `p ≥ 1` | (1, 1, 2) | 2 | 3 |

The surviving formula is `p ≥ s`. For `(3,1,2)` it sets the center high,
so the three lower readings and the center can each flip. **Four** questions
suffice: ask the center, then either the three lower or the two upper
readings. An earlier version of this page incorrectly said five.

In general this strategy costs `1 + max(a,b)`. `certify_centers` generates
a separate Lean proof that any identifying interview needs at least that
many questions on the predicted assignment, for arbitrary finite layer
sizes. The proof uses the center plus the larger layer as its list of
necessary questions. The earlier `s ≤ 1` passes ordinary promotion but
fails this stronger check.

The example caps generated graphs at eight outputs. `None` only means no
improvement was found within the selected family, sizes and fitted candidate
list. A pivot budget failure is an error. The family and the formula grammar
are supplied; neither a unique formula nor global optimality follows from
exhausting the generator.

## Transfer to several middle readings

Every reading in a layer is at most every reading in the next. The early
rule below was fitted after the first generated example.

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
