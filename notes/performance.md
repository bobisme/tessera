# How fast could compiled Tessera be?

*Design notes, December 2026. The prefix planner described below runs in the Rust interpreter. Native compilation, the proposed experiments, and the performance targets are future work.*

The goal: **let a programmer write the clearest version of a computation and get close to the performance of an expert who spent an afternoon tuning it in Rust.** On some workloads, a short Tessera program ought to beat straightforward release-mode Rust. The interesting question is how often we can get there with optimizations that also work on programs we've never seen.

## What to learn from BQN

An interpreted array language can win a benchmark because the interpreter dispatches once for a whole array. Most of the time goes into a specialized native kernel. The kernel gets to see the representation, size, and sometimes distribution of the input. It can use that information to choose an algorithm.

Take counting distinct integers. A reasonable Rust implementation inserts each value into a hash set and returns its size. If the array runtime already knows the values fit in an unsigned byte, it can mark a 256-bit set and count the set bits. The whole set occupies 32 bytes. If the caller wants the distinct values in first-seen order, we need to emit each value when its bit changes. Same data, different question, different kernel.

That's an illustrative implementation choice. For any particular CBQN result, inspect the actual primitive, input representation, and Rust baseline before drawing conclusions. A range discovery pass, conversion, or allocation paid by only one side can decide the race.

Rust can implement the same algorithm. Tessera's opportunity is to choose it automatically, including when the operation is spread across several user-defined functions.

## A foothold we already have

[Day 1](../examples/day1.tes) computes two products from the same frequency table:

```tessera
solve(xs) ←
  counts ← frequencies(xs)
  ⟨ most:  counts → keysByCount(desc) → take(3) → product
    least: counts → keysByCount(asc)  → take(3) → product ⟩
```

Run `cargo run -q -- plan examples/day1.tes`. The [planner](../src/plan.rs) selects a bounded stable prefix for both rankings. Each ranking has a single consumer; the counts themselves are shared. The current implementation scans rows from the right and inserts before ties. It keeps at most `k` rows and leaves strict `take` in place to report a short input.

For `d` distinct keys, each ranking goes from a full comparison sort to at most `O(dk)` work and `O(k)` selection storage. At `k = 3` that's linear work. Counting still has to read all `n` inputs and store the counts. If `d` is tiny next to `n`, even a spectacular ranking speedup may barely move the end-to-end time.

Three questions worth measuring:

1. The planner caps insertion-based selection at 16. Where does it actually lose to a heap, partition, or full sort as `d`, `k`, and the tie distribution change?
2. Would maintaining both prefixes in one traversal save time, or would the extra live state and branches make it slower?
3. When keys occupy a small range, would dense counts plus a list of first-seen keys beat the current counting path? Include the cost of discovering the range and clearing the table.

Keep `[2 3 5 7]` as a regression case. Both products must be 30. Reversing one ranking to obtain the other gives 105. The [Lean theorem](../verification/StableTop.lean) concerns a list model; matching the graph and executing the Rust implementation remain separate responsibilities.

## Keep meaning available until we've chosen the algorithm

Once `sort` has become loops, loads, and branches, it's expensive to rediscover that the caller only needed three elements. Keep the operation recognizable through planning.

| Stage | Decision |
| --- | --- |
| Typed graph | What does the program mean? Which values, failures, and effects can the caller observe? |
| Analysis | What do we know about shapes, ranges, ordering, use counts, and operation laws? |
| Logical plan | Can we skip work, share it, or substitute a different algorithm? |
| Physical plan | Which layout, traversal, buffers, and degree of parallelism fit this input and machine? |
| Lowering | Call a tuned primitive or generate a specialized loop. Let the native backend handle instruction selection and registers. |

Every operation needs a reference implementation. A planner that runs out of time or lacks a fact can always use it. A cheap runtime guard can select a faster path when a static proof is unavailable. Charge the guard to the plan.

### Fuse across functions, preserve sharing

In [the statistics example](../examples/stats.tes), the output mean is also used by variance. Compute it once. Then read the input again, subtract the mean, square each difference, and accumulate. The centered and squared vectors need never reach memory.

This is a good first native kernel. It crosses a helper boundary, shares a scalar, and has an obvious hand-written Rust counterpart. A useful first result would be **two input traversals and zero vector-sized temporaries**. Inspecting the program should still let us see the intermediate vectors through reference execution.

Resist the temptation to save another pass by using `E[x²] - E[x]²`. It can lose nearly all precision for tightly clustered values with a large offset. Even fusion alone can change which error surfaces first when two stages can fail. Specify that behavior before generating a loop.

### Let the consumer decide how much to compute

| Expression (some syntax illustrative) | Candidate plan | Condition to check |
| --- | --- | --- |
| `sort → length` | Read the length | Sorting can't expose a required failure or effect |
| `positive → take k` | Stop at the kth positive value | Preserve strict failure if too few exist |
| `unique → length` | Count distinct values | Preserve the language's equality rules |
| `sort → take k → sum` | Select without fully ordering the prefix | Reordering the sum preserves values and errors |
| `groupBy key → map sum` | Accumulate directly per key | Preserve group order and per-group arithmetic |

