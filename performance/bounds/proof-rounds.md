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
