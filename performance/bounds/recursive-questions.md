# When counting schedules underestimates the questions

Run `cargo run --release -q --example recursive_questions`. In this [example](../../examples/recursive_questions.rs), each of three lower binary readings must be at most each of three upper readings. Either all lower readings are zero or all upper readings are one. There are `8 + 8 − 1 = 15` schedules.

Four arbitrary yes/no questions could encode 15 possibilities. Tessera can ask only for individual readings. Consider `[0, 0, 0, 1, 1, 1]`: flipping **any one** reading still gives a valid schedule. Skipping any reading would leave at least two possibilities. The optimal worst case is therefore six questions.

## Reusing the hard schedule

`book.learn_hard_case(&tree)` tests a specific hypothesis on a solved tree: after collapsing fixed offsets, set each reading with predecessors high and the others low. Follow those answers and check each single-component flip. When the transcript needs every component and every flip works, the book enables a built-in shortcut. It retains no training indices or values. The candidate mathematical pattern is supplied by the implementation.

On a new block, `book.plan(&set, 0)` checks that every normalized order edge goes from low to high. This is possible exactly when there is no strict chain of three distinct components: a middle bit would need to be both high and low. Each edge then survives either endpoint flipping alone. `Replay::hard_cases` reports the representative output indices and values on successful blocks. Coordinates tied by fixed offsets move together. The checker excludes varying edit questions, which might reveal more than one bit.

The argument applies to sparse links too. The [10,000-reading test](../../tests/bounds_interview.rs) uses alternating inequalities and needs no schedule count or recursive search. This establishes the worst-case question count; individual transcripts can still be shorter.

The recursive API also needs the exact schedule count. For a **complete** two-level order with `a` lower and `b` upper components, it verifies every cross-link and stores one instruction. It counts `2^a + 2^b − 1` schedules by subtracting the shared hard schedule once. It asks lower readings first, skipping the entire upper level if any lower reading is high. The usual 64-component limit applies here. Sparse orders retain ordinary recursive counting. The example's six-bit strategy goes from 54 stored subproblems to one. Runtime has not been measured.

`QuestionBook.strict_lower` in [Lean](../../verification/QuestionBook.lean) proves the lower bound for any adaptive binary interview that identifies the strict assignment under the given weak inequalities. Rust maps the original problem to these components and checks the compressed count separately.

## Store the whole interview

For an example that learns a formula from several solved trees, see [Conjecturing hard schedules](conjecture-questions.md).

```rust
if let Some(tree) = book.recursive(&set, block, 1000)? {
    tree.verify(&set, block)?;
    let mut answers = Vec::new();
    while let Some((index, values)) = tree.next(&answers)? {
        answers.push(ask_user(index, values)?);
    }
}
```

`block` is the zero-based index in `set.interview(0)?.blocks`. Answers are actual output values in question order. `next` walks the stored strategy from the root, so different answer paths can share the same tree. Use `set.select(Choice::Output(index), value.into())` if you also want the restricted set or a witness.

This opt-in planner supports blocks of at most 64 movable binary components with no varying edit questions. It returns `None` for an unsupported block or an exhausted pivot budget. The ordinary [question book](question-book.md) and [bounded interview](interview.md) remain available. An invalid block index is an error.

## How the check works

The [solver](../../src/bounds/conflict/weighted/optima/interview/book/branching/recursive.rs) represents a subproblem by the set of still unknown components. A low answer fixes all predecessors low, and a high answer fixes all successors high. The transitive order on the remaining components captures every remaining constraint. This lets different answer histories reuse the same subproblem.

For independent groups, multiply schedule counts and add worst-case depths. For a question, add the two answer counts and take one plus the larger child depth. Learned roles influence which questions are tried first. All other questions remain eligible, ordered by how many values they force on both sides.

The checker visits stored subsets from smallest numeric mask to largest. If the chosen depth is `d` and the count exceeds `2^(d−1)`, capacity alone rules out a shorter strategy. Otherwise every possible first question needs checked child states and must cost at least `d`. Independent groups require a separate check that no order crosses the partition. `verify` reconstructs the target order and binary windows before replaying these checks. Search and verification share the Rust order representation and child transitions.

The budget counts attempted questions across subproblems. Cached results and independent splits consume no extra pivot trials. The number of distinct subsets can be exponential; no incomplete strategy is reported as optimal.

[Lean](../../verification/QuestionBook.lean) proves the abstract lower-bound rule for all permitted first questions and its composition for independent groups, even when questions are interleaved. Rust extraction, search and certificate replay remain outside that proof. [Tests](../../tests/bounds_interview.rs) compare counts, depths and transcripts with explicit schedules on all 1,024 forward graphs on five bits and exercise a 64-component star with `2^63 + 1` schedules.
