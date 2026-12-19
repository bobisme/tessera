# Tessera (᛭) — an array language for humans and language models

*Design notes, December 2026. The syntax is illustrative. No compiler or benchmark results for Tessera exist yet.*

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

Keep the computational core pure. Read files, sample randomness, and display results at explicit boundaries. This makes it safe to share, reorder, replay, or partially evaluate pure subgraphs. Preserve source locations, comments, and user-chosen names separately from the optimized graph so switching views doesn't erase intent.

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
| 7 | Sparse elimination, two right-hand sides | The same closure over ℚ, and a certificate | *One elimination*, *Check results* |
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

A function may have no inverse. It always has an inverse image, and inverse images preserve union, intersection and complement. So a *set* of outputs can be pushed backward through any pipeline. Four features in part one are this one operation.

1. **Demand.** Which input cells does this output need? `↑3` after a ranking needs three positions, which is what licenses bounded selection on day 1.
2. **Preconditions.** `requires k ≥ 3` is the preimage of "defined" under `↑3`. Pulled back through `⍖` and `⊕⧻` it becomes "at least three distinct values", the `Pending` line in the typed-hole display.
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

Day 5's frontier and part one's `∂` are the same operator, applied to different kinds of change.

A change to a set is a set of additions. If `press` preserves unions, the change in `press S` caused by adding `Δ` is `press Δ`. So the loop that expands only new displays is the derivative of the loop that expands everything. Datafun derives semi-naive evaluation for a higher-order language this way.

```tessera
reach  ← μ (S ↦ S ∪ press S) {0}
∂reach : Δ ↦ press Δ ∖ S          # derived, because press preserves ∪
```

On the real input the derived loop presses 79,407 buttons where the naive loop presses 513,333, reaches the same fixed point, and matches the reference.

The rule comes from the algebra of the step, so derive it; do not pattern-match on "frontier". If the step combines *pairs* drawn from `S`, the derivative is `step(Δ, S) ∪ step(S, Δ)`. Using the linear rule there computes 354 of the 385 elements in the closure of `{6, 10, 15}` under addition up to 400.

Give each type a notion of change (numbers under `+`, sets under `∪`, maps pointwise, arrays as sparse updates) and each primitive a derivative. The chain rule does the rest. The same machinery then serves three places:

- the frontier in any `μ`, including day 6's distances;
- the editor: change one input cell and recompute only the previews that depend on it;
- automatic differentiation, the case where a change is a tangent vector.

**Seam.** Sets under `∪` cannot express deletion. Retractions need a group, such as multisets with negative counts, which is how DBSP and differential dataflow handle them. Non-monotone steps need that version.

## One elimination

`μ` should name its algebra. A semiring `(⊕, ⊗)` supplies the order (`a ≤ b` when `b = a ⊕ c` for some `c`), the bottom element, and the laws a planner needs. Write the inner product the way APL does, `f.g`:

```tessera
relax     ← G ↧.+ ·                 # one round of day 6: min over neighbors of (weight + distance)
distance  ← (G ↧.+)* d₀             # least solution of d = d₀ ↧ (G ↧.+ d)
reachable ← (G ∨.∧)* s₀
```

The least solution of `x = b ⊕ (A ⊗ x)` is `A* ⊗ b`, where `A* = I ⊕ A ⊕ A² ⊕ …`. One elimination routine computes `A*` over any semiring with a `*` on scalars. It is Floyd–Warshall over (min, +), Warshall over (∨, ∧), Kleene's construction over regular expressions, and Gauss–Jordan over a field, where `a* = 1/(1 − a)`. Carré (1971), Lehmann (1977) and Tarjan (1981) each made this observation; Dolan's version fits on a page. One short routine, parameterized by the semiring, matched Bellman–Ford and graph search on 600 random graphs, exhaustive widest-path search on 200, and Gauss–Jordan on 15,131 rational systems. It finds the center of day 6's example and day 7's example answer `(10185, 13797)`, with one `A*` reused for both coordinates. The free variable `H` shows up as the vanished pivot `1/(1 − 1)`.

This is a candidate answer to milestone 4. Days 5, 6 and 7 share `μ` and `*`, and the semiring states the invariant that differs. GraphBLAS already ships the inner product as a sparse matrix-vector multiply over a chosen semiring, with a mask for the frontier.

**The laws choose the algorithm.**

| Laws of `(⊕, ⊗)` | Plan |
| --- | --- |
| stable: `1 ⊕ a ⊕ … ⊕ aᵖ` stops growing | iterate; guaranteed to converge. Use a frontier when `⊕` is idempotent. |
| …`⊕` selective, `⊗` monotone and order-preserving | Dijkstra's order: settle each vertex once |
| a closed semiring | elimination; nested dissection when the graph has small separators |
| a field | elimination after matching equations to variables |
| not stable, such as counting paths with `(+, ×)` around a cycle | no fixed point is reached: report it instead of looping |

The first row is the convergence semantics part one asks for. Datalog° proves that naive iteration converges for every program exactly when the semiring is stable.

**Seam: fields need something a semiring lacks.** 18.2% of the solvable random rational systems (3,363 of 18,494) hit a zero pivot. `[[0, 3], [−3, 2]]` is one: its first pivot is zero. A row exchange is a matching between equations and variables. Modelica compilers compute that matching before any arithmetic (Dulmage–Mendelsohn decomposition, block triangular form). The same matching yields day 7's diagnostics structurally: which variables are determined, which are free, which equations are redundant.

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
- A semiring closure cannot pivot. It fails on 18% of solvable rational systems.
- An exactly rounded sum costs 4× a compensated loop and about 280× a SIMD pairwise sum in this setup.
- Mined laws: 8 of 397 candidates were false, and 38 of 145 have no explanation yet.
- Glyphs lose to plain English names on token count with every tokenizer tried.
- Symmetry-reduced testing is unsound for a plan with a stronger type than its specification.

## What this suggests for the milestones

1. **Day 1.** Add `[2 3 5 7]` to the tie tests. Run the selection plan on all 142,418 equality patterns and print the verdict with its assumption.
2. **Make mistakes visible.** Add a named view beside the glyphs, with the formatter round-trip as its test. Count tokens for each view with real tokenizers before building graph edits.
3. **Day 3.** Implement both variable orders and a planner rule on `⧻ trees`. Test against N²(N² − 1)/12. Expect the pair plan to win on the real input.
4. **Days 5–7.** One `μ` with a declared semiring. Derive the frontier with `∂`. Match equations to variables before eliminating over ℚ. Emit and check a certificate for day 7.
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
