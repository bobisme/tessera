# Tessera (᛭) — an array language for humans and language models

*Historical design notes, December 2026. These sketches predate much of
the compiler. See the [runnable examples](../README.md), [current design](../DESIGN.md)
and [performance experiments](../performance/README.md) for current status.*

**Ideas carried forward.** The working design now covers [editable source
and derived views](../DESIGN.md#one-program-several-views), [what a contract
determines](../DESIGN.md#what-does-the-contract-determine), [shared holes](../DESIGN.md#holes-and-synthesis)
and [why a plan was rejected](../DESIGN.md#explaining-a-plan). The examples
below retain their original notation and experimental scope.

**Worth testing after modules.** Try [bidirectional text formats](#parsing-is-a-view)
on the word-count and parsing workloads. Require a round-trip property
and a useful field-level error before introducing any new syntax. Compare
[incremental previews](#ask-the-same-question-of-the-data) with full
recomputation over a recorded editing session, including setup cost.
Keep [specialized representations](#compute-without-decompressing) as
planner experiments until they beat the simple plan on unseen workloads.

[Language sketch](#one-program-three-views) · [Laws and plans](#part-two-the-structure-underneath) · [Holes, questions and edits](#part-three-what-would-change-the-answer) · [Built-in verification](#part-four-what-do-the-laws-guarantee) · [Representations and observers](#part-five-representations-that-collapse-the-work)

A tessera is one tile in a mosaic. The name fits an experiment in building substantial programs from a small vocabulary of composable operations.

**What if source code were a view of a program?** A person might edit a pipeline, an experienced array programmer might read it as glyphs, and a language model might construct it by connecting typed operations. All three should be able to inspect the same intermediate values, ask the same questions about correctness, and benefit from the same optimizations.

The first test is modest: can we make Advent of Code solutions as compact as Uiua, easier to debug, and fast enough that the clearest version is usually the one we keep?

## One program, three views

Advent of Code 2026 day 1 asks for the products of the three most frequent and three least frequent values. Ties preserve first appearance. Here's a pipeline:

```tessera
solve(xs) ←
  counts ← frequencies xs
  ⟨ most:  counts → keysByCount(desc) → take 3 → product
    least: counts → keysByCount(asc)  → take 3 → product ⟩
```

The same computation in array notation:

```tessera
solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻
```

And a possible view for a model or debugger:

```text
%0 = input                               : Int[n]
%1 = frequencies %0                       : OrderedMap[Int, Nat, k]
%2 = keys_by_value %1 descending stable   : Int[k]
%3 = keys_by_value %1 ascending  stable   : Int[k]
%4 = take 3 %2                           : Int[3]  requires k ≥ 3
%5 = take 3 %3                           : Int[3]  requires k ≥ 3
%6 = product %4                          : Int
%7 = product %5                          : Int
%8 = record most:%6 least:%7
```

Here `⊕⧻` groups by value and measures each group. The ordered map retains the order in which keys first appeared. Both rankings consume that same map. Reversing one stable ranking would reverse ties, so it would be an invalid optimization. A tiny example exposes the difference:

```tessera
test solve [5 5 2 3 3 3 1 7] = ⟨most: 30, least: 14⟩
```

The three singletons are `2, 1, 7`. Reversing the ascending ranking would put `7` into the top three in place of `2`.

This is a useful first compiler test: preserve ordering, share work, expose a precondition, and let the physical planner consider two bounded selections instead of two full sorts.

## Keep the arrays, change the wiring

Uiua's most appealing property is how directly a handful of primitives can express a whole algorithm. The hardest part of writing our solutions was tracking which value was on top of the stack, which arguments a modifier preserved, and what rank each intermediate array had. A mistake often became visible several operations later.

Try **implicit dataflow**. In a point-free expression, `·` denotes the current input. Two branches of a binary operation receive the same input. Juxtaposition composes right to left; `→` reads left to right. Explicit arguments are always available.

```tessera
mean     ← ∑ ÷ ⧻
variance ← mean ² (· - mean)

variance(xs) ← mean((xs - mean(xs))²)
```

Those last two lines are alternative spellings of population variance. Both require a nonempty sequence. For an input of `[1 2 3 4 5]`, the editor should let us inspect every stage:

```text
mean(xs)          3
xs - mean(xs)     [−2 −1 0 1 2]
²                 [4 1 0 1 4]
mean              2
```

An explicit fork returns a record:

```tessera
stats ← ⟨min: /↧ ∥ max: /↥ ∥ mean: mean ∥ variance: variance⟩
```

An optimizer can share the mean across branches. A programmer can give that value a name without forcing allocation. `∥` means independent branches; the scheduler decides whether to run them concurrently.

**Open syntax problem:** `f g` could mean composition, application, or a partially applied binary operation. Settle this with a small, predictable grammar and explicit arity rules. If a reader needs the whole type environment to parse a line, favor parentheses or a pipeline.

### Vocabulary to try

| Glyphs | Role |
| --- | --- |
| `+ − × ÷ ↧ ↥` | Elementwise arithmetic, minimum, maximum |
| `∑ ∏ / \` | Sum, product, reduction, prefix scan |
| `⧻ △ ↯ ⍉ ⇌` | Length, shape, reshape, permute axes, reverse |
| `⇡ ↑ ↓ ⊏ ⊚` | Range, take, drop, gather, indices of true cells |
| `◴ ⊛ ⊕ ⍏ ⍖` | Stable unique, classify, group, ascending and descending order |
| `≡ ⊞ ⧈` | Map over cells, outer application, sliding windows |
| `⟨… ∥ …⟩ ⍥ μ` | Fork, bounded iteration, fixed point |
| `° ⍜ ∂` | Inverse, transform under a view, derivative |

Treat this as a candidate vocabulary. For each primitive, write down its type scheme, shape rule, ordering guarantees, empty-input behavior, failure conditions, algebraic laws, and reference implementation. A glyph can also be an abbreviation: `∏` could elaborate to `/×`.

## Shapes, domains, and effects

```tessera
dot : ℝ[n] × ℝ[n] → ℝ
dot(x,y) ← ∑ (x × y)

matmul : ℝ[m,k] × ℝ[k,n] → ℝ[m,n]
matmul(A,B)[i,j] ← ∑k (A[i,k] × B[k,j])
```

For `A : ℝ[64,128]` and `B : ℝ[256,32]`, selecting `matmul(A,B)` should produce a local diagnostic:

```text
The contracted dimension k has two sizes.
  A, axis 1: 128
  B, axis 0: 256
Required: 128 = 256
```

Named axes could make alignment explicit:

```tessera
image : F32[height:1080, width:1920, channel:3]
weights : F32[channel:3] ← [0.299 0.587 0.114]
gray ← ∑channel (image × weights)
```

The resulting shape is `[height:1080, width:1920]`. Start with equal shapes and scalar extension. Investigate named broadcasting before adding implicit rank promotion.

Some facts are available only at runtime. Filtering `Int[n]` produces `Int[k]` for some `0 ≤ k ≤ n`. The compiler can carry `k` symbolically, prove simple bounds, and emit a runtime check when a requirement such as `k ≥ 3` remains unresolved. The editor should show which happened.

Keep the computational core pure. Read files, sample randomness, and display results at explicit boundaries. Share and replay pure subgraphs. Reordering or skipping work also needs a rule for errors and divergence: does taking zero elements of a mapped array still expose a division by zero? Preserve source locations, comments, and user-chosen names separately from the optimized graph so switching views doesn't erase intent.

## What the puzzles taught us

The first eight days live in `../../aoc-uiua/2026/`, with Python references in `../../aoc/2026/`. The most useful research material is the gap between a straightforward solution and the version that ran quickly.

On one local machine, the sum of median solver times for days 1–8 fell from about **683 ms to 125 ms** after rewriting the Uiua algorithms. The Python references took about **291 ms** in the final comparison. Each timing used one warm-up and nine measured runs. These figures describe specific implementations and inputs. They give us targets for a compiler experiment.

| Day | Observation | Opportunity |
| --- | --- | --- |
| 1 | We only consume three entries from each end of a ranking. | Stable top-k selection, shared frequency table |
| 2 | Reverse wheel order has a closed-form travel distance. | Derive a reduction that eliminates sorting |
| 3 | Most candidate squares fail the first corner lookup. | Delay expensive gathers and tile pair generation |
| 4 | A conflict at gap `d` rules out every period dividing `d`. | Batch short inputs and prune candidates before full checks |
| 5 | Repeatedly expanding every reachable display wastes work. | Track the newly discovered frontier of a monotone set computation |
| 6 | Graph distances answer both questions without reconstructing a grid. | Recognize multi-source distance propagation |
| 7 | Most coefficients are zero; both coordinates use the same pivots. | Sparse updates and multiple right-hand sides |
| 8 | A character at a distant position can be traced back through reversed blocks. | Represent sequences as index transformations |

Some of these are local rewrites. Others required a new mathematical observation. Measure the two separately. A model might propose an algorithmic change, while a compiler checks its preconditions or finds counterexamples.

### Day 3: count squares without committing to a representation

```tessera
rot(r,c) ← (c,-r)
trees ← ⊚ (= '#') grid

squares ← {
  (a,b) ∈ trees ⊗ trees
  │ v ← b - a
  │ v.r ≥ 0 ∧ v.c > 0
  │ a + rot(v) ∈ trees
  │ b + rot(v) ∈ trees
}

part₁ ← ⧻ { (a,b) ∈ squares │ a.r = b.r }
part₂ ← ⧻ squares
```

Every square has exactly one directed edge going right and not up when we follow this rotation convention. The logical product contains `n²` pairs. A physical plan could iterate over tiles, query a bitmap for the third corner, check the fourth only for survivors, and accumulate both counts. No user observes the pair array.

The current Uiua implementation gets good speed by materializing a pairwise lookup and using flattened, padded coordinates. That trades memory for speed. A tiled implementation would give us a direct way to test a memory budget.

### Day 6: fixed points with recognizable structure

```tessera
distance(G, sources) ←
  d₀[v] ← if v ∈ sources then 0 else ∞
  μ(d ↦ v ↦ min(d[v], 1 + min(d[G[v]]))) d₀

boundary ← {v ∈ vertices(G) │ degree(G,v) < 4}
center   ← argmax distance(G, boundary)
```

For this finite, unweighted graph, `min([]) = ∞` and `1 + ∞ = ∞`. Repeated relaxation from `d₀` converges to shortest-path distances. A compiler could substitute multi-source breadth-first search when those conditions hold. In general `μ` needs explicit convergence semantics; arbitrary functions can oscillate.

### Day 7: constraints as values

```tessera
locations ← constraints over ℚ² {
  A = (10606,13707)
  B = A + (17,-161)
  C = D + (-91,60)
  E = (10379,13888)
  F = (9960,13817)
  2D = E + B
  2SHOVEL = F + C
}

solve locations for SHOVEL   # (10185,13797)
```

Ask whether the requested variable has a unique value. An unrelated free variable shouldn't prevent an answer. Distinguish a unique result, multiple possible results, inconsistent constraints, and an unsupported problem. Exact rational arithmetic is useful for the reference solver; a floating-point implementation needs an explicit numerical contract.

## Optimization as a conversation

An operation should expose a logical meaning and one or more physical implementations. Begin with a reference interpreter. Add rewrites only when we can state their assumptions and test the resulting plans.

```tessera
⇌ ⇌ x        ≡ x
⍉ ⍉ A        ≡ A                 # rank-2 transpose
⧻ ⇡ n        ≡ n                 # natural n
∑ (2 × x)    ≡ 2 × ∑ x           # exact arithmetic
∑ ² ⇡ n      ≡ n(n-1)(2n-1)/6    # exact integers, range starts at zero
```

Equality saturation could retain several equivalent expressions and let a cost model choose among them. Try it on a bounded fragment. Track expression growth, optimizer time, execution time, peak memory, and sensitivity to input size. Keep a simple rule-based optimizer as a baseline.

Algebraic laws depend on representation. Floating-point addition generally cannot be reassociated without changing results. Fixed-width intermediate products can overflow even when the final result fits. Stable order, duplicate keys, NaNs, error behavior, and empty arrays all affect which rewrites are legal.

An imagined planning interface:

```text
> :cost squares
Logical pairs       1,664,100  (1,290 trees)
Chosen plan         tiled pairs → bitmap probes → two counts
Time bound          O(n² + height × width)
Extra space bound   O(height × width + tile²)
Alternative         materialize all pair indices
Reason rejected     exceeds requested memory budget
```

Users could request `@memory ≤ 512 MiB`, `@device gpu`, or `@precision f32`. Label estimates, measured values, and proven bounds distinctly. A hard resource contract should fail explicitly if the compiler cannot establish it.

## Inversion and differentiation

Uiua's *un* and *under* suggest a way to reuse transformations in both directions. Explore domains as part of the signature:

```tessera
f(x) ← 3x + 7
°f 22                 # 5

square : ℝ≥0 → ℝ≥0
square(x) ← x²
°square 25            # 5

g(x) ← 3x² + 2x + 7
∂g 5                  # 32
```

Over all reals, the preimage of `25` under squaring is `{−5, 5}`. A preimage query and a single-valued inverse need different types. Likewise, writing through a gather with repeated indices needs a conflict policy. These are good tests of whether the language exposes its assumptions.

Differentiation could follow once the core semantics are stable. Start with a small differentiable subset, explicit behavior at discontinuities, and numerical checks against finite differences.

## A model-facing interface

The central experiment is whether a model can spend fewer steps repairing local mistakes if it generates **typed graph edits**. It should be able to add a node, connect an edge, introduce a hole, execute a pure subgraph, inspect a failing example, and replace a region without regenerating a whole file.

```tessera
solve ← ∏ ↑3 ? xs
```

```text
Hole ?1
  Available: xs : Int[n]
  Expected:  Int[k], k ≥ 3
  Example:   [5 5 2 3 3 3 1 7] → prefix [3 5 2]
  Pending:   establish at least three distinct values
```

The compiler can rule out impossible edges, offer operations with compatible types, and retain unresolved obligations. It cannot infer the desired ranking from types alone. Examples and properties carry the rest of the intent.

Glyph count is a poor proxy for model cost. Unicode primitives may span several tokens, and compact expressions can require considerable reasoning to unpack. Compare ordinary text tokenization, a vocabulary with dedicated primitive tokens, and structured graph actions. Include identifiers, literals, references, diagnostics, and retries in the accounting.

### Experiment worth running

Hold the puzzle statements, examples, evaluation inputs, model family, and total inference budget fixed. Compare:

1. Python source.
2. Uiua source.
3. Tessera text, with ASCII and glyph views tested separately.
4. Tessera graph edits, with and without type-directed action filtering.

Measure first-attempt correctness, correctness after a fixed repair budget, total tokens and tool calls, elapsed time, peak memory, and success on unseen inputs. Repeat with matched training budgets if training specialized models becomes feasible. Keep puzzle inputs private and hold out entire problem families to test generalization.

The useful result could be negative. If graph editing merely moves complexity into reference selection, or if text plus good diagnostics performs just as well, that should influence what we build.

## Properties and evidence

```tessera
law involution:
  ∀ xs : Int[n]
  ⇌ ⇌ xs ≡ xs

law wheel_bounds:
  ∀ xs : Color[n]
  n ≤ travel xs ≤ 6n

law longest_is_maximal:
  ∀ xs : Color[n], p ∈ permutations(xs)
  travel p ≤ longest xs

test travel "obbvb" = 16
test longest "rybryb" = 32
```

Every result should say what evidence supports it:

```text
PROVED       involution        by the reverse-index identity
EXHAUSTIVE   wheel_bounds      all inputs of length ≤ 6
SAMPLED      longest_is_maximal 10,000 generated cases, seed 2026
OPEN         pending obligation
REFUTED      counterexample with replayable input
```

These are proposed display formats. A passing randomized check must never silently become a proof. For compiler development, compare each optimized plan against the reference interpreter on small generated inputs, then shrink failures to minimal examples.

## The editor as a laboratory

Start with Neovim and LSP. Show the inferred type, shape, and a small preview beside each binding. Hovering over a glyph should reveal its expanded name, argument order, mathematical definition, empty-input behavior, and applicable laws.

```text
:Expand         render a selection as named operations
:Compact        render it as glyphs
:Inspect        show intermediate values and shapes
:Explain        walk dependencies from a selected output
:Cost           compare candidate execution plans
:Counterexample search for an input that breaks a proposed law
:Benchmark      compare two equivalent implementations
```

Preserve navigation and undo across view changes. Keep automatic evaluation bounded and opt-in for expensive computations. Opening a source file should never trigger arbitrary I/O.

## Implementation sketch

```text
Glyphs / ASCII / graph edits
            ↓
       Typed dataflow IR  ←→  source map and presentation metadata
            ↓
   Shape and domain checks
            ↓
     Reference interpreter  ←→  examples and property tests
            ↓
    Equivalence rewrites
            ↓
      Physical planning
            ↓
       CPU / GPU code
```

Build the first version in Rust. A handwritten parser, arena of typed nodes, small shape checker, and CPU array interpreter should be enough to learn whether the language feels good. Consider `egg` or `egglog` for rewrites, Z3 for selected constraints, Cranelift for CPU compilation, and MLIR or direct kernels for GPUs only when a concrete experiment calls for them.

### First milestones

1. **Day 1, end to end.** Parse a pipeline and its glyph equivalent. Show that both elaborate to the same graph. Execute both against the example, tie cases, and real input. Report the missing `k ≥ 3` precondition cleanly.
2. **Make mistakes visible.** Add typed holes, shape diagnostics, intermediate previews, and a minimal graph-edit protocol. Try repairing a broken program from Neovim and from a model.
3. **Day 3, two plans.** Implement a simple pairwise reference and a tiled bitmap plan. Compare results on generated grids, measure the crossover, and explain the memory trade-off.
4. **Days 5–7, iteration and sparsity.** Test whether frontier propagation, graph distances, and sparse equation solving can share useful primitives without hiding their different invariants.
5. **Finish the twelve 2026 puzzles.** Keep a record of awkward constructions, missing operations, required escape hatches, and optimizations that depended on human insight. Use that evidence to revise the language.

### Ideas to borrow

- **APL, J, K, BQN, Uiua:** array semantics, tacit composition, rank, inversion, dense notation.
- **Futhark:** array fusion, parallel lowering, and the practical costs of moving data.
- **JAX:** transformations over a traceable numerical core.
- **Lean:** explicit proof obligations and inspectable evidence.
- **Rust:** resource awareness and precise diagnostics.
- **MLIR:** separating representations at different levels of abstraction.

### Questions to keep open

- Can implicit dataflow stay legible beyond two or three branches?
- Which information belongs in the type system, and which facts should remain runtime checks?
- Can ASCII, glyph, and graph views round-trip while retaining comments and deliberate decomposition?
- How often does a compact representation actually reduce a model's total work?
- Can we explain an optimization in terms of the original expression, including why a faster-looking alternative would be wrong?

The most revealing demo would be a user selecting a slow, clear solution, asking for a faster one, and seeing the new plan, its assumptions, its measured cost, and the evidence that it preserves the answer. The original expression should still be there when they come back tomorrow.

---

# Part two: the structure underneath

*Added December 18, 2026, after a review of part one. Every measurement below comes from a Python experiment in `../verification/`; its README lists the commands. Figures quoted from papers are attributed. The experiments test the mathematics. They are not Tessera results, so the note at the top of this file still holds.*

Part one records eight observations about eight puzzles. Set side by side, and with days 9–12 added, they repeat a handful of mechanisms. Each mechanism has a name in another field and a theorem that says when it applies. That suggests one design rule: **attach algebraic laws to operations, and let the laws select the plan, the test strategy, and the explanation.**

## Corrections and gaps in part one

- **Day 6's `μ` does not pick a fixed point.** The step `d ↦ v ↦ min(d[v], 1 + min(d[G[v]]))` is satisfied by `d = 0` everywhere, and by any `d` with `d[v] ≤ 1 + d[u]` on every edge. Shortest distances are the greatest fixed point below `d₀`. `μ` needs an order and a starting point. See *One elimination*.
- **`≡` has two jobs.** The vocabulary table uses it for "map over cells". The rewrite and law blocks use it for "is equivalent to".
- **There are two minus signs.** The vocabulary table lists `−` (U+2212). Every code block uses ASCII `-`.
- **The open syntax problem is already in the first example.** In `∏ ↑3 ⍖ ∥ … ⊕⧻`, juxtaposition means composition (`∏ ↑3`), argument binding (`↑3`), and modifier application (`⊕⧻`). BQN's answer is worth copying: the spelling of a token fixes its syntactic role, so the grammar is context-free and a line parses without a type environment. A context-free grammar is also what grammar-constrained generation needs.
- **The tie example can be shorter.** `[2 3 5 7]` gives 30 with stable ties and 105 when the ascending ranking is reversed. No shorter input separates the two products.
- **`longest_is_maximal` need not stay SAMPLED.** It holds on all 2,015,538 color sequences of length 1–8, and some ordering attains the bound for each of the 3,002 multisets.
- **The evidence table is missing two things.** A status for an answer that was checked on this run (see *Check results, not plans*), and a record of what a verdict assumes: the alphabet behind EXHAUSTIVE, the arithmetic behind PROVED.
- **`:cost` promises proven bounds.** That needs a cost semantics for the logical language. NESL's work and depth is the model to copy. For comprehensions, see the size bounds under *Comprehensions are sum-products*.
- **There is no parsing story.** 22% of the tokens in the eight Uiua solutions only turn text into arrays. On day 1 it is 73%.
- **The model experiment needs three more controls.** Count the tokens of the language description the model must be handed, because Tessera will be absent from its training data and Python will not. Use more than twelve puzzles; earlier years are available. Generate random *programs* for the optimizer, not only random inputs.

## What the twelve puzzles have in common

| Day | What the fast version used | Mechanism | Where |
| --- | --- | --- | --- |
| 1 | Three entries from each end of a ranking | Demand flows backward; a law gates the selection plan | *Run it backward*, *Evidence upgrades* |
| 2 | A closed form for the best ordering | A fork of two commutative reductions | *Laws choose the plan* |
| 3 | One directed edge per square | A sum over a product, with a symmetry factored out | *Comprehensions are sum-products* |
| 4 | A conflict at gap `d` rules out the divisors of `d` | A scan over the divisibility order | *Smaller ideas* |
| 5 | Only new displays are expanded | The derivative of a union-preserving step | *One derivative* |
| 6 | Multi-source distances | A least fixed point over (min, +) | *One elimination* |
| 7 | Sparse elimination, two right-hand sides | Algebraic elimination over ℚ, and a certificate | *One elimination*, *Check results* |
| 8 | Positions traced back through reversed blocks | Demand pulled backward through an index map | *Run it backward* |
| 9 | Forced pipes are placed before any guess | A fixed point over sets of candidates, then search | untested |
| 10 | Single-robot distances guide a joint search | A closure on a factor bounds the product | untested |
| 11 | Inputs are counted without running them | The preimage of a point | *Run it backward* |
| 12 | Rooms are summarized by their doors | Elimination of interior vertices | *One elimination* (identity tested, puzzle not) |

## Laws choose the plan

Part one says rewrites depend on representation. Turn that around. Declare each operator's laws once, and read the available plans off the laws.

| The operator of a reduction is… | So the compiler may… |
| --- | --- |
| associative | split anywhere: tree reduction, parallel prefix, sliding windows with two stacks, segment trees |
| …with an identity | give the empty input a value. `requires nonempty` is a missing identity. |
| …and commutative | reorder: drop a sort or reverse that feeds it, tile, run chunks out of order |
| …and idempotent | ignore duplicates, let chunks overlap, answer range queries from a sparse table, relax a frontier twice without harm |
| …and invertible | subtract: sliding windows by difference, range sums from prefix sums, deletions |
| …and selective (`a ⊕ b` is `a` or `b`) | carry a witness: an argmin, the path behind a distance |
| distributed over by a second operator | factor: move sums through products, eliminate variables, compute closures |

**A fork of reductions is one reduction.** A tuple of monoids is a monoid, so `⟨min: /↧ ∥ max: /↥ ∥ mean: mean ∥ variance: variance⟩` is a single pass over the carrier `(min, max, n, Σx, Σx²)`. Day 2's `longest` has the same shape: a fork of `⧻` and `/↥`, both commutative, which is the reason no sort is needed. When a user writes a left-to-right loop instead, the third homomorphism theorem says a merge operator exists whenever the same function can also be written right to left, and Farzan and Nicolet show how to synthesize it.

The carrier is a numerical decision. `(n, Σx, Σx²)` equals the definition of variance exactly over ℚ. In floats it returns −40 for 10,000 values near 10⁸ whose variance is 0.085. The carrier `(n, mean, M2)` with the pairwise merge of Chan, Golub and LeVeque is right to nine digits on the same data. Its merge is associative only up to rounding, so the choice of carrier belongs in the plan's stated assumptions.

**Law tables can be mined.** Enumerate every well-typed pipeline of up to three steps over 17 primitives, run each on 150 small arrays, and group by output. 2,209 pipelines show 879 behaviors. Closing under "a law also holds inside any larger pipeline" leaves 145 independent laws that generate all 1,330 equalities. 107 of them are instances of 13 rules:

```text
consumers of the multiset ignore order        ⇌ → ∑ ≡ ∑      sort → /↥ ≡ /↥        13 laws
a known fact makes a step a no-op             ⇡ → sort ≡ ⇡    ⍏ → ◴ ≡ ⍏             17
order primitives commute with increasing maps +1 → sort ≡ sort → +1                 6
∑ and \+ commute with linear maps             ×2 → ∑ ≡ ∑ → ×2                       4
index arithmetic                              ↻1 → ⇌ → ↻1 ≡ ⇌                       27   proved
```

The other 38 have no rule yet (`⍏ → \+ → ⍏ ≡ sort → ⍏`). At four steps the miner proposes 397 laws, and **8 of them are false**: they hold on the 150 arrays and fail on fresh, longer ones. A mined law is a conjecture. It should enter the optimizer as an assumption with its evidence status attached. QuickSpec and Ruler are mature versions of this miner. See *Rewrites that remember their assumptions*.

**Track a few facts per array.** Seventeen of the mined laws say one thing: a step does nothing when a fact already holds. Sorted, unique, nonnegative, a permutation, and a range `⇡n` are enough to explain them. Carry those five bits through the graph as a small abstract interpretation. kdb+ stores such attributes on columns and picks binary search or hashing from them.

**Machine integers.** Part one notes that fixed-width intermediates can overflow when the result fits. The precise statement: wrapping is a ring homomorphism from ℤ to ℤ/2⁶⁴. An expression built from `+ - ×`, which covers `∑`, `∏`, dot products and polynomial evaluation, may overflow in the middle and is still exact at the end if the true result fits. Of 20,000 random such expressions, all agreed with exact arithmetic mod 2⁶⁴. Add `min` to the operators and 892 of the 1,858 results that overflowed inside yet fit at the end come out wrong. Comparison, division, minimum and maximum *observe* a value. The compiler owes a range proof at each observation and nowhere else.

**Machine floats.** A left-to-right float sum of one multiset of 1,200 values gave 985 different results over 1,000 orderings. No plan that reorders, tiles or parallelizes that fold is equivalent to it. Define `∑` instead as the correctly rounded value of the exact sum. It is then a function of the multiset, so the commutative-monoid row of the table applies, on one condition: chunks pass each other exact partial sums and rounding happens once, at the observation. With exact partials, 3,000 of 3,000 random chunkings matched the whole-array result. Rounding each chunk first broke 2,541.

The price is real. On 750,000 floats, C `fsum` took 27.6 ms against 0.10 ms for NumPy's SIMD pairwise sum. Neal's superaccumulators come within 2× of a plain serial loop, and ReproBLAS gets an order-independent (not correctly rounded) sum for about 7n additions. A reasonable split: exact `∑` is the reference semantics, and "`∑` may reorder" is a named assumption a user can grant. CPython made a similar move in 3.12, when `sum` switched to compensated summation.

## Run it backward on sets

A total function may have no inverse. Its inverse image preserves union, intersection and complement. For a partial operation, include errors as outcomes or take complements relative to its domain of definition. Several features in part one move sets backward, over two different maps.

1. **Demand.** For a gather `out[j] = in[g(j)]`, a set `D` of output positions needs the **direct image** `g[D]`. Two disjoint demands can overlap in the input: `g = [0 0]` sends both singleton demands to `{0}`. For a ranking, `↑3` needs only three output positions, but finding them can still require reading every count.
2. **Preconditions.** The domain of `↑3` is `k ≥ 3`. Its **inverse image** through `⍖` and `⊕⧻` is "at least three distinct values", the `Pending` line in the typed-hole display.
3. **Preimage queries.** `°f` applied to a set of outputs. Day 11 asks how many inputs reach 2026: the preimage of a point through 163 guarded affine steps.
4. **The two types of `°square`.** The preimage is always a set. A single-valued inverse exists on a domain where every preimage has at most one element, and that is a checkable property of the domain.

**Rearrangements are the easy case.** An operation that moves elements without inspecting them (`⇌ ↻ ↑ ↓ ⍉ ↯ ⊏`, windows) is a gather: a map from output positions to input positions. This is a theorem about polymorphic functions on containers (Abbott, Altenkirch and Ghani; Gibbons applies it to APL-style arrays). It gives three things.

- *Fusion.* A pipeline of rearrangements is one index map, composed backward. No intermediate array exists.
- *Decidable equality.* When the index maps are piecewise affine, "equal for every length" is a question in linear integer arithmetic. Z3 proved all 309 equalities that sampling suggested among such pipelines (2,467 at four steps), separated 300 of 300 unequal pairs, and refuted `↓1 → ⧻ → +1 ≡ ⧻` with the empty array. These rewrites can be PROVED with no hand-written proof.
- *`⍜` for free.* To write through a rearrangement, run it on an array of positions and scatter along the result (Voigtländer). Repeated positions are the write conflict part one mentions, and they are visible before any data moves.

Day 8 shows demand at work. For a seed of length 5 and a slice of 1,000,000 characters at offset 10¹⁴:

```text
> :demand password[10¹⁴ ‥ 10¹⁴ + 10⁶)
round 0   1,000,000 positions   largest 100,000,000,999,999
round 1   1,000,000             largest 26,534,455
round 2       7,424             largest 14,568
round 3         222             largest 340
  …
round 7           5             inside the seed
```

Each round is one or two intervals. Hops grow like log log of the position: 7 at 10¹⁴, 13 at 10¹⁰⁰⁰. Tracing agreed with materializing the sequence on 420,000 positions, and the real input matches the reference. Halide sizes every intermediate buffer the same way, by interval arithmetic from the output backward.

**Seam.** The set representation decides the cost. Day 11's exact answer on the real input needs 122,880 intervals, because a guarded reflection can double the count at each step. That is still fast, but it is not compact. Offer intervals, strided intervals and Presburger sets, report the size, and fall back to forward search.

## One derivative

Day 5's frontier and part one's `∂` both propagate changes through a composition. Give the change a type: a finite edit and a tangent have different laws. At `x = 0`, changing `x` by one changes `x²` by one; the tangent prediction is zero.

A change to a set is a set of additions. If `press` preserves unions, the change in `press S` caused by adding `Δ` is `press Δ`. So the loop that expands only new displays is the derivative of the loop that expands everything. Datafun derives semi-naive evaluation for a higher-order language this way.

```tessera
reach  ← μ (S ↦ S ∪ press S) {0}
nextFrontier(S, Δ) ← press Δ ∖ S   # S includes Δ; S ∖ Δ has already been expanded
```

On the real input the derived loop presses 79,407 buttons where the naive loop presses 513,333, reaches the same fixed point, and matches the reference.

The rule comes from the algebra of the step, so derive it. If the step combines *pairs* drawn from `S`, the new pairs contribute `step(Δ, S) ∪ step(S, Δ)` before removing known results. Here `Δ ⊆ S`; using the old set in both terms would miss `step(Δ, Δ)`. Using the linear rule alone computes 354 of the 385 elements in the closure of `{6, 10, 15}` under addition up to 400.

Give each type a notion of change (numbers under `+`, sets under `∪`, maps pointwise, arrays as sparse updates) and each primitive a derivative. The chain rule does the rest. The same machinery then serves three places:

- the frontier in any `μ`, including day 6's distances;
- the editor: change one input cell and recompute only the previews that depend on it;
- automatic differentiation, the case where a change is a tangent vector.

**Seam.** Sets under `∪` cannot express deletion. Retractions need a group, such as multisets with negative counts, which is how DBSP and differential dataflow handle them. Non-monotone steps need that version.

## One elimination

`μ` should name its order and starting point. On an idempotent semiring, `a ≤ b` when `a ⊕ b = b` gives a partial order with bottom `0` (the additive identity). For min-plus this reverses the ordinary order on distances. Write the inner product the way APL does, `f.g`:

```tessera
relax     ← G ↧.+ ·                 # one round of day 6: min over neighbors of (weight + distance)
distance  ← (G ↧.+)* d₀             # least solution of d = d₀ ↧ (G ↧.+ d)
reachable ← (G ∨.∧)* s₀
```

For the path problems above, the least solution of `x = b ⊕ (A ⊗ x)` is `A* ⊗ b`, where `A* = I ⊕ A ⊕ A² ⊕ …`. Elimination with a suitable scalar star gives Floyd–Warshall over (min, +), Warshall over (∨, ∧) and Kleene's construction over regular expressions.

Over ℚ the same elimination pattern solves `(I − A)x = b` with `a* = 1/(1 − a)` where defined. This is an algebraic solve. The relation `b = a + c` for some `c` holds for **every** pair of rationals, so it cannot specify a least answer. Try `x = 1 + 2x`: the unique answer is `−1`, while iteration from zero gives `0, 1, 3, 7, …`. Keep `solve` and `μ` distinct in the logical graph.

For the shared algorithm see Carré (1971), Lehmann (1977), Tarjan (1981) and Dolan (2013). One short routine, parameterized by the semiring, matched Bellman–Ford and graph search on 600 random graphs, exhaustive widest-path search on 200, and Gauss–Jordan on 15,131 rational systems. It finds the center of day 6's example and day 7's example answer `(10185, 13797)`, reusing the elimination for both coordinates. GraphBLAS already ships the inner product as a sparse matrix-vector multiply over a chosen semiring, with a mask for the frontier.

**The laws choose the algorithm.**

| Laws of `(⊕, ⊗)` | Plan |
| --- | --- |
| stable in the setting of Datalog°: for each `a`, `1 ⊕ a ⊕ … ⊕ aᵖ` stops growing | iterate the polynomial rules from bottom. Use a frontier with a valid change rule. |
| shortest paths with min-plus and nonnegative edge weights | Dijkstra's order: settle each vertex once. Extension preserves order and cannot improve a path. |
| a closed semiring | elimination; nested dissection when the graph has small separators |
| a field | elimination with pivot checks and row exchanges |
| no general convergence guarantee, e.g. counting walks with `(+, ×)` over ℕ | check the instance. A DAG terminates; a reachable unit-weight cycle generates infinitely many walks. |

The quantifier matters. Theorem 1.2 of the Datalog° paper characterizes termination of naïve iteration for **every** program in its setting via stability of the associated semiring. An individual program may terminate without it. For Dijkstra, order preservation alone would allow negative edges: `s → a : 1`, `s → b : 2`, `b → a : −3` settles `a` at 1 when its distance is −1.

**Seam: structural and numerical rank.** 18.2% of the solvable random rational systems (3,363 of 18,494) hit a zero pivot. `[[0, 3], [−3, 2]]` is one. Matching equations to variables can find a nonzero diagonal and suggest a block decomposition, as in Modelica. But `[[1, 1], [1, 1]]` and `[[1, 1], [1, 2]]` have identical sparsity and different ranks. Check pivots during elimination and use the witnesses below for actual uniqueness.

**Eliminating the interior.** Eliminate a set of interior vertices and the boundary keeps the same solutions (a Schur complement). Over (min, +) this reads "summarize a room by its door-to-door distances", which is day 12's recursion. The identity held on 400 random graphs. The puzzle itself is not reimplemented here.

## Comprehensions are sum-products

Day 3's comprehension is a sum, over assignments to `(a, b)`, of a product of 0/1 factors: `trees[a] × trees[b] × quadrant[b - a] × trees[a + rot v] × trees[b + rot v]`. Databases call this a functional aggregate query. Galley and SPORES optimize tensor and linear-algebra programs in this form, and SDQL builds a collection language on semiring-valued dictionaries. Three consequences follow.

**The order of the variables is the plan.** *Edge-first* sums over pairs of trees and probes a bitmap for the other two corners. That is the plan in part one. *Offset-first* sums over the edge vector `v`, and for each `v` ANDs four shifted copies of the whole bitmap and counts bits. Edge-first costs about n² probes for n trees. Offset-first costs about m²/2 passes over the bitmap, whatever the density. On 141×141 grids:

| Density | Trees | Edge-first | Offset-first |
| --- | --- | --- | --- |
| 1% | 217 | 0.7 ms | 13.5 ms |
| 6.5% (the real input) | 1,290 | 8.3 ms | 18.2 ms |
| 10% | 2,034 | 22.7 ms | 18.3 ms |
| 100% | 19,881 | 2,243 ms | 18.2 ms |

A planner can choose from `⧻ trees` before running anything. **On the real input the plan part one proposed is the right one**, by about 2×. The second plan is insurance against dense inputs, where enumeration must touch every square and bit-parallel counting does not. Both are NumPy and Python big-integer code, so the crossover near 9% is specific to those constants.

**Swap the semiring and keep the query.** Over (ℕ, +, ×) the comprehension counts. Over (𝔹, ∨, ∧) it asks whether any square exists. Over (min, +) it finds a cheapest one. Over polynomials ℕ[X], with one variable per input cell, it records *why* each answer holds. That semiring is universal: every other commutative-semiring answer is an evaluation of the polynomial. So `:Explain` can be the same comprehension run in another semiring. Part two of a puzzle is often part one over a different semiring.

**Size bounds are theorems.** For a join, the AGM bound gives the worst-case output size from the sizes of the inputs, and it is tight. `:cost` can print that as a proven bound. Width measures of the same kind bound the running time of variable elimination. Dyna is the closest precedent for the whole package: weighted rules, a semiring, and fixed points.

**Symmetry.** The guard `v.r ≥ 0 ∧ v.c > 0` picks one representative from each orbit of the four rotations. Let the user state the symmetry and have the compiler choose the fundamental domain:

```tessera
squares ← { (a,b) ∈ trees ⊗ trees modulo rot │ a + rot(b - a) ∈ trees │ b + rot(b - a) ∈ trees }
```

A full N×N grid gives a test with no reference solver: N²(N² − 1)/12 squares, of which (N − 1)N(2N − 1)/6 are axis-aligned. Both plans return those for N up to 24, including 196 for the 7×7 example.

## Check results, not plans

Proving an optimizer correct is expensive. Checking one answer can be cheap. A *certifying* algorithm returns its answer with a witness, and a small trusted checker verifies the witness (McConnell, Mehlhorn, Näher and Schweitzer survey the technique). Day 7 has the outcomes part one lists, and linear algebra supplies a witness for each:

| Outcome | Witness | The checker computes |
| --- | --- | --- |
| The target has one value | a solution `x`, and a combination `y` of equations with `yᵀA = e_target` | `Ax = b` and `yᵀA` |
| More than one value | a solution `x`, and `z` with `Az = 0`, `z_target ≠ 0` | `Ax` and `Az` |
| Inconsistent | `y` with `yᵀA = 0` and `yᵀb ≠ 0` | `yᵀA` and `yᵀb` |

The checker is under thirty lines and contains no elimination. On 20,000 random systems the witness, an independent rank computation and the checker agreed, and the checker rejected 20,000 of 20,000 witnesses with one corrupted entry. On the real input (800 equations, 911 points) exact sparse elimination took about 90 ms and the check about 4 ms.

**The witness is the explanation.** `y` says which input lines pin the answer, and how strongly:

```text
> :Explain SHOVEL
unique, certified
  1/2 × SHOVEL is between F and C        1/4 × D is between E and B
  1/2 × F is at 9960,13817               1/4 × E is at 10379,13888
  1/2 × C is -91,+60 from D              1/4 × B is +17,-161 from A
                                         1/4 × A is at 10606,13707
not used: G is +0,-0 from H
```

On the real input `y` touches 144 of the 800 lines.

**Float proposes, exact disposes.** Any solver may produce the witness. A float64 least-squares solve, rounded to nearby rationals, passed the same checker for both targets. That is the "explicit numerical contract" part one asks for: speed from floats, trust from a rational check. Here the dense float solve was the slower one (0.3 to 2 s across runs, against 90 ms), so on this input the gain is in trust alone.

The pattern generalizes. A sort is checked by "ordered, and the same multiset". A fixed point is checked by "it is a fixed point, and every value is justified by an earlier one". A matrix product is checked by Freivalds' test in O(n²) per trial, wrong with probability at most 2⁻ᵏ after k trials. Add an evidence status for it: **CERTIFIED**, meaning this answer on this input, with the checker named.

## Evidence upgrades

Some SAMPLED results can be promoted by a theorem about the *type* of the thing under test.

**Functions that only compare for equality.** They commute with every injective relabeling, so their behavior on all inputs of length n is fixed by one input per equality pattern (Bernardy, Jansson and Claessen prove the general statement). The number of patterns is a Bell number, whatever the element type:

| n | Equality patterns | Six-color inputs | 64-bit inputs |
| --- | --- | --- | --- |
| 4 | 15 | 1,296 | 2²⁵⁶ |
| 8 | 4,140 | 1,679,616 | 2⁵¹² |
| 10 | 115,975 | 60,466,176 | 2⁶⁴⁰ |

All lengths up to 10 take 142,418 inputs. On them, bounded top-3 selection agrees with the stable-sort reference everywhere, and "reverse the ascending ranking" fails as a ranking on the fourth input, `[0 1]`. That result covers integers, strings and any other element type.

**The same idea at other types.**

- Functions that also use `<` commute with increasing maps. Test one input per weak order: 1, 3, 13, 75, 541 of them for n = 1…5.
- Functions that use neither are rearrangements. One input per length decides them, and index arithmetic covers every length at once.
- Plans built from `↧`, `↥` and rearrangements agree on every totally ordered type if they agree on arrays of 0s and 1s. This is the 0–1 principle for sorting networks.
- A polynomial identity of degree d is proved by d + 1 points. `∑ ² ⇡ n ≡ n(n-1)(2n-1)/6` needs four values of `n`, once the left side is known to be a cubic. With several variables, random evaluation leaves an error of at most d/|S| (Schwartz–Zippel).

**Seam: the upgrade is a claim about the plan's type, and a plan can break it.** A top-3 plan that breaks ties by comparing values passes all 142,418 equality-pattern tests and is wrong. It uses `<`, so it has less symmetry than the specification. It fails the relabeling law on a random injective map, and the fifth weak order refutes it. Either the type checker certifies that a plan uses only `=`, or the relabeling law is tested too and the verdict says so.

A proposed display, extending the one in part one:

```text
EXHAUSTIVE   top3_select ≡ top3_sort     142,418 equality patterns, n ≤ 10
             covers every element type; assumes the plan uses only =  (checked by type)
PROVED       ↻1 ⇌ ↻1 ≡ ⇌                 index maps agree for every length  (linear arithmetic)
CERTIFIED    solve locations for SHOVEL  witness checked; 144 of 800 constraints used
RANDOMIZED   p ≡ q                       one random evaluation; error ≤ 3/(2⁶¹ - 1)
ASSUMED      ∑ may reorder               used by the chosen plan; worth 11.5×
```

## Rewrites that remember their assumptions

Equality saturation keeps every equivalent plan. Add one field: *equivalent under which assumptions*. Tag each rewrite with what it needs (`∑ may reorder`, `no overflow`, `values totally ordered`, or a law that is only SAMPLED). The label of a plan is the set of minimal assumption sets under which it equals the source. Labels compose like provenance: alternatives join, steps take unions, supersets are absorbed. This is de Kleer's assumption-based truth maintenance applied to an e-graph.

One saturation then answers every contract. On a toy system of 13 rewrites and 4 assumptions, the labels reproduced a fresh, restricted saturation for all 16 subsets of assumptions, on each of three source pipelines:

```text
source    ⇌ → ×3 → sort → ∑                                 cost 22.9 M
granted   nothing                        no cheaper plan
granted   ∑ may reorder                  ×3 → ∑              2.0 M
granted   …and × distributes exactly     ∑ → ×3              1.0 M
```

What this buys:

- `@precision`, `@order stable` and similar requests select a subset of assumptions. Nothing is re-saturated.
- A refuted law removes exactly the plans that depended on it. This held for each of the four assumptions.
- Open obligations get a price: the speedup each would unlock. Prices interact. For `⇌ → sort → ×3 → ⊣`, "no overflow" and "values totally ordered" are each worth under 5% alone and 22.9× together.
- Part one's last open question, why a faster-looking alternative would be wrong, has a direct answer: name the assumption it needs that nobody granted.

Colored e-graphs share one e-graph across assumption sets. egglog's lattice-valued analyses could hold the labels. Slotted e-graphs handle the bound variables in `∑k` and in comprehensions.

**Seam.** A label is an antichain of sets and can grow exponentially in the number of assumptions. Keep the vocabulary to a dozen named contracts. Do not mint one assumption per rewrite instance.

## What a glyph costs

Part one says glyph count is a poor proxy for model cost. Here are numbers from the eight Uiua solutions next door, with test blocks, comments and file reads removed. English names come from `uiua doc`, and `uiua fmt` turns the named text back into the glyph source for 8 of 8 files.

| The same programs as… | Tokens (`o200k_base`) | Relative |
| --- | --- | --- |
| Uiua glyphs, as written | 2,219 | 1.00 |
| English names (`fork`, `transpose`, …) | 1,594 | 0.72 |
| one dedicated token per glyph | 1,654 | 0.75 |
| the Python references | 4,409 | 1.99 |

- **Glyphs are the expensive spelling.** Of the 40 candidate glyphs in part one's table, 14 cost one token, 17 cost two and 9 cost three (`⧻ ⍉ ⍏ ⍖ ⧈ ⟨ ⟩ ⍥ ⍜`). An English name costs 1.02 on average. The ordering holds under `cl100k_base` (names at 0.68) and a 32k code-model vocabulary (0.63).
- **Dedicated tokens buy what names already give.** 0.75 against 0.72.
- **Characters mislead.** Python is 5.4× longer in characters, 2.0× in tokens and 2.1× after DEFLATE. Tokens track how much there is to say. Characters do not.
- **Parsing dominates the small days.** Day 1's Python reference is 73 tokens and the Uiua is 149, of which 109 parse numbers.
- **The graph view is the costliest.** Part one's three day 1 views cost 53 tokens (pipeline), 34 (glyphs) and 128 (graph listing). Structured edits have to earn that back in fewer retries.

So the three views have different audiences. Glyphs are for people who read them. A model should probably read and write names, and the formatter can show a person glyphs. Uiua already round-trips between the two.

**A measure that needs no tokenizer.** Count choices. Over 17 primitives there are 88,741 strings of up to four steps, 23,897 well-typed pipelines and 5,455 distinct behaviors: 16.4, 14.5 and 12.4 bits. Types remove 1.9 bits and canonical forms another 2.1. That vocabulary has only two types, so shapes and element types should prune more.

**Let the corpus propose vocabulary.** The solutions use 65 distinct glyphs, and 12 account for half of all uses. Repeated sequences point at missing words: `⊸≠@\n` six times (split into lines), `⊙◌⍥⊸` three times (iterate to a fixed point and keep the result, which is `μ`). Stitch and babble automate this search.

**Prior art part one should cite.** Hazel's ChatLSP feeds typed-hole context to a model. Type-constrained decoding cut compile errors by more than half. Grammar-aligned decoding shows that naive constrained decoding distorts the model's distribution. SimPy rewrote Python's grammar for models and saved 10–13% of tokens. CODESTRUCT gives code agents structured actions. AlphaEvolve and EggMind are working examples of the split part one proposes, where a model proposes and a machine checks. A search found no published token or accuracy measurements for BQN or Uiua, so the experiment in part one would be new.

## Parsing is a view

A fifth of the Uiua tokens parse text, and day 1's hand-vectorized decimal reader is longer than its solution. Two ideas, neither tested here.

**A format is one description read in two directions.** Printing and parsing can come from the same value, so parsing is `°` of printing:

```tessera
line ← format "{name} is {dx:±int},{dy:±int} from {base}"
°line "B is +17,-161 from A"        # ⟨name: B, dx: 17, dy: -161, base: A⟩
law roundtrip: ∀ r   °line (line r) ≡ r
```

Alternation covers day 7's three sentence forms. The round-trip law is a free property test, and a failed parse can point at the field that did not match.

**Lexing is a scan.** Each byte is a function on automaton states, and function composition is associative, so a `\` over those functions tokenizes in parallel. Parabix goes further and matches regular expressions with bitwise operations on whole blocks, using carry propagation as a Kleene star. Day 1's "read all decimal places at once" is this trick done by hand.

## Smaller ideas

None of these is tested here.

- **Scans over other orders.** `\+` sums over the prefix order. Day 4 needs a sum over divisibility: period `p` is valid exactly when no conflict occurs at any multiple of `p`, because two positions in one residue class differ by a multiple of `p`. That is a zeta transform. Its inverse is Möbius inversion, in the way `°\+` is adjacent differences. Conflicts at each gap form a correlation, so long strings can use an FFT (Clifford and Clifford's wildcard matching). The puzzle's strings are short enough for the quadratic scan.
- **Faster `⍥`.** If the step has a compact composable form (an affine map, a permutation, a matrix over a semiring), square it and apply `n` rounds in O(log n). On a finite state space, find the cycle. For linear recurrences, Berlekamp–Massey guesses the recurrence from 2k terms, and a declared state dimension k turns the guess into a proof by Cayley–Hamilton.
- **Cost as a type.** NESL gave array programs a compositional cost semantics, work and depth, with a proof that an implementation meets it. State `:cost` bounds in those terms.
- **Views are lenses.** The round-trip question in part one is a pair of lens laws: get-then-put changes nothing, put-then-get returns what was put. Both can be tested on a corpus. Comments and layout are the part a view does not see and must be carried alongside.
- **Heuristics from projections.** Day 10 guides a joint search with single-robot distances. Projecting a product of state spaces onto one factor gives an admissible bound whenever each joint move maps to a factor move that costs no more. The compiler could derive such heuristics.
- **Fuzz the optimizer with programs.** Generate well-typed random pipelines, as NNSmith does for tensor compilers, and compare every plan with the reference interpreter. The law miner's enumeration is the bounded-exhaustive version of the same test.

## Where the plain approach won

- Day 3: on the real input, the pair plan from part one beats the bit-parallel plan by 2×.
- Day 7: the float solver was slower than exact sparse elimination. The certificate added trust and no speed.
- Day 11: backward interval sets are exact and need 122,880 pieces.
- The closure routine in experiment 05 uses a fixed pivot order. It fails on 18% of the solvable rational systems tested.
- An exactly rounded sum costs 4× a compensated loop and about 280× a SIMD pairwise sum in this setup.
- Mined laws: 8 of 397 candidates were false, and 38 of 145 have no explanation yet.
- Glyphs lose to plain English names on token count with every tokenizer tried.
- Symmetry-reduced testing is unsound for a plan with a stronger type than its specification.

## What this suggests for the milestones

1. **Day 1.** Add `[2 3 5 7]` to the tie tests. Run the selection plan on all 142,418 equality patterns and print the verdict with its assumption.
2. **Make mistakes visible.** Add a named view beside the glyphs, with the formatter round-trip as its test. Count tokens for each view with real tokenizers before building graph edits.
3. **Day 3.** Implement both variable orders and a planner rule on `⧻ trees`. Test against N²(N² − 1)/12. Expect the pair plan to win on the real input.
4. **Days 5–7.** An ordered `μ` with a derived frontier for days 5–6. For day 7, try sharing the elimination code, check pivots over ℚ, and emit and check a certificate.
5. **The twelve puzzles.** For each, record which row of the mechanism table it used and where the fit was forced. Days 9, 10 and 12 are the untested rows.
6. **Mine laws early.** Run the miner on the real vocabulary. It yields the rewrite table, the fact lattice and a regression corpus. Treat every mined law as an assumption until it is proved.

## Evidence

Scripts live in `../verification/`. Its README has the commands and the full results.

| Script | Supports | Strength |
| --- | --- | --- |
| `01_laws_from_enumeration.py` | mined laws; decidable index arithmetic | sampled twice; Z3 proofs for the index fragment |
| `02_orbit_testing.py` | equality-pattern testing; the tie-by-value seam; wheel laws | exhaustive up to the stated length |
| `03_backward_sets.py` | days 8 and 11 run backward | sampled; real inputs match the references |
| `04_seminaive.py` | the frontier as a derivative; the bilinear case | sampled; real input matches |
| `05_closure_semirings.py` | one closure over four semirings; zero pivots; interior elimination | sampled |
| `06_fredholm_certificates.py` | three witnesses and a small checker | sampled; real answers certified |
| `07_tokens.py` | token and compression counts | measured with three tokenizers |
| `08_squares_plans.py` | two plans for day 3 and their crossover | sampled; closed form; timings |
| `09_lawful_numbers.py` | float sums, wrapping integers, variance carriers | sampled; timings |
| `10_assumption_labels.py` | assumption labels on a toy rule set | exhaustive over subsets |

## Reading list

Entries marked † are cited from memory and were not re-checked online for this note.

**Laws, folds and numbers**

- Gibbons, ["The Third Homomorphism Theorem"](https://cs.ox.ac.uk/publications/publication2365-abstract.html), JFP 6(4), 1996. Farzan and Nicolet, ["Synthesis of Divide and Conquer Parallelism for Loops"](https://pldi17.sigplan.org/details/pldi-2017-papers/45/Synthesis-of-Divide-and-Conquer-Parallelism-for-Loops), PLDI 2017.
- Tangwongsan, Hirzel and Schneider, ["Low-Latency Sliding-Window Aggregation in Worst-Case Constant Time"](https://doi.org/10.1145/3093742.3093925), DEBS 2017. Journal version: ["In-Order Sliding-Window Aggregation in Worst-Case Constant Time"](https://arxiv.org/abs/2009.13768), VLDB Journal, 2021.
- Chan, Golub and LeVeque, ["Algorithms for Computing the Sample Variance: Analysis and Recommendations"](https://doi.org/10.1080/00031305.1983.10483115), The American Statistician 37(3), 1983.
- Neal, ["Fast Exact Summation Using Small and Large Superaccumulators"](https://arxiv.org/abs/1505.05571), arXiv:1505.05571. Demmel and Nguyen, ["Parallel Reproducible Summation"](https://doi.org/10.1109/TC.2014.2345391), IEEE Trans. Computers 64(7), 2015. Ahrens, Nguyen and Demmel, ["Efficient Reproducible Floating Point Summation and BLAS"](https://www2.eecs.berkeley.edu/Pubs/TechRpts/2015/EECS-2015-229.pdf), UCB/EECS-2015-229 (the source of the 7n figure). [CPython issue 100425](https://github.com/python/cpython/issues/100425) (compensated `sum`, 3.12).
- Claessen, Smallbone and Hughes, "QuickSpec", TAP 2010. Nandi et al., ["Rewrite Rule Inference Using Equality Saturation"](https://arxiv.org/abs/2108.10436) (Ruler), OOPSLA 2021.
- † Meijer, Fokkinga and Paterson, "Functional Programming with Bananas, Lenses, Envelopes and Barbed Wire", FPCA 1991.

**Backward, containers and index maps**

- Abbott, Altenkirch and Ghani, "Categories of Containers", FoSSaCS 2003. Gibbons, "APLicative Programming with Naperian Functors", ESOP 2017. Slepak, Shivers and Manolios, "An Array-Oriented Language with Static Rank Polymorphism" (Remora), ESOP 2014.
- Voigtländer, ["Bidirectionalization for Free!"](https://researchr.org/publication/Voi09a), POPL 2009. Rendel and Ostermann, "Invertible Syntax Descriptions", Haskell Symposium 2010.
- Halide's bounds inference (halide-lang.org). † Verdoolaege, "isl: An Integer Set Library for the Polyhedral Model", ICMS 2010. † Wadler, "Theorems for Free!", FPCA 1989.

**Derivatives and fixed points**

- Arntzenius and Krishnaswami, ["Seminaïve Evaluation for a Higher-Order Functional Language"](https://doi.org/10.1145/3371090), POPL 2020.
- Alvarez-Picallo, Eyers-Taylor, Peyton Jones and Ong, ["Fixing Incremental Computation"](https://arxiv.org/abs/1811.06069), ESOP 2019.
- Budiu, Chajed, McSherry, Ryzhyk and Tannen, ["DBSP: Automatic Incremental View Maintenance for Rich Query Languages"](https://arxiv.org/abs/2203.16684), PVLDB 16(7), 2023.
- Abo Khamis, Ngo, Pichler, Suciu and Wang, ["Convergence of Datalog over (Pre-) Semirings"](https://arxiv.org/abs/2105.14435), J. ACM 71(2), 2024.
- † Cai, Giarrusso, Rendel and Ostermann, "A Theory of Changes for Higher-Order Languages", PLDI 2014.

**Semirings, paths and elimination**

- Carré, "An Algebra for Network Routing Problems", 1971. Lehmann, "Algebraic Structures for Transitive Closure", 1977. Tarjan, ["A Unified Approach to Path Problems"](https://doi.org/10.1145/322261.322272), J. ACM 28(3), 1981. Dolan, "Fun with Semirings", ICFP 2013.
- Knuth, "A Generalization of Dijkstra's Algorithm", IPL 6(1), 1977. Sobrinho, ["Algebra and Algorithms for QoS Path Computation and Hop-by-Hop Routing in the Internet"](https://ieeexplore.ieee.org/abstract/document/1026010), IEEE/ACM Trans. Networking 10(4), 2002.
- Yang, Buluç and Owens, ["Implementing Push-Pull Efficiently in GraphBLAS"](https://arxiv.org/abs/1804.03327), ICPP 2018.
- Structural analysis in Modelica compilers: Dulmage–Mendelsohn decomposition and block triangular form.

**Sum-products and provenance**

- Abo Khamis, Ngo and Rudra, ["FAQ: Questions Asked Frequently"](https://arxiv.org/abs/1504.04044), PODS 2016, arXiv:1504.04044.
- Atserias, Grohe and Marx, ["Size Bounds and Query Plans for Relational Joins"](https://arxiv.org/abs/1711.03860), FOCS 2008 and SIAM J. Comput. 2013.
- Green, Karvounarakis and Tannen, "Provenance Semirings", PODS 2007.
- Deeds, Ahrens, Balazinska and Suciu, ["Galley: Modern Query Optimization for Sparse Tensor Programs"](https://arxiv.org/abs/2408.14706), SIGMOD 2025. Wang et al., ["SPORES: Sum-Product Optimization via Relational Equality Saturation"](https://arxiv.org/abs/2002.07951), PVLDB 13, 2020. Shaikhha, Huot, Smith and Olteanu, ["Functional Collection Programming with Semi-Ring Dictionaries"](https://arxiv.org/abs/2103.06376) (SDQL), OOPSLA 2022.
- † Eisner, Goldlust and Smith, "Compiling Comp Ling: Weighted Dynamic Programming and the Dyna Language", HLT-EMNLP 2005.

**Certificates and evidence**

- McConnell, Mehlhorn, Näher and Schweitzer, "Certifying Algorithms", Computer Science Review 5(2), 2011.
- Bernardy, Jansson and Claessen, "Testing Polymorphic Properties", ESOP 2010.
- OEIS A000110 (Bell numbers), A000670 (weak orders), A002415 (squares in a grid).
- † Freivalds, "Fast Probabilistic Algorithms", MFCS 1979. † Knuth, TAOCP vol. 3, §5.3.4 (the 0–1 principle). † Schwartz, "Fast Probabilistic Algorithms for Verification of Polynomial Identities", J. ACM 27(4), 1980.

**E-graphs and assumptions**

- de Kleer, "An Assumption-Based TMS", Artificial Intelligence 28(2), 1986.
- Singher and Itzhaky, ["Colored E-Graph: Equality Reasoning with Conditions"](https://arxiv.org/abs/2305.19203), arXiv:2305.19203.
- Zhang et al., ["Better Together: Unifying Datalog and Equality Saturation"](https://arxiv.org/abs/2304.04332) (egglog), PLDI 2023.
- Schneider et al., "Slotted E-Graphs", PLDI 2025.
- Van der Cruysse and Dubach, "Latent Idiom Recognition for a Minimalist Functional Array Language Using Equality Saturation", CGO 2024.

**Models, tokens and structure**

- Blinn, Li, Kim and Omar, ["Statically Contextualizing Large Language Models with Typed Holes"](https://arxiv.org/abs/2409.00921), OOPSLA 2024.
- Mündler et al., ["Type-Constrained Code Generation with Language Models"](https://arxiv.org/abs/2504.09246), PLDI 2025.
- Park et al., ["Grammar-Aligned Decoding"](https://arxiv.org/abs/2405.21047), NeurIPS 2024.
- Sun et al., ["AI Coders Are Among Us: Rethinking Programming Language Grammar Towards Efficient Code Generation"](https://arxiv.org/abs/2404.16333) (SimPy), ISSTA 2024.
- [CODESTRUCT, arXiv:2604.05407](https://arxiv.org/abs/2604.05407). [EggMind, arXiv:2604.17364](https://arxiv.org/abs/2604.17364). [AlphaEvolve, arXiv:2506.13131](https://arxiv.org/abs/2506.13131).
- Bowers et al., "Top-Down Synthesis for Library Learning" (Stitch), POPL 2023. Cao et al., "babble: Learning Better Abstractions with E-Graphs and Anti-Unification", POPL 2023.
- BQN's documentation on syntactic roles (mlochbaum.github.io/BQN).

**Parsing, cost and testing**

- Cameron et al., "Bitwise Data Parallelism in Regular Expression Matching" (Parabix), PACT 2014. Mytkowicz, Musuvathi and Schulte, "Data-Parallel Finite-State Machines", ASPLOS 2014.
- Blelloch and Greiner, "A Provable Time and Space Efficient Implementation of NESL", ICFP 1996.
- Liu et al., ["NNSmith: Generating Diverse and Valid Test Cases for Deep Learning Compilers"](https://arxiv.org/abs/2207.13066), ASPLOS 2023.
- Clifford and Clifford, "Simple Deterministic Wildcard Matching", IPL 101(2), 2007.

---

# Part three: what would change the answer?

*The editor commands are sketches. [Experiments 11–13 and a Lean proof](../verification/README.md#checks-behind-part-three) are runnable.*

The most interesting promise in part one is that a person and a model can point at the same intermediate value. Give that gesture a meaning: **pin an observation**. A pin can be a whole result, a length, a single cell, or whether the expression succeeded. Now leave part of the program unfinished. Which pins already have answers? Which question would distinguish the remaining programs? Once the program works, which input edits would change a pin?

## Run a program with a hole in it

Take day 1. Suppose we know to rank by count but haven't decided how to break ties. Give the hole a precise domain: any ordering within each equal-count group. Use the same choice wherever the same ranking is shared.

```text
xs = [5 5 2 2 3 3 1 7]                 ties = ?

> :Inspect most.keys[0:3]             AMBIGUOUS   [5 2 3] or [2 5 3] or …
> :Inspect most.product               CERTAIN     30
> :Inspect least.product              AMBIGUOUS   35 via [1 7 5]; 14 via [1 7 2]; …
```

All six orders at the top select the same three keys. At the bottom, `1` and `7` leave one seat for three candidates. A debugger that stops at the hole loses the answer 30. A debugger that silently picks a tie rule invents an answer for `least`.

**A hole needs an identity.** Here's a test for all three source views:

```tessera
counts ← frequencies [2 3 5 7]
t ← ?tieOrder(counts)
most  ← counts → keysByCount(desc, ties: t) → take 3 → product
least ← counts → keysByCount(asc,  ties: t) → take 3 → product
gap ← most - least
```

All counts tie. Each product can be 30, 42, 70 or 105. Yet `gap` is certainly zero: both branches use the same `t`. Replacing the two uses by independent holes allows a gap of 75. A graph edit that clones a choice can change the answer. So can an optimizer that merges two fresh choices. Give “link to this hole” and “make a fresh hole” distinct edit actions, and test that the formatter preserves the distinction.

**A small decision procedure.** Assume distinct integer keys, exact products and `0 < k ≤ number of keys`. Let `A` be the keys strictly ahead of the cutoff group `T`, and `r = k − |A|`. Every legal top-k contains `A` and exactly `r` keys from `T`.

```text
observation       all tie orders agree exactly when …
ordered prefix    every group touched by the prefix has size one
selected set      r = |T|
product           r = |T|  or  0 ∈ A
```

For the last row, suppose `r < |T|` and `0 ∉ A`. Pick `r−1` nonzero keys from `T`. At most one key is zero, so this leaves at least two choices for the last seat. Multiplying the same nonzero integer by two different keys gives two different answers. The proof constructs the diagnostic. `k = 0` gives the empty prefix and product 1. Too few keys gives the same error under every order.

Given the cutoff count, a scan suffices to decide product certainty; enumerating a tied group of size `m` can take `m!` orders. [Experiment 12](../verification/12_ties.py) sorts to display witnesses and compares the rule with all legal orders on 4,096 count profiles. In **18,564 of 53,248** observations the product was certain while the ordered prefix was ambiguous. These counts describe the test space. The integer contract matters: with `xs = [2 2 1 5]` and `k = 2`, the products 2 and 10 coincide modulo 8.

**What the compiler may do.** For a pin `C`, two candidates `p,q` are interchangeable on input `x` when `C(p(x)) = C(q(x))`, including observable errors. An optimizer can guard a cheaper selection *inside the product* with the last row. Merging the two rankings in an e-graph would leak that equality into other consumers. Pinning the prefix may require a second, stable plan. Show that it was recomputed. Keep the source graph and its stable semantics intact.

This also sets a limit on the editor's confidence. `CERTAIN` quantifies over the stated, nonempty family of completions **on this input**. Two admissible completions suffice for `AMBIGUOUS`. If a search times out, show `UNKNOWN`. If the constraints admit no completion, report the conflict. A type-compatible shortlist from a model can only say “these candidates agree.”

## Let the hole ask a question

Suppose the candidates are the four implementations in experiment 02. Can a single example distinguish all of them? It depends on where the user put the pin.

| Tie policy for most frequent first | Ordered top three on `[2 5 3 3 2 5]` | Product on that input | Product on `[2 3 7 5 2 7 5 3]` |
| --- | --- | ---: | ---: |
| First appearance | `[2 5 3]` | 30 | 42 |
| Reverse first appearance | `[3 5 2]` | 30 | 105 |
| Earliest last appearance | `[3 2 5]` | 30 | 70 |
| Smaller key | `[2 3 5]` | 30 | 30 |

Both distinguishing inputs are shortest for their pins. To separate first from last appearance, two keys must tie with count at least two. Below length six that leaves at most one other occurrence, hence at most two orders. For four different products, the **cutoff** group must have at least four keys (a group of three has at most three subsets of any fixed size). First and last appearance must disagree in that group, so each key occurs at least twice. That costs eight positions.

So `:Which` can ask “On `[2 3 7 5 2 7 5 3]`, which key should be left out?” The four possible replies are `5`, `2`, `3`, `7`. Save the reply as a test at the chosen pin. Offer “none of these” and keep the hole open. If the programmer only specified a product, asking them to specify the order as well would silently strengthen the contract.

### Can this work beyond four handpicked alternatives?

[Experiment 11](../verification/11_questions.py) turns the law miner into a guessing game. Think of a pipeline of up to four steps from its 17 operations, say `sort` or `∑`. Tell it the result type. Answer yes or no for the indicated input; a missing cell or a failed computation counts as no.

```sh
uv run --python 3.12 verification/11_questions.py --play array
# or use --play scalar
```

```text
[2, 0] → second ≥ -3?             y
[-3, -1, -4, 0] → first ≥ 0?      n
[6, 5, 3, 4, 3] → first ≥ 6?      n
…
One match: sort. 60 spellings in this bank class.
```

The miner has already paid for a table: 23,897 well-typed pipelines × 150 inputs. Group equal rows by result type and outputs, including failures. There are 3,914 array rows and 1,541 scalar rows. **The experiment identifies a row.** Keep every spelling behind it.

| What can the questioner see? | Questions to identify the row |
| --- | --- |
| All original input/output examples | 150 fixed |
| Pick fixed inputs greedily, separating the most remaining pairs | 18 fixed |
| Smallest fixed subset of the bank, full outputs | **15 fixed** |
| Choose each input after seeing previous full outputs | 1.984 mean, 7 worst |
| Only yes/no comparisons on those 15 inputs | 11.954 mean, 12 worst for arrays; 10.671 mean, 11 worst for scalars |

Means give each distinct row equal weight within the indicated population. The full-output strategy can ask for a whole array. The binary strategy reads **only the length, first two or last two cells, or the scalar result**, and compares one reading to a threshold. With just the first and last cells plus length, even all 150 inputs distinguish only 5,434 rows. One extra cell at each end restores all 5,455.

**Why 15 is minimal.** This is *Distinct Vectors*. For each pair of different rows of the same type, select at least one column where they differ. Start with a few such clauses, ask a SAT solver for at most `k` columns, then group rows by their selected columns. Each collision supplies a missing clause. Unsatisfiability even on a subset of clauses rules out `k`; a collision-free projection proves feasibility. The script rules out 14 and rechecks a witness of size 15. The search can be exponential. Do it offline.

**Why the binary trees are optimal here.** For `N` equiprobable leaves put `h = ⌈log₂ N⌉`. Any binary tree needs worst depth at least `h`. Minimum total depth is `N(h+1) − 2ʰ`: in an optimum the leaf depths differ by at most one (otherwise collapse a deepest sibling pair and split a shallowest leaf). Filling levels `h−1,h` gives the formula. A search trying thresholds near each median, with backtracking, actually attains both bounds:

```text
arrays     182 leaves at depth 11 + 3,732 at 12   →   46,786 total
scalars    507 leaves at depth 10 + 1,034 at 11   →   16,444 total
```

Every row was replayed. There is no guarantee that a different vocabulary admits such splits. Even here “second ≥ −3?” is a strange question for a person. Try plain-language choices like the omitted key above for people, and send comparisons to a runnable reference when there is one. Count time to answer, mistakes, skipped questions and repair tokens in the model experiment.

**The dangerous shortcut.** On 150 fresh inputs, 17 pipelines disagreed with their representatives in four classes. For `[7]`, `min → range → drop 1` gives `[1 2 3 4 5 6]`. Rotating left gives `[2 3 4 5 6 1]`; reversing gives `[6 5 4 3 2 1]`. These two continuations agreed on the entire original bank. Keep the alternatives, split the row on the new input and retain the old answers. Never install a rewrite on the strength of a successful guessing game.

## Ask the same question of the data

Point at day 3's total count. Which cell should I change to make it larger?

```text
> :Impact total by flip(grid)
grid       change in total       total now: 2
###         −1  −1  −1
#.#         −1  +4  −1           best edit: fill the center → 6
###         −1  −1  −1
```

The center occurs in **none** of the squares contributing to the current answer. A trace of successful matches alone cannot explain this suggestion.

Write `xᵥ ∈ {0,1}` for occupancy. Over **all possible geometric squares** `s`, the count is `F(x) = Σₛ ∏ᵥ∈ₛ xᵥ`. Each corner occurs once per term. Holding the other bits fixed makes `F` affine in that bit, so its ordinary partial derivative gives an **exact** finite edit:

```text
flip gain at v = (1 − 2xᵥ) ∂ᵥF
∂ᵥF           = number of squares containing v whose other three corners are occupied
```

This is where a tangent really does compute an edit. For `x²` on bits the derivative at zero still misses the flip. The check belongs on the logical polynomial. Differentiating a trace that already discarded every zero term would miss the center too.

**Build the entire map in one pass over occupied pairs.** Treat each unordered pair of trees as a diagonal. Rotate it 90° about its midpoint to obtain the other two corners `u,v`. Skip nonintegral or out-of-bounds corners. If `u` is occupied, increment `support[v]`; if `v` is occupied, increment `support[u]`. For each requested corner, the other three contain exactly one opposite diagonal, so every contribution arrives once. The sum of support over occupied cells is four times the current count. Store only nonzero gains.

That costs expected `O(n²)` time for `n` trees with hash lookups and `O(min(HW,n²))` extra entries. A dense heatmap also costs `Θ(HW)` to display. A single click is one lookup. What happens when we drag the brush?

### A patch of k cells costs O(k²), independent of the board size

Four edits to an empty 2×2 board make one square. Every single flip and even every pair of flips on the empty board scores zero. How can looking at pairs suffice?

Order the distinct flips arbitrarily. Write `Bᵢ` for the board just **before** flip `i`, `B` for the original, and `ΔᵢF(B) = F(flipᵢ B) − F(B)`. Then

```text
F(final) = F(B) + Σᵢ ΔᵢF(B) + Σᵢ<ⱼ ΔᵢΔⱼF(Bᵢ)
```

The first sum comes from the map. In the second, a pair of cells belongs to at most **three** squares: one on either side of the segment, one across the diagonal. Each contributes zero unless both remaining corners are occupied in `Bᵢ`. If they are, add `+1` for two insertions or two removals, `−1` for a mixed pair. In the empty 2×2 example the last pair sees the first two cells already filled. It contributes the missing one.

**Proof.** The total change is the sum of `ΔⱼF(Bⱼ)` along the edit path. Telescope each of those terms along its own preceding path, starting at `ΔⱼF(B)`. Each earlier step `i` contributes the mixed difference at `Bᵢ`. This is the fixed-order construction for `k = 2` in the Shapley–Taylor interaction index (equation 4, where `k` denotes interaction order). Attribution averages over orders; the total is exact in any one order. Store the earlier flips in a set and probe the original board through it. With expected constant-time membership, that takes `O(k²)` time and `O(k)` scratch space for `k` flips.

**A compiler rule worth trying.** For a count of fixed-size patterns with distinct cells, bind two positions to the edited coordinates and ask the planner to bound the number of completions. A constant bound **and** a constant-time way to enumerate them suffice for this batch plan, given the single-edit map. A pair of vertices in a graph can share arbitrarily many triangles; that query needs a different cost estimate. Building the initial map is a separate planning problem.

### When to pay for the map

[Experiment 13](../verification/13_square_edits.py) uses a seeded 141×141 board with 1,290 trees. The Python index took **123.7 ms** to build and stored 16,175 nonzero gains. The local baseline toggles cells in order, checking each occupied opposite corner. The full baseline runs experiment 08's tiled NumPy plan on a prepared grid. Median milliseconds per preview over five batches of eight after warm-up, on one machine:

| Cells flipped | Indexed patch | Local updates | Full recount |
| ---: | ---: | ---: | ---: |
| 1 | 0.00054 | 0.175 | 9.197 |
| 4 | 0.00312 | 0.665 | 9.315 |
| 16 | 0.04984 | 2.686 | 9.538 |
| 64 | 0.82567 | 10.770 | 9.976 |
| 256 | 13.35621 | 46.294 | 12.328 |

Use local updates for an occasional click. At 16 cells, roughly 47 previews against **the same base** paid for the index; at 256 a fresh count won even with the index built. A committed edit invalidates the map. The good use case is exploring alternatives, especially if someone already asked for the heatmap.

Every one of the 262,144 board/patch pairs on a 3×3 grid agreed with directed-edge enumeration, as did 1,000 random rectangles. [Lean](../verification/SquareEdits.lean) checks the expansion for arbitrary edit lists and integer observations, the local one- and two-corner identities, and recovery of a square's corners from its diagonal. The Python enumeration, sparse representation and cost measurements remain empirical.

## What I'd build first

1. **Day 1 with a missing tie rule.** Pin the product, leave ties open, show a certain result and two conflicting witnesses, then turn the user's choice into a regression test. Pin the ordered keys too and show precisely why the plan changes. This exercises both human and graph interfaces with one example.
2. **Try erasing working code.** Hide a small typed subgraph and use the original as an oracle. Compare random examples, adaptive questions and the same questions after the downstream consumer. Score recovery on fresh inputs and separately on the pinned intermediate. A repair can pass the former and fail the latter.
3. **Make day 3 the second editor demo.** Select a result, paint the input cells by signed effect, preview a brush stroke and show when the planner switches to a recount. Keep the three queries `:Explain` (what contributed), `:Impact` (what would change it) and `:Which` (what would distinguish candidates) separate.

## Reading behind part three

- Omar et al., [*Live Functional Programming with Typed Holes*](https://arxiv.org/abs/1805.00155); Lubin et al., [*Program Sketching with Live Bidirectional Evaluation*](https://arxiv.org/abs/1911.00583). Evaluation through holes and propagation of examples.
- Amarilli, Ba, Deutch and Senellart, [*Computing Possible and Certain Answers over Order-Incomplete Data*](https://arxiv.org/abs/1801.06396). Quantifying over completions of a partial order. The top-k product criterion above is the specialization tested here.
- Froese et al., [*Exploiting Hidden Structure in Selecting Dimensions that Distinguish Vectors*](https://arxiv.org/abs/1512.01150). Minimum separating columns and hitting sets.
- Tiwari et al., [*Information-theoretic User Interaction*](https://arxiv.org/abs/2006.12638); Nandan and Kumar, [*Ambiguity Resolution with Human Feedback for Code Writing Tasks*](https://arxiv.org/abs/2508.14114); Barnaby et al., [*Choose, Don't Label*](https://arxiv.org/abs/2604.08792) (2026). Choosing inputs, asking about ambiguity, and offering behavioral choices.
- Baur and Strassen, [*The Complexity of Partial Derivatives*](https://doi.org/10.1016/0304-3975(83)90110-X); Darwiche, [*A Differential Approach to Inference in Bayesian Networks*](https://arxiv.org/abs/1301.3847). All partials at constant-factor arithmetic circuit cost and sensitivity queries on polynomials. The sparse diagonal algorithm needs its own counting argument.
- Ahmad et al., [*DBToaster*](https://arxiv.org/abs/1207.0137); Sundararajan, Dhamdhere and Agarwal, [*The Shapley Taylor Interaction Index*](https://proceedings.mlr.press/v119/sundararajan20a.html), [fixed-order formula](https://ar5iv.labs.arxiv.org/html/1902.05622#S2). Higher differences as maintained views and as interactions along an edit order.

---

# Part four: what do the laws guarantee?

Two of Bend's own examples make a good first lesson in verification. Its [insertion sort laws](https://github.com/bendlang/bend/blob/6dda2093ab084e21529e1906b3d0e55b8b5ebe50/demos/proof_insertion_sort/LAWS.bend) require ascending order and preservation of every value's multiplicity. Its [parallel sort laws](https://github.com/bendlang/bend/blob/6dda2093ab084e21529e1906b3d0e55b8b5ebe50/demos/pure_par_sort/LAWS.bend) focus on preservation of the sum of the leaves. Returning the input unchanged would satisfy the latter `sort_leaves` law. Even adding “ascending” would allow `[1 3] → [2 2]`.

That gives Tessera a job *before anyone writes an implementation*. Select a result and ask **could two implementations obey every law and disagree here?** Part three asked this of a finite list of candidates. A contract lets us ask it of every result the laws permit.

## Let the language check the question

Write `D(x)` for the promised input domain, `L(x,y)` for the laws on a result, and `P(x,y)` for a pin. For a pure function intended to return a value, generate separate goals:

```text
domain example     ∃ x. D(x)
realizability      ∀ x. D(x) ⇒ ∃ y. L(x,y)
determination      ∀ x y z. D(x) ∧ L(x,y) ∧ L(x,z) ⇒ P(x,y) = P(x,z)
implementation     ∀ x. D(x) ⇒ f(x) terminates with some y satisfying L(x,y)
```

An impossible contract passes determination vacuously. A constant-zero specification can pass all four checks and still describe the wrong application. Keep examples that distinguish the intended behavior. If failure is part of the API, include the error in the result type. If the promise is only “on return”, display termination as a separate obligation.

Negating determination gives an editor command: find **one input and two legal results** whose pins differ. Both results can be checked against the laws without running a candidate program. For these pointwise laws that is enough to show a gap in the specification. For laws relating multiple calls, the alternatives must also respect those relationships. A timeout leaves the question open.

## A sort contract can determine one column and leave another open

Tessera's `grade` returns the positions that would sort a vector. Try giving a physical plan just two obligations. Here `iota(n)` is the vector of zero-based positions, `bag` retains multiplicities, and `ascending` allows ties.

```tessera
law grade_plan(keys, order):
  bag(order) = bag(iota(length(keys)))
  ascending(gather(keys, order))
```

```text
> :Which grade_plan  keys = [2 2 1]
                               legal A       legal B
order                          [2 0 1]       [2 1 0]
gather(keys, order)            [1 2 2]       [1 2 2]     determined
gather([A A B], order)         [B A A]       [B A A]     determined
gather([A C B], order)         [B A C]       [B C A]     ambiguous
                               input rows 0 and 1 tie on 2 but carry A and C
```

**Exact rule.** For a fixed input, every legal sort gives the same full sequence of observed values **if and only if** rows equal on the sort key agree on the observed value. In database terms this is the functional dependency `key → observed value` on that input.

*Proof.* The multiset and ascending order fix the sequence of keys. If a key determines its observed value, substitute that value at every occurrence. Conversely, swap two equal-key rows with distinct observations in any legal result. The permutation and sorted keys survive, and the observations change.

[The Lean proof](../verification/SortLaws.lean) works for lists of any length, integer keys and arbitrary row and observation types. It constructs a legal result using merge sort, proves both directions and proves the replacement rule: once the reference and candidate meet the two obligations, agreement on ties suffices to replace one by the other under that projection. **No pairwise comparison of sorting algorithms is needed.** The theorem models rows carrying their original positions. The lowering from a Tessera gather to those rows is still a compiler obligation.

This suggests three ways to discharge the same goal:

- **From the graph:** if the column is `2 × key + 1`, equal keys imply equal values. No data scan.
- **On this run:** after sorting, check adjacent equal-key rows for different observed values. Equal keys form contiguous groups, so one linear pass suffices. On failure, restore stable order in the affected groups or rerun the stable plan. Charge for the check and fallback.
- **By a stronger contract:** if the caller sees the positions, order ties by original position. This is what the stable source primitive promises. An optimizer may use the weaker contract only inside a consumer for which it proves agreement.

The rule concerns the *whole projected sequence*. An exact integer sum can ignore permutations even when the condition fails. Day 1's product of a prefix has its own cutoff rule. Make the pin part of the goal.

## Who gets to change the claim?

Borrow [Bend's division of work](https://github.com/bendlang/bend/blob/6dda2093ab084e21529e1906b3d0e55b8b5ebe50/guide/GUIDE.md#L319-L332): the project owner reviews `LAWS.bend`; the implementation author supplies `PROOF.bend`. Borrow [Rattle's local contracts](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/GUIDE.md#contracts): the caller owes `requires`, the callee owes `ensures` on return, and totality is explicit. Rattle generates goals with the facts available at each program point. A missing proof would fit the same typed-hole interface as missing code.

**Could an agent write all three: the law, the implementation and the proof?** Yes. Keep the evidence for adopting the law independent of the implementation it will judge. Record where each clause came from: a requirement, a caller's contract, an accepted example, or an observation of existing behavior. The last can reproduce an old bug. Use `:Which` to find a case where plausible laws disagree, then look for evidence that settles it. For example, a caller promising FIFO processing of equal timestamps needs stability. A caller summing exact integer balances gives us no evidence either way.

Keep **application promises**, **implementation proofs** and **optional optimizer assumptions** distinct. A sampled identity can propose a plan. It cannot close a required proof. A model repairing a plan may change the code and proof together. Changing an accepted law, a helper it depends on, or an allowed assumption should produce a separate decision under the project's change policy, even if the law's text stayed put.

```text
> :Verify grade
implementation edit    stable merge → parallel partition
contract edit          requires true → requires unique(keys)
lost input             [2 2]      previously accepted
domain preservation    REFUTED    the new precondition excludes the witness
stable ties            OPEN       still owed on the original domain
```

For a replacement contract check `D_old ⇒ D_new` and, on old inputs, `L_new ⇒ L_old` for the public result. If only a projection is public, every new permitted observation must be permitted by the old contract. Compare termination and error promises too. This catches the particularly tempting repair of proving a theorem by shrinking its domain.

## How much proof work should an edit cost?

Try writing just the clear, executable reference for day 1. Give the library a reusable theorem that replacing a stable sort followed by `take k` with bounded selection preserves the prefix under the same tie policy and short-input behavior. The optimizer supplies the theorem arguments and discharges the local premises. This proves agreement with the reference. Examples and application laws still have to tell us whether the reference solves the right problem.

| Edit | Work the checker should have to do |
| --- | --- |
| Switch glyphs to names | Confirm the same elaborated graph, including hole identities. Reuse the proof. |
| Change `take 3` to `take 5` | Instantiate the same theorem. Revisit the distinct-key bound and callers that relied on three being enough. |
| Replace the selection kernel | Prove the new kernel meets the existing contract. Reuse callers' proofs that depend only on that contract. |
| Change the tie policy | Show a distinguishing input. Revisit every claim that depended on the old policy. |

Cache checked results with the exact claim, dependencies, assumptions and checker version. Check cheap local obligations during editing. Run expensive searches against a snapshot, cancel obsolete work, and attach answers only to matching goals. While a faster plan awaits proof, keep running the checked plan **for the current program** if one exists. If a required application law is open, label previews exploratory and block a verified release.

**Measure the cost over a sequence of changes.** Replay the same tasks and edits with tests alone, generated properties, mandatory proofs from a cold cache, and reusable proofs with background checking. Hold the acceptance criteria and independent evaluation cases fixed. Count the initial library proof effort, agent tokens, total compute, time blocked waiting for evidence, retries, missed defects and incorrect specifications. Report cold and warm results separately. Moving work into the background can hide latency while still consuming the entire inference budget.

The question worth answering is **how many edits, if any, pay back the first proof?** Track where agents repeatedly need to intervene. A recurring proof obligation is a candidate for a library theorem; a recurring wait is a reason to revisit the feedback loop.

## Where does the proof stop?

[Rattle](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/README.md) proves contracts on MIR. Its [backend refinement theorem](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/compiler/backend/refinement/README.md) relates eligible executions without foreign code to that MIR under a model of x86-64 Linux. Its [trust statement](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/THREAT_MODEL.md) explicitly calls out source lowering and resource failures. [Bend](https://github.com/bendlang/bend/blob/6dda2093ab084e21529e1906b3d0e55b8b5ebe50/README.md#limitations) offers a second check of translated terms with `--verdict`. It leaves the translation and generated executables outside that proof. Its [runtime limits](https://github.com/bendlang/bend/blob/6dda2093ab084e21529e1906b3d0e55b8b5ebe50/WONTFIX.txt) include a finite representation for the theory's unbounded naturals.

For a language with three source views the front end deserves special attention. Show the actual elaborated claim next to the source, including resolved names, implicit axes, arithmetic mode, hole identities and error behavior. Let the user inspect the graph the proof checker saw. A round trip through a formatter can preserve the same misunderstanding in both directions.

```text
> :Evidence sorted_values
claim        every legal grade yields the same sequence of keys
checked      Lean theorem on lists of rows, integer keys
assumptions  propext, Quot.sound
open         Tessera source → row model; selected kernel → machine code
excluded     allocation, elapsed time
```

**First experiment:** keep the interpreter and one law file. Let the optimizer propose a plan, then have a separate checker replay its obligations against the reviewed claim and the exact graph being run. Try three edits: change the sort algorithm, remove the tie clause, redefine `ascending` to always return true. The first should need a new implementation proof; the others should show what guarantee changed. A required open goal blocks a verified build. Keep exploratory runs available with the missing evidence visible.

Related work: [IronSpec](https://www.usenix.org/conference/osdi24/presentation/goldweber) tests the specifications themselves. [DafnyCert](https://arxiv.org/abs/2611.15548) checks whether contracts uniquely determine outputs and supplies witnesses of weakness. The Tessera variation is to ask about the selected observation. [Fundamentals of Order Dependencies](https://arxiv.org/abs/1208.0084) gives the database perspective on using dependencies to optimize ordering.

---

# Part five: representations that collapse the work

*Added December 18, 2026, after reviewing parts one through four. Six zero-dependency Python checks live in `../verification/14_*.py`–`19_*.py` and can be run with `python3` or `uv`. As above, these test the mathematics against plain baselines; no Tessera compiler exists yet.*

Parts two through four established what Tessera's logical operations mean, how holes behave under pinned observations, and what contracts determine. Looking across all four parts together exposes a sharper pattern: several open problems that look like separate compiler passes are actually **representation choices** — for equivalence classes, memory addresses, huge or repeatedly queried arrays, exact linear systems, sequential loops, and cost/question models.

## Review of parts one through four

A few concrete gaps, tensions, and notation clashes to clean up before writing the compiler:

- **Global e-graphs clash with pinned observations.** Part two uses one global e-graph tagged with *upstream* assumptions (`∑ may reorder`, `no overflow`). Parts three and four note that a weaker contract (unstable selection inside `∏`, unsorted gather inside `∑`) is valid only inside a consumer that cannot observe the difference, and warn against leaking that merge to sibling consumers — without giving the e-graph a way to hold *downstream* observation-relative equivalences.
- **Hole sharing breaks naive hash-consing.** Part three's `t ← ?tieOrder(counts); gap ← most - least` shows that two references to one hole `t` behave differently from two fresh holes `?tieOrder(counts)` and `?tieOrder(counts)`. Term-based e-graphs hash-cons syntactically identical expressions into one e-class; Tessera's IR needs explicit sharing and multi-output wires (string diagrams / open hypergraphs), not a plain term DAG.
- **Multidimensional layouts are still missing.** Part one relies heavily on rank-polymorphic shapes (`⍉`, `↯`, `⧈`, named axes, `@memory ≤ 512 MiB`, `@device gpu`). Parts two through four only treat 1D sequences, 2D bitmaps, and flat list models.
- **Day 7's exact solver hits expression swell as density grows.** Part two's sparse `ℚ` solver took 87 ms because Day 7's graph is nearly tree-like, while the float64 fallback was slower and fails on ill-conditioned systems. Denser coupled rational systems need an exact solver that avoids intermediate bignum blowup.
- **Day 8's backward trace stops at indexing.** Pulling indices backward handles `password[a ‥ b)` for small slices, not reductions (`∑`, `frequencies`, lexing, or max-subarray) over a `10¹²`-element slice.
- **`:Cost` and `:Which` leave information on the table.** Part two's AGM bound uses only input lengths, so it degenerates to Cartesian products on acyclic queries and ignores degree skew. Part three's `:Which` uses offline SAT (exponential in worst case) with uniform priors, uniform question costs, and full-row identification — ignoring both LLM candidate probabilities and equivalence classes induced by a pinned observation.
- **Small notation and testing loose ends.** `⊗` means Cartesian product in part one's day 3 comprehension and semiring multiplication in part two (`(⊕, ⊗)`). Part two's *Lexing is a scan*, *Faster `⍥`*, and *Views are lenses* remain untested, and `∂` carries three distinct meanings across parts one–three (tangent derivative, monotone set change, Boolean partial difference) that coincide only on multilinear/affine forms.

## Observers are quotients

Part two's law miner had to rediscover 13 separate rules saying "multiset consumers ignore order" (`⇌ → ∑ ≡ ∑`, `sort → /↥ ≡ /↥`, …), plus separate rules for `◴`, `⧻`, and wrapping integers. As the vocabulary grows, pairwise consumer–producer laws grow as `O(M · N)`. Meanwhile, parts three and four need an optimizer that merges `unstable_top3` with `stable_top3` inside `∏` without leaking that merge into a sibling pin on `most.keys[0:3]`.

Factor both problems through a **lattice of observers** `𝒪`, where each element is an equivalence relation (a quotient) on values. For integer sequences under strict error semantics, the lattice is a diamond, not a chain:

```text
           Exact
             │
          Multiset
           ╱    ╲
         Set   Length
           ╲    ╱
          NonEmpty
             │
           Dead      (same defined / error status)
```

`Set` and `Length` are incomparable: `[1 1]` and `[1]` share a `Set` but not a `Length`, while `[1 2]` and `[3 4]` share a `Length` but not a `Set`. Their meet is `NonEmpty` (both decide emptiness); their join is bounded by `Multiset`. Scalars have their own chain `SExact ⊒ SMod64 ⊒ SDead`.

Now give every primitive `f : A → B` two local declarations — `O(M + N)` total instead of `O(M · N)`:

1. **Backward observer map `f♯ : 𝒪_B → 𝒪_A`** — the coarsest input quotient that still determines `f(x)` modulo `q` (`x ~_{f♯(q)} y ⇒ f(x) ~_q f(y)`). This is the pullback of equivalence relations along `f`, dual to part two's forward fact lattice.
   - `∑♯(SExact) = Multiset`, `/↥♯(SExact) = Set`, `⧻♯(SExact) = Length`, `◴♯(Length) = Set`.
   - Partial operations keep errors visible even at `Dead`: `/↥♯(SDead) = NonEmpty` (fails iff empty), `stable_top3♯(Dead) = Set` (fails iff `< 3` distinct keys), and `div2_unsafe♯(Length) = Multiset` (needs both length and whether `0` is present).
   - Stable tie-breaking surfaces automatically: `stable_top3♯(Set) = Exact` (first-appearance ties make even the *set* of top-3 keys depend on input order), whereas `unstable_top3♯(Exact) = Multiset`.
2. **Quotient identity** — the finest observer `q₀` at which a total primitive acts as the identity (`f(x) ~_{q₀} x`): `⇌`, `↻1`, `sort` at `Multiset`; `◴` at `Set`; `+1`, `×3`, `wrap64` at `Length`; `s_wrap64` at `SMod64`.

An **observer-quotiented e-graph** stores one equivalence relation `≡_q` per observer `q ∈ 𝒪`, closed under monotonicity (`q₁ ⊒ q₂` and `u ≡_{q₁} v ⇒ u ≡_{q₂} v`) and observer-indexed congruence (`u ≡_{f♯(q)} v ⇒ f(u) ≡_q f(v)`). This is the exact downstream dual of colored and contextual e-graphs (Singher and Itzhaky 2023; Hou, Laddad and Hellerstein 2025), which layer *upstream* branch assumptions.

In [experiment 14](../verification/14_observer_egraph.py):

- Local declarations pass 8,040 random equivalence-pair checks across 18 primitives. (The check immediately caught two subtle bugs on the first run: treating `Set` as finer than `Length` falsely merged `◴ → ⧻` with `⧻`, and giving `stable_top3♯(Set) = Multiset` broke on tied inputs.)
- Just **8 local quotient identities** derive **20 single-step** and **86 two-step** elimination laws automatically (`⇌ → sort → ◴ → /↥` drops to `/↥`, cost 305 → 15; `⇌ → ◴ → ⧻` drops `⇌` via `◴♯(Length) = Set` while keeping `◴`).
- **Part three's leakage problem disappears.** On `[5 5 2 2 3 3 1 7]`, adding the guarded merge `unstable_top3 ≡_Multiset stable_top3` lets a pinned `∏` extract `unstable_top3 → ∏` (cost 50 vs 135) while a sibling pin on the ordered prefix extracts `stable_top3` (cost 120) with zero leakage. When one materialized node serves two pins `(q₁, q₂)`, its required observer is their lattice join `q₁ ⊔ q₂` (`Exact ⊔ Multiset = Exact`).
- **Wrapping arithmetic fits the same lattice.** Inner `s_wrap64` nodes vanish under `SMod64` and stay intact under `SExact`.

**Seam: errors and incompatible joins.** Under strict error semantics, a partial map like `100 ÷ x` is *not* an identity at `Length` (`[1 0 2] → div → ⧻` fails while `⧻` returns 3), so dropping it requires either a totality proof or an explicit "may drop errors" assumption — yet `⇌ → div → ⧻` still validly drops `⇌` because `div♯(Length) = Multiset`. Also, if a shared wire feeds two incomparable observers (say `Set` and `Length`), their join jumps to `Multiset` (or `Exact` for incompatible scalar quotients), so the planner must compare materializing once at the join against computing two specialized views.

## Layouts and swizzles

Part two showed that 1D rearrangements compose as index maps. Multidimensional arrays (`↯`, `⍉`, slices, tiling for `@memory`, and `@device gpu`) need an algebra that composes directly without invoking an SMT solver on every reshape.

**Hierarchical layouts.** CuTe's layout algebra (Cecka 2026; formalized categorically via `Tuple` and `Nest` by Carlisle, Shah, Stern and VanKoughnett 2026) represents a strided index map as a pair `L = (Shape, Stride)` mapping flat index `i` by mixed-radix coordinate decomposition dotted with strides. Five algebraic operations — `coalesce`, `compose`, `complement`, `logical_divide`, and `right_inverse` — turn reshapes, transposes, strided slices, 2D tiling, and `°`/`⍜` inverses into one `(Shape, Stride)` pair with zero data motion. Coalescing immediately tells `:Cost` whether a view is contiguous (rank 1, stride 1) or strided.

**Seam: composition is not closed on arbitrary strides.** As Carlisle et al. formalize, `A ∘ B` is representable as a single flat layout only when `B`'s modes divide `A`'s mode boundaries cleanly (*admissibility*). For `A = (4, 4):(1, 10)` and `B = (5):(3)`, `A(B(i))` yields offsets `[0, 3, 12, 21, 30]` with differences `[3, 9, 9, 9]`; because 5 is prime, **no** flat `(Shape, Stride)` can represent it. In [experiment 15](../verification/15_layout_swizzle.py), all 361 power-of-two compositions, 4×4 logical-divide tilings of 16×16 matrices, and right-inverses verified exact, while 336 of 500 random non-power-of-two strided compositions were rejected by the divisibility check (125 prime-sized provably unrepresentable). When composition fails admissibility, the planner must either fall back to an explicit two-stage index map or materialize.

**Bank-conflict-free memory is linear algebra over `𝔽₂`.** On hardware with `2ᵇ` memory banks (32 banks on modern GPUs, `b = 5`), a `32 × 32` tile in row-major order reads rows conflict-free (1×) and columns with 32-way conflicts. The conventional fix — padding rows to width 33 — wastes 3.1% of fast scratchpad memory and breaks power-of-two vector alignment.

Instead, apply an invertible linear map `S ∈ GLₖ(𝔽₂)` to the `k`-bit address (pure XOR, zero padding, zero carries). Let `P_bank : 𝔽₂ᵏ → 𝔽₂ᵇ` project to the low `b` bank bits. Any warp access pattern spanning a `d`-dimensional subspace `V ⊆ 𝔽₂ᵏ` has conflict factor `2^(d − rank_{𝔽₂}(P_bank ∘ S|_V))` — so it is **conflict-free if and only if `P_bank ∘ S|_V` has full rank `d` over `𝔽₂`**.

Take block-triangular involutions `S(r, c) = (r, c ⊕ A r)` (self-inverse: `S² = I`, so `°S = S`). The rank condition reveals a hidden trap in textbook XOR swizzles and solves it cleanly on a `32 × 32` tile ([experiment 15](../verification/15_layout_swizzle.py)):

| Access pattern (32 threads) | Plain | `c ⊕ r` | `c ⊕ rev₅(r)` | Synthesized `𝔽₂` (6 taps) |
| --- | ---: | ---: | ---: | ---: |
| Row `(1 × 32)` | 1× | 1× | 1× | **1×** |
| Column `(32 × 1)` | 32× | 1× | 1× | **1×** |
| Subtile `(4 × 8)` | 4× | 4× | 1× | **1×** |
| Subtile `(8 × 4)` | 8× | 4× | 1× | **1×** |
| Main diagonal `(r = c)` | 1× | 32× | 8× | **1×** |
| Anti-diagonal `(r + c = 31)` | 1× | 32× | 8× | **1×** |

Standard `c ⊕ r` suffers 4-way conflicts on `4 × 8` and `8 × 4` tiles and 32-way conflicts on diagonals (`c ⊕ c = 0`). Bit-reversed `c ⊕ rev₅(r)` fixes both subtiles yet still suffers 8-way diagonal conflicts — and for a structural reason: **no pure 5-bit permutation matrix `P` can ever make rows, columns, and diagonals simultaneously conflict-free**, because every row of `I + P` has even weight over `𝔽₂`, so its columns sum to zero and `rank(I + P) ≤ 4 < 5` (confirmed across all 120 permutations). Adding a single extra XOR tap (`A` = cyclic rotation by 2 plus `r₂` into bit 2, 6 taps total — the exact minimum) eliminates conflicts across all six patterns simultaneously with zero padding.

## Compute without decompressing

Part two handled day 8's `10¹⁴`-length sequence by pulling single indices backward. What if the user reduces a huge slice (`∑`, `frequencies`, Kadane maximum subarray, or lexing), or runs many slice queries (`median`, `frequencies`, `⊚`) on a normal array? Two physical representations turn `O(n)` work into `O(log n)` without changing the logical program.

**Reversible-monoid straight-line programs (SLPs).** Any array built from seeds, concatenation, slices, reversals (`⇌`), and repetitions (`⍥`, `↯`) is a DAG (an SLP) of size `g` describing up to `2ᵍ` elements. To answer *any* associative reduction `f` over any slice `[a, b)` in `O(depth)` time, cache `f`'s summary on each DAG node — and to support `⇌` in `O(1)` even for **non-commutative** monoids, lift `(M, ⊕, e)` to the involutive monoid `M × Mᵒᵖ` storing `(forward, reverse)` summaries, where `rev(u, v) = (v, u)` and `(u₁, v₁) • (u₂, v₂) = (u₁ ⊕ u₂, v₂ ⊕ v₁)`.

In [experiment 16](../verification/16_compressed_arrays.py), four monoids — three of them non-commutative (Kadane max-subarray, polynomial rolling hash, and a 2-state DFA word counter) — matched materialized arrays on 200 random slices, then reduced a **`10⁵⁰`-element slice** inside a **`1.01 × 10¹⁰²`-element** day-8-style DAG across all four monoids in **1.66 ms** (`sum = −1.429 × 10⁴⁹`, `max_subarray = 8` across a reversed boundary, `4.286 × 10⁴⁹` runs).

**Seam.** Left-skewed builds (`x ← x ++ [a]` repeated `g` times) give depth `O(g)` rather than `O(log N)`; Ganardi, Jeż and Lohrey (2021) prove any SLP of size `g` can be balanced in `O(g)` time to depth `O(log N)` with `O(g)` size. Non-monoid queries (like `sort` over unbounded integers) still force materialization — unless the alphabet is small, in which case the histogram *is* a commutative monoid.

**Wavelet matrices as an indexed array layout.** A wavelet matrix (Claude, Navarro and Ordóñez 2015) rearranges an `n`-element array over `[0, 2ᵇ)` into `b` bitvectors of length `n`, occupying `n · b` bits plus ~6% for rank superblocks — essentially the same memory as the raw packed array — while answering random access, slice frequency (`rank`), `k`-th occurrence (`⊚`, `select`), **slice `k`-th smallest / median / top-`k` (`quantile`)**, and 2D orthogonal range counts in `O(b)` time.

On `n = 50,000` integers (`b = 12`, alphabet 4,096) in [experiment 16](../verification/16_compressed_arrays.py), querying medians of ~25,000-element slices:

| Plan (pure Python) | Build | Per query | Break-even | Extra space |
| --- | ---: | ---: | ---: | ---: |
| Plain slice + sort | 0 ms | 2,397.5 µs | — | 0 |
| Wavelet matrix | 65.2 ms | 4.3 µs (561× faster) | ~28 queries | +6.2% rank index |

**Seam.** For a single query, building the matrix loses badly; for large 64-bit alphabets without coordinate compression, `b = 64` multiplies space and query steps; and updates invalidate the matrix. The planner should choose it only for immutable arrays with repeated slice-order or slice-frequency queries (or an explicit `@index` hint).

## Exact solving without bignums

Part two left a tension on day 7's `solve constraints over ℚ`: exact `Fraction` elimination was fast on day 7's sparse tree-like graph (87 ms), yet dense or coupled rational systems suffer severe intermediate expression swell (`O(n log ‖A‖)`-bit numerators and denominators), while the float64 least-squares fallback was slower and collapses on ill-conditioned inputs.

**Dixon's `p`-adic lifting (1982) + Wang's rational reconstruction (1981) + part two's certificate** resolves both:

1. Factor `A mod p` **once** for a single fixed-width prime (`p = 2³¹ − 1`), using only machine-word arithmetic — zero bignums during elimination.
2. Lift the solution `p`-adically (`yᵢ = A⁻¹ rᵢ mod p`, `x ← x + yᵢ pⁱ`, `rᵢ₊₁ = (rᵢ − A yᵢ) / p`), gaining 31 bits of exact `p`-adic precision per triangular solve.
3. Reconstruct exact fractions via the truncated extended Euclidean algorithm and check `Ax = b` **early** (on steps `1, 2, 3, 5, …`), stopping the instant the exact certificate passes rather than paying for the worst-case Hadamard bound.
4. Lift part two's dual Fredholm uniqueness witness `yᵀA = e_target` using the **transpose of the same mod-`p` LU factors**, with no re-factorization.

Results from [experiment 17](../verification/17_padic_solve.py) (pure Python, exact `Fraction` vs Dixon):

| Dense integer system (`Aᵢⱼ ∈ [−9, 9]`) | Exact `ℚ` | Dixon `p`-adic | Speedup | Lifts | Max denom bits |
| ---: | ---: | ---: | ---: | ---: | ---: |
| `n = 15` | 2.27 ms | 1.02 ms | 2.2× | 4 | 59 |
| `n = 30` | 19.76 ms | 5.10 ms | 3.9× | 9 | 126 |
| `n = 50` | 107.74 ms | 22.52 ms | 4.8× | 19 | 232 |
| `n = 75` | 446.16 ms | 65.50 ms | 6.8× | 28 | 366 |

In native Rust/C where mod-`p` stays in `u64` registers while `Fraction` heap-allocates bigints, the gap widens much further. On a **14 × 14 scaled Hilbert matrix** (`κ > 10¹⁸`), float64 misses the integer solution `[1 ‥ 14]` by **51.6**, whereas Dixon returns the exact certified answer in **1 lift (0.32 ms)** and lifts exact 34-bit inverse entries in 3 lifts. At `n = 40`, the dual certificate `yᵀA = e₀` lifted from the same LU factors in 13 lifts and matched `yᵀb = x₀` exactly.

**Seams.** First, on a sparse day-7-style network (`n = 150`, ~2 nonzeros/row, integer answer), **plain sparse exact `ℚ` won (1.44 ms vs 4.11 ms for dense Dixon)** even though Dixon needed only 1 lift: when fill-in is tiny, bit swell never happens, so Dixon only pays off with sparse mod-`p` LU or denser coupled constraints. Second, an unlucky prime (`p ∣ det A`) looks singular mod `p` and triggers a retry with another prime. Third, genuinely singular systems (underdetermined or inconsistent, part two's other two outcomes) need rank-profile extraction mod `p` to separate the nonsingular block before lifting primal and kernel witnesses.

## Parallelizing loops that look sequential

Part two left two sequential bottlenecks untested: lexing (22% of the Uiua tokens) and `⍥` / scans with non-trivial state transitions.

**Synchronizing finite-state scans.** For a DFA with `|Q|` states, every byte is a transition function `Q → Q` paired with token-count increments, and composition is associative, so a prefix scan lexes in `O(log n)` depth. Naively, each merge costs `O(|Q|)`. In practice, composing short blocks collapses the image size `|{f(q) : q ∈ Q}|` (Mytkowicz, Musuvathi and Schulte 2014). On a 6-state lexer (whitespace, words, numbers, quoted strings, escapes, comments) over 5,217 characters in [experiment 18](../verification/18_parallel_recurrences.py), binary-tree monoid reduction matched sequential lexing exactly, and the mean number of distinct live states fell from **6** to **2.76** (4 chars), **2.23** (16 chars), **1.66** (64 chars; 100% of chunks `≤ 2`), and **1.00** (256 chars) — so speculative chunk lexing rarely needs more than 1–2 states. **Seam:** 800 characters with no quotes or newlines stayed stuck at **3** live states forever (outside, inside quote, inside comment), so parallel lexers must still track active images rather than assuming full synchronization.

**Nonlinear recurrences via parallel Newton scans (DEER).** What if a recurrence `hₜ = f(hₜ₋₁, xₜ)` is *nonlinear* (an ODE integrator, an IIR filter, a gated recurrent cell)? It looks strictly `O(T)` sequential. Lim, Zhu, Selfridge and Kasim (ICLR 2024) observe that viewing the whole trajectory `H = (h₁, …, hₜ)` as a fixed point `H = F(H)` and applying Newton's method turns each iteration into a **linear time-varying recurrence**:

```text
Δhₜ = Jₜ Δhₜ₋₁ + rₜ       where Jₜ = ∂f/∂h (hₜ₋₁, xₜ),  rₜ = f(hₜ₋₁, xₜ) − hₜ
```

And a linear time-varying recurrence is an associative prefix scan over affine maps `(A₂, b₂) ∘ (A₁, b₁) = (A₂ A₁, A₂ b₁ + b₂)` of parallel depth `log₂ T`! Because Tessera already plans to carry `∂` (Jacobians) and parallel `\` (scans), DEER composes two existing primitives to drop `O(T)` sequential depth to `O(k log T)`.

In [experiment 18](../verification/18_parallel_recurrences.py) at `T = 4,096`:

| Nonlinear recurrence (`T = 4,096`) | Newton sweeps | Parallel depth | Depth reduction | Max error vs sequential |
| --- | ---: | ---: | ---: | ---: |
| 1D gated GRU-like cell | 9 | 108 | **37.9×** | `5.41 × 10⁻¹⁶` |
| 2D damped nonlinear pendulum | 4 | 48 | **85.3×** | `6.50 × 10⁻¹²` |
| Chaotic logistic map (`r = 3.9`, `T = 200`) | diverged at 2 | — | failed | `∞` |

**Seam: positive Lyapunov exponents.** On the chaotic logistic map (`r = 3.9`), Jacobian products `∏ Jₜ` grow exponentially along the trajectory, blowing up undamped Newton in two sweeps. That is why Gonzalez, Warrington, Smith and Linderman (NeurIPS 2024, ELK) stabilize DEER with Levenberg–Marquardt trust-region damping mapped onto a parallel Kalman smoother, and why a compiler must treat DEER as a *guarded* plan — verified by residual `max |rₜ| < ε` after convergence (exact self-certification!) and falling back to damped chunks or sequential execution when unstable.

## Tighter `:Cost` bounds and prior-aware `:Which`

Two last upgrades close gaps in parts two and three.

**`ℓₚ`-norm cardinality bounds (`LpBound`) for `:Cost`.** Part two's AGM bound knows only table sizes (`ℓ₁` norms), so for an acyclic 2-path `R(x,y) ⋈ S(y,z)` it can only report `|R|·|S|`. Abo Khamis, Nakos, Olteanu and Suciu (PODS 2024; `LpBound`, SIGMOD 2025) combine Shannon entropy inequalities with the **`ℓₚ`-norms of degree sequences** (`‖d‖ₚ = (∑ dᵥᵖ)^(1/p)`, computed in a single monoid pass alongside `frequencies`) via the two-line inequality `h(X, Y) − (1 − 1/p) h(X) ≤ log ‖d_X‖ₚ`. For triangles this yields a continuous family `|Q₃| ≤ (‖d_out‖ₚ · ‖d_in‖ₚ)^(3p / (2(p+1)))` for every `p ∈ [1, 2]`, recovering AGM at `p = 1`, Cauchy–Schwarz at `p = 2`, and strictly tighter interior bounds on skewed graphs.

Across 3,000 random graphs in [experiment 19](../verification/19_lp_bounds_and_ec2.py), `LpBound` produced **0 underestimates** and tightened AGM sharply:

| Query and graph | Exact | `LpBound` | AGM | Tighter than AGM |
| --- | ---: | ---: | ---: | ---: |
| `20 × 20` grid: 2-path | 5,848 | **5,848** | 2,310,400 | **395.1×** |
| `20 × 20` grid: 4-cycle | 13,064 | **23,392** | 2,310,400 | **98.8×** |
| `20 × 20` triangulated mesh: triangle | 4,332 | **12,842** | 106,158 | **8.3×** |
| Skewed 500-node: 2-path | 23,769 | **24,671** | 1,089,936 | **44.2×** |
| Skewed 500-node: triangle | 2,376 | **21,554** | 33,733 | **1.6×** |
| Skewed 500-node: 4-cycle *(seam)* | 35,096 | 1,089,936 | 1,089,936 | 1.0× |
| Disjoint hubs: 2-path *(seam)* | 499 | 250,499 | 998,001 | 4.0× |

**Seams.** Both failure modes are instructive. On a skewed graph with a big hub, a star graph with the same degree sequence genuinely contains `½|E|²` directed 4-cycles (bouncing through the hub), so no degree-only bound can beat `Θ(|E|²)` there. And on anti-correlated joins (heavy hub in `R` at key `0`, heavy hub in `S` at key `999`), single-table norms cannot see that the hubs miss each other, overestimating exact size by ~500× while still remaining a valid upper bound.

**Adaptive submodularity (`EC²`) for prior-aware `:Which`.** Part three's guessing game solved Distinct Vectors offline with SAT, treating every candidate as equally likely, every question as equally costly, and every distinct row as needing separation. In practice, a language model supplies a non-uniform prior `P(h)` over candidate completions, questions vary widely in human effort (checking `[2 3 5 7]` vs inspecting a 20-element array), and multiple candidates collapse into the same **equivalence class** under the user's pinned observation (so separating two spellings that give the same pinned product wastes the user's time).

Equivalence Class Edge Cutting (`EC²`; Golovin, Krause and Ray 2010) draws a weighted graph with edges between every pair of hypotheses in *different* equivalence classes, weighted by `p(h₁) · p(h₂)`. Expected cut edge weight is **adaptively submodular** (Golovin and Krause 2011), so an online greedy policy maximizing `(expected cut weight) / (question cost)` needs no offline SAT and is provably within `O(log(1 / p_min))` of the Bayes-optimal decision tree.

In [experiment 19](../verification/19_lp_bounds_and_ec2.py):

- **Equivalence-class trap** (16 equivalent spellings of class 0 holding 90% probability vs 1 rival holding 10%): Optimal DP = `1.00`, **`EC² = 1.00`**, while naive Generalized Binary Search (which ignores equivalence classes) costs **`2.09`** by wasting queries splitting class 0 in half.
- **300 random LLM-prior + variable-cost instances** (12 candidates with Zipf prior, 4 pinned classes, 14 questions of cost 1–5):

| Questioning policy | Mean expected cost | Ratio to Bayes-optimal |
| --- | ---: | ---: |
| Exact Bayes-optimal DP (exponential) | 3.251 | 1.000× |
| **`EC²` (online greedy)** | **3.633** | **1.118×** (worst 1.66×) |
| Naive GBS (ignores pin classes) | 3.881 | 1.194× (worst 2.12×) |
| Uniform splitting (ignores prior and cost) | 8.069 | 2.482× |

**Seam.** `EC²` assumes the true intent lies inside the candidate pool and that the prior is roughly calibrated; a miscalibrated prior or an out-of-pool user intent still requires part three's "none of these" escape hatch.

## Smaller ideas worth testing next

None of these is verified yet:

- **Open hypergraphs (`e-hypergraphs`) as the canonical IR.** Tiurin, Barrett and Ghica (LICS 2025) formalize monoidal e-graphs as equivalence hypergraphs with Double-Pushout rewriting. Multi-output forks (`⟨most ∥ least⟩`), shared wires (`counts`, `mean`), and distinct hole identities (`t ← ?tieOrder` vs fresh `?`) are native hypergraph wiring rather than fragile AST conventions, giving all three views a single sharing-preserving substrate.
- **Parallel tree contraction for nested structures and self-hosting.** Aaron Hsu's Co-dfns represents ASTs as flat parent/depth arrays; Morihata, Matsuzaki, Hu and Takeichi (POPL 2009) generalize the third homomorphism theorem from lists to trees via one-hole contexts (zippers), giving `O(log n)` parallel tree contraction. That extends Tessera's array parallelism from flat vectors to JSON, ASTs, and day 12's nested rooms.
- **Residue number systems (RNS) for exact SIMD array arithmetic.** Pairwise coprime 31-bit moduli turn exact big-integer `∑`, `∏`, and `matmul` into carry-free parallel `u32`/`u64` lanes, deferring mixed-radix comparison only to the observation points identified in part two.

## Where the plain approach won

- **Day-7-like sparse networks:** plain sparse exact `ℚ` elimination beat dense Dixon `p`-adic lifting by 2.9× (`1.44 ms` vs `4.11 ms`), because minimal fill-in avoids expression swell.
- **One-off slice medians:** building a wavelet matrix costs 65 ms; plain slice+sort wins until ~28 queries on `n = 50,000`.
- **Non-power-of-two strided reshapes:** 336 of 500 random compositions failed CuTe admissibility and could not collapse to a single flat `(Shape, Stride)`.
- **Chaotic recurrences:** undamped DEER diverged in two sweeps on the logistic map; sequential evaluation wins when the Lyapunov exponent is positive.
- **Unquoted/unbroken text blocks:** DFA image collapse stalls at 3 live states across arbitrarily long runs without delimiters.
- **Hub-heavy 4-cycles and disjoint hubs:** `LpBound` falls back to AGM on skewed 4-cycles (matching the star-graph lower bound) and overestimates anti-correlated 2-paths by ~500×.

## Evidence

Six zero-dependency scripts in `../verification/`, runnable with either `python3` or `uv`:

| Script | Supports | Strength |
| --- | --- | --- |
| `14_observer_egraph.py` | diamond observer lattice; 8 local identities → 106 derived laws; pin isolation; error seam | sampled (8,040 pairs) + exact DAG/extraction checks |
| `15_layout_swizzle.py` | CuTe layout algebra; non-admissible seam; 6-pattern `𝔽₂` swizzle + permutation lower bound | exhaustive over 361 layouts, all 120 permutations, and cosets |
| `16_compressed_arrays.py` | reversible-monoid SLPs (`10⁵⁰` slice in `10¹⁰²` DAG); wavelet matrix crossover | sampled + exact verification + timings |
| `17_padic_solve.py` | Dixon `p`-adic lifting + dual certificate; Hilbert vs float64; sparse Day-7 seam | exact certified checks + timings |
| `18_parallel_recurrences.py` | DFA lexing image collapse; DEER parallel Newton scans; chaotic logistic seam | exact comparison vs sequential + depth counts |
| `19_lp_bounds_and_ec2.py` | `LpBound` vs AGM (3,000 graphs, 0 underestimates); `EC²` vs GBS, uniform, and exact DP | exhaustive per instance + 300-trial benchmark |

## Reading behind part five

- Singher and Itzhaky, [*Colored E-Graph: Equality Reasoning with Conditions*](https://arxiv.org/abs/2305.19203), 2023; Hou, Laddad and Hellerstein, [*Towards Relational Contextual Equality Saturation*](https://arxiv.org/abs/2507.11897), EGRAPHS / arXiv:2507.11897, 2025.
- Tiurin, Barrett and Ghica, [*Equivalence Hypergraphs: DPO Rewriting for Monoidal E-Graphs*](https://arxiv.org/abs/2406.15882), LICS 2025.
- Cecka, [*CuTe Layout Representation and Algebra*](https://arxiv.org/abs/2603.02298), arXiv:2603.02298, 2026; Carlisle, Shah, Stern and VanKoughnett, [*Categorical Foundations for CuTe Layouts*](https://arxiv.org/abs/2601.05972), arXiv:2601.05972, 2026.
- Ganardi, Jeż and Lohrey, [*Balancing Straight-Line Programs*](https://arxiv.org/abs/1902.03568), FOCS 2019 / J. ACM 2021.
- Claude, Navarro and Ordóñez, [*The Wavelet Matrix: An Efficient Wavelet Tree for Large Alphabets*](https://doi.org/10.1016/j.is.2014.06.002) ([arXiv:1405.1220](https://arxiv.org/abs/1405.1220)), Information Systems 47, 2015.
- Dixon, [*Exact Solution of Linear Equations Using p-adic Expansions*](https://doi.org/10.1007/BF01459082), Numerische Mathematik 40(1), 1982; Wang, [*A p-adic Algorithm for Univariate Partial Fractions*](https://doi.org/10.1145/800206.806398), SYMSAC 1981.
- Lim, Zhu, Selfridge and Kasim, [*Parallelizing Non-Linear Sequential Models over the Sequence Length*](https://arxiv.org/abs/2309.12252) (DEER), ICLR 2024; Gonzalez, Warrington, Smith and Linderman, [*Towards Scalable and Stable Parallelization of Nonlinear RNNs*](https://arxiv.org/abs/2407.19115) (ELK), NeurIPS 2024.
- Abo Khamis, Nakos, Olteanu and Suciu, [*Join Size Bounds Using ℓₚ-Norms on Degree Sequences*](https://arxiv.org/abs/2306.14075), PODS 2024; Zhang, Mayer, Abo Khamis, Nakos and Suciu, [*LpBound: Pessimistic Cardinality Estimation Using ℓₚ-Norms of Degree Sequences*](https://arxiv.org/abs/2502.05912), SIGMOD 2025.
- Golovin, Krause and Ray, [*Near-Optimal Bayesian Active Learning with Noisy Observations*](https://arxiv.org/abs/1010.3091) (EC²), NeurIPS 2010; Golovin and Krause, [*Adaptive Submodularity: Theory and Applications in Active Learning and Stochastic Optimization*](https://arxiv.org/abs/1003.3967), JAIR 42, 2011.
- Morihata, Matsuzaki, Hu and Takeichi, [*The Third Homomorphism Theorem on Trees: Downward & Upward Lead to Divide-and-Conquer*](https://doi.org/10.1145/1480881.1480905), POPL 2009; Hsu, *A Data Parallel Compiler Hosted on the GPU* (Co-dfns), PhD dissertation, Indiana University, 2019.
