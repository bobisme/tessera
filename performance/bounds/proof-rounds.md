# Minimum proof rounds

Run `cargo run --release --example proof_rounds`. The [example](../../examples/proof_rounds.rs)
finds a six-reading order with layer widths `[1, 1, 1, 2, 1]`. Every
reading in one layer must be at most every reading in the next.

The optimal interview needs four questions in the worst case. How long
must a lower-bound proof wait before choosing a hard schedule?

| Answers allowed before committing | Best bound |
|---:|---:|
| 0 | 3 |
| 1 | 3 |
| 2 | 4 |

Ask output 3 first (zero-based). A low answer leaves a chain of two
bits. A high answer leaves a chain of four bits ending with the other
reading in the doubled layer. In either case a single schedule can force only two further
questions by individual flips. This refutes any one-round proof of four
in this system. Stopping when the bound first stays unchanged would miss
the improvement at round two.

## What the planner minimizes

At round zero, maximize the number of legal single flips over all schedules.
If one layer mixes low and high, only that layer can flip. Otherwise flips
are confined to the last low and first high layers. A cut between adjacent
layers realizes their full combined width, so the maximum is the largest
adjacent sum (the layer width if only one remains).

At round `r + 1`, try each possible first question, take the larger of
its two round-`r` child bounds, add one and minimize over questions.
An empty state costs zero. This never loses the previous bound: following
a hard schedule preserves every other single flip, and the recurrence is
monotone. After at most one round per coordinate it equals exact minimax.
The first round attaining that value is minimal within this proof system.
Counting, other proof techniques and the number of stored nodes are outside
this minimization.

```rust
let plan = book.layered(&set, 0, 100_000)?.ok_or("unsupported or over budget")?;
plan.verify(&set, 0)?;
let bounds = plan.bounds_by_round();
let opening = plan.next(&[])?;
let obstruction = plan.refutation(1);
```

`next` replays an optimal strategy with actual output values. `refutation`
returns a question and two remaining bounds for a positive, insufficient
round limit. Neither answer can reach the target under that limit. The
budget counts attempted layer representatives across memoized states.
The [planner](../../src/bounds/conflict/weighted/optima/interview/book/branching/recursive/rounds.rs)
supports complete layered orders on up to 64 binary components without
varying edit questions. Members of a layer are interchangeable after
normalization. The checker tests this symmetry, validates cuts by individual
flips, checks every distinct first move and verifies the stored pivot.

[Lean](../../verification/QuestionBook.lean) proves soundness of delayed
commitment given a valid base bound, and the rule for refuting a shorter
proof. Rust handles order extraction, symmetry, and the dynamic program.
[Tests](../../tests/bounds_interview.rs) compare every reported round and
replay all schedules for the 247 connected layer layouts of size 2 through 8.

## A closed form for alternating widths

For arbitrary widths, see [Optimal questions for uneven layers](width-questions.md).

When the layer widths repeat `a, b, a, b, …` (including `a = b`), the
complete order admits a direct strategy beyond the 64-component table.
For `n ≥ 2` layers, let `w = a + b` and `r = floor(log₂ n) − 1`.

* The optimal worst case is **`w + r` questions**.
* The minimum delay before committing to a single-flip witness is **`r` rounds**.

Run `cargo run --release --example alternating_questions`. The
[example](../../examples/alternating_questions.rs) compares the strategy with
the table at 7, 8 and 9 layers. At 4,096 layers of alternating widths 2
and 5 it replays 18 questions on 14,336 readings. The counts refer to
questions, not elapsed time.

### Why the bounds meet

Choose one representative per layer and normalize each value relative to
its own low endpoint. The representatives form a sorted bit sequence.
Binary search finds the number of leading zeroes in at most `r + 2`
questions because there are `n + 1 ≤ 2^(r+2)` possible cuts.
Every layer before the last zero representative must be entirely low;
every layer after the first one representative must be entirely high.
The two layers beside the cut have at most `w − 2` other readings. At an
endpoint only one layer needs checking. If any remaining member of the
lower layer is high, skip the upper layer. This gives the upper bound.

For the lower bound, maintain a contiguous interval of untouched layers.
If a question falls inside the interval, answer low to preserve the
strictly higher side or high to preserve the strictly lower side, choosing
the larger side. For a question outside, preserve the whole interval.
Starting with at least `2^(r+1)` layers leaves at least two untouched
adjacent layers after `r` answers. Put the cut between them. Each of
their `w` readings can flip individually while preserving every past
answer. Identifying this schedule takes at least `r + w` questions.

Conversely, remaining unknowns always occupy an interval of layers with
possibly reduced endpoint widths: an answer removes a prefix or suffix
and one reading. Thus no remaining single schedule can supply more than
`w` flips. A proof with `q` adaptive rounds can force at most `q + w`
questions, so `r` rounds are necessary in this proof system.

### Using the shortcut

```rust
if let Some(plan) = book.alternating(&set, block)? {
    plan.verify(&set, block)?;
    let mut answers = Vec::new();
    while let Some((index, values)) = plan.next(&answers)? {
        answers.push(ask_user(index, values)?);
    }
}
```

The [recognizer](../../src/bounds/conflict/weighted/optima/interview/book/alternating.rs)
groups movable binary components by removing all current minima at once.
Each newly exposed component must have a direct comparison from every
member of the preceding layer. Duplicate edges count once, and longer
links cannot replace missing adjacent comparisons. Varying edit questions,
missing comparisons and nonalternating widths return `None`. The caller
can still use the existing planners. `verify` reruns recognition and
compares representatives and low endpoints.

Lean checks representative localization, the budget arithmetic and the
abstract interval argument (`outside_cut`, `alternating_budget`,
`alternating_lower`). The latter assumes the span, cut and base-bound
properties described above. Graph recognition, those properties for the
Rust representation, and replay remain outside the Lean proof.
