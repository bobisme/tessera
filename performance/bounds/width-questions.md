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

## No shared representative: orders of height at most three

`book.middle_first(&set, block)` handles any output-only binary block
whose longest chain has at most three components. For `n` components,
the optimal worst case is **`n − k`**, where `k` is the maximum number
of paths `a → m → b` with distinct outer endpoints. Paths may reuse
the same middle. A direct edge `a → b` alone earns no saving.

Ask all components with both predecessors and successors first. They
are incomparable, since an edge between two of them would give a chain
of four. Every matched path saves one question: a low middle fixes
the lower endpoint low, and a high middle fixes the upper endpoint high.
Finish with unresolved minima, then unresolved maxima, skipping any
maxima forced by high minima. This also handles direct outer edges.

For the opposite bound, form a bipartite graph on minima and maxima,
connecting pairs that share a middle. Start at unmatched minima and
follow paths through middles to maxima, returning along matched pairs.
If an unmatched maximum is reached, reroute the matching and repeat.
When none is reachable, set every minimum low, every maximum high,
and precisely the reachable middles high. An isolated reading can be low.

Every middle can now flip individually. Every reachable minimum can flip
because all its middle successors are high, and every unreachable maximum
can flip because all its middle predecessors are low. Each matched pair
is either entirely reachable or entirely unreachable, so this counts
one flippable endpoint per pair plus every unmatched endpoint. The
schedule forces at least `n − k` questions, meeting the strategy's budget.

In the split example above, `paths()` gives `0 → 5 → 7` and `1 → 3 → 6`.
`witness()` returns `000 100 111`, with seven independent single-bit
alternatives. Run `cargo run --example sparse_questions` to compare
with recursive minimax.

The [planner](../../src/bounds/conflict/weighted/optima/interview/book/middle.rs)
traverses the original adjacency lists, avoiding expansion of a middle
with 5,000 predecessors and 5,000 successors into 25 million pairs.
Each augmentation search takes linear time in the stored graph; there
can be up to `k` augmentations. `next` replays the supplied prefix on
each call. `verify` re-extracts the block, checks endpoint disjointness
and path edges, and counts legal flips directly on the witness. It does
not rely on trusting the matching algorithm. Lean checks forced endpoint
agreement and the disjoint savings count (`saved_agree`, `matching_budget`);
extraction, matching, witness checking and replay remain Rust code.

## Taller orders: postpone the extremes

`book.internal(&set, block, budget)` searches binary output blocks of any
height. It tries one representative per group of interchangeable internal
readings (those with both a predecessor and a successor), memoizes the two remaining orders for each
choice and switches to `middle_first` at height three or below. The budget
counts solved orders, including the root and matching leaves. A checked
reference to a previously solved order does not consume another solve.
An unsupported block or insufficient budget returns `None`. On success,
`plan.verify(&set, block)` checks that the representatives cover every
internal reading and checks both answers to each representative, including
alternatives the chosen strategy never uses.

Why can we omit the extremes? A minimum can always be set low without
changing any other reading. A maximum can always be set high. Call these
their default answers. Take any correct interview and follow default answers
until the first internal question. Such a question must occur: after fixing
the extremes to their defaults, the internal readings could still be all
low or all high. Ask this internal question first, then the postponed
extremes. Continue down the original tree as though those extremes had
their default answers, using the actual answers to report their values.
This simulation identifies every reading because replacing the extremes
by defaults preserves feasibility. It uses no more questions than the
original worst case. Apply the same argument afresh in each residual order.

A low answer removes the pivot and everything below it; a high answer
removes it and everything above it. No path between surviving readings
can pass through a removed one. This makes the surviving component list a
sufficient memoization key. With `m` original internal readings there are
at most `3^m` keys: each of those readings was either never asked, asked
low or asked high, and these answers determine the union of removed sets.
An extreme never becomes internal. The search can still be exponential
in `m`, and each state may require storage proportional to the graph.

