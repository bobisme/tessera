# Reusing a question strategy

For partial orders with several arms, see [learning branching questions](branch-questions.md).

Run `cargo run --release -q --example question_book`. The [example](../../examples/question_book.rs) trains on three ordered readings with four possible switch positions. Ordinary [adaptive search](interview.md) chooses the middle reading. `QuestionBook::learn` records the fraction of switch positions on one side of that question: `2/4`, reduced to `1/2`.

The target has 1,023 readings, reversed indices and values 50 or 51. With no allowance for minimax branches:

| Book | First output index | Bounds on minimum worst-case questions |
|---|---:|---:|
| Empty | 0 | 10 to 1,023 |
| Learned | 511 | 10 to 10 |
| Hand-written bisection | 511 | 10 to 10 |

The empty book's upper bound is the length of a sufficient fixed list. It does not mean an adaptive solver needs 1,023 questions. Recognition and validation still take work. The example shows reuse across sizes; it establishes no speedup or advantage over bisection.

## What transfers

Create an in-memory `QuestionBook::default()`. Call `learn(&set, budget)` on solved instances. Only exact ordinary interview results with an output pivot and at least three varying components contribute fractions. `plan(&target, budget)` tries these fractions in insertion order for each unresolved block. `applied` records the accepted rule per block; `rejected` counts failed split checks. Unrecognized blocks and misses use the existing planner with the remaining branch budget. After an answer, call `plan` again on the set returned by `select`.

The [recognizer](../../src/bounds/conflict/weighted/optima/interview/book.rs) groups outputs whose differences are fixed. It subtracts each output's smallest possible value and requires each varying component to have range `0..=1`. At these lower endpoints a residual inequality with zero slack imposes an order between bits; positive integer slack allows every pair. A unique topological order therefore gives a sequence of zeroes followed by ones. The split transfers by rank in this sequence, independent of offsets, duplicate links and output numbering.

With `m` possible switch positions, round the proposed fraction times `m` to the nearest integer (ties up), clamping to `1..=m−1`. A split at `k` leaves either `k` or `m−k` positions. The checker requires both children to fit in one fewer binary question, for **every** size from 2 through the target size. This conservative check can reject a strategy even if a particular path would work. For example, splitting one position from four is optimal with five possibilities, but that fraction fails on eight.

## Verification boundary

[Lean](../../verification/QuestionBook.lean) proves that a split satisfying the capacity condition recovers every cut within the supplied depth, that rounded bisection satisfies the condition, and that binary trees of depth `d` cover at most `2^d` leaves. Rust graph recognition, fraction extraction and the implementation of the capacity check remain outside the proof.

[Tests](../../tests/bounds_interview.rs) follow every cut on reversed, shifted chains of lengths 5, 7, 14, 31 and 64, compare with hand-written bisection, and check a fork, a rejected split, fixed offsets, duplicate rules and all forward constraint subsets on four bits.
