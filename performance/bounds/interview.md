# How many questions are needed?

Three binary readings can switch from zero to one only once. The possibilities are `000`, `001`, `011` and `111`. Asking for the first reading can leave three alternatives. Asking for the middle reading always leaves two:

| Middle | Remaining | Ask next |
|---|---|---|
| 0 | `000`, `001` | Last reading |
| 1 | `011`, `111` | First reading |

Two questions are sufficient and necessary in the worst case. A fixed list needs all three because each reading has a pair of alternatives differing only there.

The [question book](question-book.md) transfers this split to longer sequences and checks it before use.

```sh
set -o pipefail
cargo run -q --example interview | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

## Using the result

Call `set.interview(branch_budget)?` on the [remaining optima](optima.md). A question requests the exact integer amount of one allowed change or one output value. `bounds()` gives lower and upper bounds on the minimum worst-case count. Equal bounds settle the count. `next_question()` returns a first question, or `None` when the solution is unique. Use `set.select(question, answer)?` and plan again after each answer. The bounds describe the current problem; replanning with a limited budget can lose a previous search's lookahead.

Each `DecisionBlock` lists varying coordinates, a sufficient fixed list (`spanning`) and its own first question and bounds. Different blocks can be resolved in parallel. Inside one block, check ranges after each answer. The fixed list favors changes in policy order, then outputs in index order. Its length can exceed the adaptive upper bound.

## Computing the bounds

1. At a feasible optimum, consider only residual inequalities with zero slack. Vertices in a strongly connected component must move by the same amount: a tight path orders their shifts, and a return path forces equality. Collapse each component. The component containing the constant zero cannot move.
2. Remove links implied by the separate output ranges. Keep the endpoints of each varying edit together since a single answer can observe their difference. The remaining connected groups outside the fixed component are independent: recombining feasible assignments across groups preserves all inequalities and edits. Worst-case counts add because an adversary can choose answers independently in each group.
3. Each question gives the difference between two component shifts, plus a known offset. A spanning tree rooted at the constant fixes every shift. Outputs supply links to the root, so a tree always exists. Questions between the same two components induce identical partitions, even if their signs or offsets differ.
4. In a group with `d` movable components, topologically order the tight graph including the constant. Raise successive prefixes by one, translating back to keep the constant zero. Tight inequalities are preserved and every other inequality has at least one unit of slack. The empty prefix through the prefix of length `d` give `d+1` distinct schedules. Each difference takes at most two values along this sequence, so any adaptive strategy needs at least `ceil(log₂(d+1))` questions in the worst case.
5. With a positive budget, [search](../../src/bounds/conflict/weighted/optima/interview.rs) considers each distinct question and takes one plus the worst remaining depth over its answers. It minimizes over questions and recomputes independent groups after each answer. Each explored answer costs one branch. Search skips ranges larger than the remaining budget and stops at depth 64. Missing branches cannot justify an improved upper bound. Zero budget still computes the structural bounds.

`set.lean_questions(&questions)` emits an instance proof obligation that two optimal assignments agreeing on those fixed questions agree everywhere. The [example](../../examples/interview.rs) sends it to Lean. This checks sufficiency; the graph decomposition and adaptive count are outside the proof. [Tests](../../tests/bounds_interview.rs) compare search bounds and first questions against exhaustive decision trees for all 64 sets of forward order constraints on four bits.