Checked arithmetic makes the fourth row subtle. In signed 64-bit arithmetic, summing `[MAX, 1, -1]` left to right overflows; summing `[-1, 1, MAX]` succeeds. Knowing the selected multiset is identical doesn't settle the question.

This is the practical payoff of the [observer experiments](brainstorm.md#observers-are-quotients): work backward from what a consumer can distinguish. Include contracts, other consumers, and observable errors in that analysis.

### Make representation a planning decision

A hundred million integers occupy 800 MB at 64 bits each and 100 MB at eight bits each. If the input is already narrow and the computation is bandwidth-bound, keeping it narrow can matter more than saving a few instructions. Widen for arithmetic where necessary. Measure packing costs if we have to convert first.

The same reasoning applies to arrays of records. A particle simulation might read positions and velocities in every frame but touch colors only when rendering. Separate columns can avoid fetching unrelated fields. A blocked layout may work better when several fields are consumed together. Account for conversions at library and foreign-function boundaries.

The language design matters here. Exposing a stable address, byte layout, or mutable alias for every value would constrain all these choices. Give programmers explicit ways to request a concrete representation where they need one. Elsewhere, preserve the freedom to reuse a dead buffer, keep a compressed value compressed, or change layouts.

The [held-out slice-index trial](../performance/representation.md) measures that tradeoff for an immutable wavelet matrix. It charges range discovery, packing and construction and shows where the build loses to direct Rust, even when resident queries are cheap.

### Use laws to unlock parallel work

An associative combine operation permits a tree reduction that preserves leaf order. Commutativity permits further reordering. An identity handles empty partitions. An efficient inverse can make a rolling aggregate cheap to update. These are useful even for user-defined operations if the compiler can see the implementation and establish the relevant laws.

The laws must hold for the actual arithmetic and failure model. Ordinary floating-point addition isn't associative. A strict reduction can still vectorize independent work around the accumulator. If users opt into a relaxed numerical contract, show exactly which extra transformations become legal.

Start with CPU kernels. Measure SIMD, thread startup, cache traffic, and scaling separately. Try GPU lowering when a workload has enough parallel work and data stays resident long enough to repay transfers and launches.

### Reuse work across executions

A dashboard displaying the top 100 customers by revenue might receive one new transaction at a time. Maintaining per-customer totals and an ordered index could turn a full recomputation into one aggregate update and one index change. The cost is retained state, plus rules for corrections, deletions, ties, and invalidation.

Compare against a hand-maintained incremental implementation as well as full recomputation. Measure initial construction, memory, update latency, and the edit rate at which maintenance pays for itself. This is a separate experiment from making a single execution fast.

## How to find out if it works

Start with three programs. Each isolates a different compiler decision.

| Program | Vary | What would convince us |
| --- | --- | --- |
| Mean and variance | Length, large offsets, empty inputs, helper boundaries | Shared mean, no vector temporaries, throughput close to a hand-fused loop |
| Day 1 | Input size, distinct keys, skew, ties, cutoff | Correct stable results and a measured crossover between ranking plans |
| Distinct count | Key width, range, density, repetition | Automatic choice between dense and sparse storage pays for its own guards |

Then try moving averages, record filtering, group-by aggregation, matrix transpose, graph reachability, and a parser. Include irregular workloads so we learn where a general-purpose Tessera program pays for its abstractions. Reserve unseen compositions of helpers and operations for the final evaluation.

For each workload:

1. **Match semantics.** Compare outputs and failures against the reference on generated and adversarial inputs. Align overflow, floating-point, ordering, and tie policies across implementations. Rust release defaults deserve particular attention.
2. **Use two Rust baselines.** One clear idiomatic implementation and one using the best known algorithm and layout. Include CBQN where the task has a natural BQN expression. Record versions, compiler flags, CPU features, and thread counts.
3. **Separate the costs.** Report compilation, cold process startup, warm in-memory execution, and end-to-end time including parsing. Also time any conversions, guards, or data transfers required by a plan. `inspect` materializes and formats values, so use a dedicated reference harness for timing.
4. **Explain the result.** Report repeated measurements and spread, peak live memory, allocations, and elements per second. Use hardware counters and generated code to investigate surprises. Disable one optimization at a time to see what earned the speedup.
5. **Publish the losses.** Find the smallest input where parallelism helps, the sparsity where dense storage hurts, and the point where fusion increases register pressure enough to lose. These thresholds are inputs to the planner.

## What I would build first

Keep the interpreter as an oracle. Add a small native path for the statistics example, then make it work when the helper names, grouping, and output fields change. Extend `plan` to explain the chosen traversals, eliminated buffers, assumptions, and rejected alternatives. Distinguish measured costs from estimates.

Give ordinary builds a bounded planning budget. Expensive plan search and machine-specific tuning can be opt-in once there are competing plans worth timing. Keep proof checking and compilation costs visible alongside runtime.

The strongest early demonstration would be a user extracting a helper for readability, adding a second output, and seeing Tessera preserve the shared computation while still generating the loop they would have written by hand.