Run `cargo run --release --example internal_questions`. This
[height-four example](../../examples/internal_questions.rs) has four
internal readings, three links between them, and no shared anchors.

| Readings | Distinct states | Optimal questions |
|---:|---:|---:|
| 8 | 10 | 5 |
| 68 | 11 | 35 |
| 4,100 | 11 | 2,051 |

Lean proves the postponement theorem for binary orders
(`ordered_internal_first`) via a more general default-answer simulation
(`internal_first`). The [Rust planner](../../src/bounds/conflict/weighted/optima/interview/book/middle/internal.rs)
handles extraction, residuals, search and replay. Its independent test
oracle checks depths and transcript counts across all 1,024 forward-edge
subsets on five readings.

### Interchangeable internal questions

Two readings are twins when their incoming neighbor lists match and
their outgoing neighbor lists match. Swapping their normalized bits
preserves every constraint. Any strategy for either answer to one
question can be used for the same answer to its twin by swapping the
two indices throughout the strategy. The readings can still have
different answers and different numeric offsets. The planner retains
both readings and uses each one's original endpoints during replay.

After asking one twin, a low answer removes all predecessors of the
others, and a high answer removes all successors. Either way, no member
of that group can be an internal pivot again. Before the first such
question, any other pivot removes either the whole group or none of it.
The planner always picks the first surviving member in component order,
so only the original first member can ever represent that group.
Groups are recomputed in each remaining order: deleting a distinguishing
neighbor may create new twins. Equal degrees alone do not suffice, and
redundant transitive links can prevent an otherwise valid grouping.

This sharpens the state bound to **`3^g`**, where `g` is the original
number of internal twin groups, including singletons. Each original
representative was never asked, asked low or asked high during search.
Matching leaves handle the remaining readings. `plan.pivot_groups()`
lists the root groups by output index, including the additional branch
symmetries described below. Compute `g` by grouping exact twins only,
including all singleton groups. The bound concerns search states;
the work to process each state still depends on the remaining graph.

The second part of `cargo run --release --example internal_questions`
grows two internal groups in a sparse four-layer order:

| Readings | Internal readings | Groups | States | Optimal questions |
|---:|---:|---:|---:|---:|
| 9 | 6 | 4 | 18 | 6 |
| 69 | 66 | 4 | 19 | 66 |
| 4,101 | 4,098 | 4 | 19 | 4,098 |

For a separate control, consider complete widths `[1,k,1,1]`, `k ≥ 2`.
Trying all `k+1` internal pivots generates `2(k+1)` distinct labeled
children, each already of height at most three. The two groups need
only four children. At `k = 5,000`, this reduces the state count from
10,003 by enumeration to five. The test verifies that four states are
insufficient and compares the result with the ordered minimax planner.

Lean checks the swap (`twin_branch`), the loss of internal status
(`twin_extreme`), and the sufficiency of any covering set of representatives
(`representative_first`). The state-count argument above and Rust
implementation remain outside those proofs.

### Swapping whole branches

Consider `k ≥ 2` paths `xᵢ → yᵢ → z → w` sharing the same last two
readings. Each `yᵢ` has its own predecessor. Exchanging two of the `y`
readings alone would break the constraints. Exchanging their `x` readings
at the same time preserves every edge. The planner can therefore try one
`y` and the shared `z` as first questions.

Run `cargo run --release --example internal_questions`. The branch example
has 64 paths, 130 readings, **192 solves and 128 questions**. With only
the earlier twin rule, asking `y` readings and receiving low answers
can leave any nonempty subset of paths, giving at least `2^k − 1` states
in an exhaustive search. This is a counting argument; the example only
executes the grouped search.

