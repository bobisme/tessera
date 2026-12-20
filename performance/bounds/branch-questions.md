# Learning branching questions

When neither answer reduces the problem to chains, see [recursive question strategies](recursive-questions.md).

Run `cargo run --release -q --example branch_questions`. The [example](../../examples/branch_questions.rs) learns from three binary readings with `y₀ ≤ y₁` and `y₀ ≤ y₂`. The first question from exact search is about the junction, `y₀`.

The target reverses that shape. Three ascending sequences of length three meet at a common upper endpoint, output 9. Every reading is either −5 or −4. Asking for output 9 gives:

| Answer | Remaining possibilities | Follow-up questions |
|---|---:|---:|
| −5 | All readings forced to −5 | 0 |
| −4 | Four switch positions on each of three independent arms | 6 |

There are `1 + 4³ = 65` schedules. Six binary questions can distinguish at most 64. Asking at the junction and then using [bisection](question-book.md) on each arm takes at most seven, so the strategy is optimal.

## What the book learns

`QuestionBook::learn` records the number of immediate predecessors and successors of a successful question, ignoring transitive shortcuts. Each count saturates at two. Sorting the pair lets a rule transfer when every inequality reverses. The learned `(0, 2)` describes both a fork and a join with at least two arms.

`plan` checks matching pivots in component index order. It restricts this method to blocks with at most 64 independently movable binary components after collapsing fixed differences, and no varying edit questions. With a branching rule in the book, ordinary chains can use bisection as a built-in finishing step. Other blocks retain the [ordinary planner](interview.md).

The [checker](../../src/bounds/conflict/weighted/optima/interview/book/branching.rs) derives the order from the target. A low answer forces every predecessor low, a high answer every successor high. For both answers the remaining comparability graph must be a disjoint union of cliques: each clique is a chain, and different chains are independent. For lengths `nᵢ`, multiply `nᵢ + 1` to count possibilities and add `ceil(log₂(nᵢ + 1))` to budget the questions. The checker accepts only when one plus the larger follow-up depth meets the binary information lower bound on the combined count. `Replay::separators` reports the counts and depths, and `pivots_checked` counts attempted branching certificates separately from minimax branches.

## Where the learned choice misses

The example gives the ordinary planner zero search branches. `balanced()` checks the pivot maximizing the smaller of the two forced sets, breaking ties by the larger set and then by index. `all_separators()` checks candidates in index order until one succeeds.

| Target | Fork rule | Balanced | All pivots |
|---|---|---|---|
| Three arms | 7 questions, 1 pivot checked | Inconclusive | 7 questions, 10 pivots checked |
| Diamond | Inconclusive | 3 questions, 1 pivot checked | 3 questions, 2 pivots checked |

On the diamond, two middle readings share a lower and an upper endpoint. Asking about a middle reading separates six schedules into two groups of three. Training on this miss adds `(1, 1)` and preserves the earlier rule. These are example-specific check counts; index order matters and no timing advantage is claimed.

[Lean](../../verification/QuestionBook.lean) proves how independent binary trees compose and when the first question meets the capacity lower bound. Rust recognizes the order, checks independence and computes counts outside that proof. [Tests](../../tests/bounds_interview.rs) follow all 65 schedules and compare bounds and first questions against explicit decision trees for 1,024 sets of forward constraints on five bits.