After a low answer to the representative `y`, the remaining paths still
look alike. A high answer fixes `z` and `w`, leaving the corresponding
`x` isolated and the other pairs unconstrained by one another. Asking
`z` instead leaves just `w` on low or all remaining pairs on high.
Thus there is one branching state per remaining path count, two distinct
high-answer leaves per count, and two more leaves (just `w`, or `z → w`
after the last low `y`). This gives `3k + 2` states before order reversal.
On the final four-reading chain the two internal pivots exchange under
reversal. The example tries only `y`, avoiding the final high `z` leaf.
The low `z` leaf is already shared, so the count becomes `3k + 1`.
The last high `y` leaves just one `x`, equivalent to the leaf containing
only `w`. Sharing that solution leaves `3k` solves.
Unlike exact twins,
members of a branch group can still be internal after a question.

The optimal depth is `2k`: on the schedule with every `x` low and all
other readings high, each `x` or `y` can flip individually. For the
upper bound, asking the first `y` costs at most `2k` on high. On low,
repeat with one fewer path, using three questions for the final chain
of four. This also meets the bound at `k = 2`.

The [recognizer](../../src/bounds/conflict/weighted/optima/interview/book/middle/internal/branches.rs)
peels leaves, records edge directions and pairs equal rooted trees with
the same remaining neighbors. It checks each proposed swap as disjoint
transpositions preserving all incident edges, then joins corresponding
vertices into groups. This can miss symmetries inside cyclic subgraphs.
Lean checks that any sequence of such swaps preserves both answer budgets
and that one representative per covered group suffices (`related_branch`,
`orbit_first`). Discovery and edge checks are implemented in Rust.

### Symmetries inside a ring

For `k ≥ 3`, take a minimum `s`, two groups `aᵢ` and `bᵢ` of size `k`,
and a maximum `t`. Use the comparisons
`s → aᵢ`, `aᵢ → bᵢ`, `aᵢ → bᵢ₊₁` and `bᵢ → t`, with indices modulo `k`.
The middle comparisons form a ring if directions are ignored. The
directed order remains acyclic.

Every internal reading has distinct neighbors. Rotating the indices
together preserves the order, so trying one `a` and one `b` suffices.
Either answer removes `s` or `t`, leaving height at most three. The
root and four matching leaves give five search states before order
reversal, which reduces the count to **three**. Trying all
`2k` internal readings separately would give `4k + 1` labeled states.

The interview itself needs **`2k` questions** in the worst case. Set
`s` and all `a` low, and all `b` and `t` high. Each middle reading can
flip individually. For a matching upper bound, ask `a₀`. A high answer
fixes both its successors and `t`, leaving only `2k − 2` unknowns.
A low answer fixes `s`, leaving `2k` unknowns. The remaining path
`a₁ → b₁ → t` guarantees one saving by asking `b₁` first.

The ring section of `cargo run --release --example internal_questions`
checks this family through 4,098 readings. The
[tests](../../tests/bounds_interview.rs) also join rings of lengths six
and eight at their common minimum and maximum. Their local degree profiles
match, but no symmetry can exchange the rings. Order reversal exchanges
the two sides within each ring. The planner keeps two groups and five
states in that control.

The [search](../../src/bounds/conflict/weighted/optima/interview/book/middle/internal/branches/cyclic.rs)
compares incoming and outgoing neighbor degrees, then tries extending a
candidate pair across the graph. It checks for a bijection and tests
every directed edge before joining any groups. On a finite graph a
bijection maps distinct edges to distinct edges, so preserving all edges
also preserves the edge set in reverse. Lean proves that these permutations
can be traversed in both directions (`related_reverse`) and composed
when transferring a question budget (`related_branch`, `orbit_first`).

Permutation discovery is heuristic. For `n` vertices and `e` edges the
planner tries at most `min(256, floor(200000 / (n + e)))` extensions per
nonempty residual graph per discovery pass. Tie choices and the limit can
leave equivalent pivots separate, increasing the state budget required.
The exact planner still returns `None` if that budget runs out.

### Order reversal exchanges the answers

A permutation `p` reverses the order if every comparison `i → j` maps
to `p(j) → p(i)`. For a legal normalized schedule `x`, define
`y[i] = 1 − x[p(i)]`. The reversed comparison gives `x[p(j)] ≤ x[p(i)]`,
so `y[i] ≤ y[j]`. This construction is invertible. An interview for `y`
can identify `x` by asking the permuted questions and exchanging low and
high. Only normalized bits are complemented. Replay still uses the
original output indices and their own low endpoints.

On the ring, exchange `s` and `t` and map `aᵢ` to `b₋ᵢ` and `bᵢ` to
`a₋ᵢ` modulo `k`. Together with rotations this relates every internal
reading. For `k = 2,048`, the planner checks one pivot and two matching
leaves. The worst case remains 4,096 questions on 4,098 readings.

The [control](../../tests/bounds_interview.rs) puts two internal readings
between three minima and three maxima, with distinct coordinate offsets.
The remaining depths after low and high are `(4,3)` at the lower pivot
and `(3,4)` at the upper. Both have worst case five including the first
question. Keeping only one maximum changes the pairs to `(2,3)` and
`(1,4)`. The planner keeps both pivots and picks the lower one, saving
one question in the worst case.

The [recognizer](../../src/bounds/conflict/weighted/optima/interview/book/middle/internal/branches/dual.rs)
tries reversing component indices, then pairs readings with exchanged
incoming and outgoing degrees and propagates unique unmatched neighbors.
Both proposals require a checked bijection reversing every edge. The
heuristic may miss a reversal. `pivot_groups()` includes these symmetries
because it groups questions by worst-case cost, even when the two answer
costs differ. Lean checks the complement transformation (`dual_branch`)
and transfer of a common budget along mixed sequences of ordinary and
reversing permutations (`related_branch`, `orbit_first`). Rust discovers
the permutations and checks the graph.

### Reusing a solved order after different questions

The two answers to a question can leave different sets of outputs with
the same comparison structure. For example, if the remaining readings
form a chain, the length determines the problem regardless of where the
interval starts. A symmetry of the original graph is unnecessary.

The chain interval section of `cargo run --release --example internal_questions`
uses the general planner on chains and checks its depth against `by_width`.

| Readings | Solved orders | Other intervals reusing a solution | Worst-case questions |
|---:|---:|---:|---:|
| 15 | 14 | 41 | 4 |
| 31 | 30 | 209 | 5 |
| 63 | 62 | 929 | 6 |

`plan.states()` counts solves charged to the budget. `plan.reused()`
counts additional distinct labeled orders with stored references. A
repeat visit to an identical set of readings counts in neither column
a second time. These counts describe planning work. The index and
coordinate maps also take time and memory, and the budget is not a
memory limit. For a known chain, the direct ordered planner remains
available.

The [index](../../src/bounds/conflict/weighted/optima/interview/book/middle/internal/reuse.rs)
orders vertices by longest distances from sources and to sinks, then by
incoming and outgoing degree. It encodes every adjacency list in that
order and takes the lexicographically smaller encoding of the graph and
its transpose. Ties can depend on vertex numbering, so equivalent orders
can miss the cache. Each hit supplies a candidate bijection and a flag
indicating whether the comparisons reverse.

The checker validates the source depth, bijection and all mapped
comparisons directly. References must point to solved states. A question
strictly shrinks the remaining set, so a reference cannot introduce a
cycle. Replay composes the coordinate maps before asking the next
question. Each reversal toggles the interpretation of the next answers;
the displayed low and high values always come from the original output.

Lean proves `residual_equivalent`: for every depth, one order admits an
identifying tree exactly when the other does, given the checked relation
between their edges. Index construction, validation of individual maps
and replay are implemented in Rust. The tests cover overlapping intervals,
mirror-image forks with different value windows, and corrupted references.

### Splitting independent residual orders

`book.factored(&set, block, budget)` returns the same kind of exact plan
as `book.internal`. When a question disconnects the remaining graph,
`factored` can solve each component separately and add the depths.
It still uses the matching shortcut directly at height three or below.
`plan.products()` counts the solved states certified by adding independent
depths. Each such state and each newly solved component use a budget slot.
Equivalent components share solutions through the same checked index.

Run `cargo run --release --example internal_questions`. The last example
joins four-reading chains `aᵢ ≤ bᵢ ≤ cᵢ ≤ dᵢ` through one additional
reading `s`. Each row adds either `s ≤ bᵢ` for every chain or `s ≤ dᵢ`
for every chain. The output counts solves, without measuring elapsed time.

| Chains | Link | Joint solves | Factored solves | Worst-case questions (both) |
|---:|---|---:|---:|---:|
| 2 | `s ≤ bᵢ` | 11 | 15 | 6 |
| 4 | `s ≤ bᵢ` | 29 | 45 | 12 |
| 8 | `s ≤ bᵢ` | 89 | 153 | 24 |
| 2 | `s ≤ dᵢ` | 17 | 16 | 7 |
| 4 | `s ≤ dᵢ` | 134 | 71 | 13 |
| 8 | `s ≤ dᵢ` | 6,699 | 401 | 25 |

The default `internal` planner retains joint search. Splitting can add
solves when the original search already reuses many combined states.
With `s ≤ dᵢ`, a high answer inside a chain fixes its upper end and
separates the remaining prefix from the other chains. The factored
planner can reuse the prefix without searching combinations of prefixes.

**Why the depths differ.** For `k ≥ 1` chains, setting `s` low leaves
`k` independent chains with five possible cuts each. Each needs three
questions in the worst case, for a total of `3k`. With `s ≤ bᵢ`, ask
each `bᵢ` first. A low answer fixes `s` and `aᵢ`; a high answer fixes
`cᵢ` and `dᵢ`. Each chain costs at most three questions. If all `bᵢ`
are high, each costs only two, leaving room to ask `s`.

With `s ≤ dᵢ`, the exact depth is `3k + 1`. Asking `s` and then solving
the chains gives the upper bound. For the lower bound, always answer
`s` low. On the first question in each chain retain at least three of
its five cuts. At most one retained cut has `dᵢ` low. On the second
question retain at least two cuts, one of which therefore has `dᵢ`
high. The interview still needs a third question in that chain. Commit
to a retained cut with `dᵢ` high and answer consistently thereafter.
These choices can be made independently even if questions are interleaved.
Since all `dᵢ` finish high, changing only `s` remains legal, so it must
also have been asked.

**Certificate boundary.** Lean's `independent_exact` combines two
strategies and their lower bounds assuming each step affects only one
factor. The argument can be repeated for more factors. The
[Rust checker](../../src/bounds/conflict/weighted/optima/interview/book/middle/internal/factors.rs)
checks that parts are nonempty, disjoint and exhaustive, that no comparison
crosses parts, and that the recorded sum is correct. Replay consumes
only the answers needed by each part and keeps its coordinate map and
reversal flag local. The chain-family argument above is separate from
the Lean proof.

### Choosing a planner automatically

`book.automatic(&set, block, budget)` scans the original block once in
each direction. It chooses factored search if a reading has both:

- a predecessor with no incoming edges and at least two outgoing edges;
- another predecessor with an incoming edge and just one outgoing edge.

The same test on reversed comparisons covers the opposite answer. A high
answer at the second predecessor can fix the join and detach a prefix.
Other paths can keep that prefix connected, so this is a heuristic.
Only the selected planner runs. Both use the same certificate checker.
If the budget runs out, the result is `None` even if the other strategy
could have succeeded. `internal` and `factored` remain available directly.

For the eight-chain examples above, automatic search uses 89 solves
at the second reading and 401 at the fourth. The [comparison](../../notes/investigations/bn-2hp/report.md)
records the first rule's misses and the revised rule's results on 64 layouts.
