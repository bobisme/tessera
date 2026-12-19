# Discovering finite-domain rolling plans

**[Automatic inference](inference.md)** now accepts readings and a width alone. The original explicit-domain experiment follows.

On twelve fresh workload instances, the planner selected **nine lookup tables, one histogram and two moment plans**. Ten choices beat moments alone by over 5%. The six earlier [blind exam](../state/README.md) problems all retained their moment plans. This experiment varies the input alphabet and width; it reuses known polynomial families.

## Try it

```sh
cargo run -q --example domain
cargo run -q --example domain -- performance/state/b/3.tes -2 2 15
cargo run -q --example domain -- performance/state/b/3.tes -2 2 3 --run <<<'-1 0 1 2'
# [516, 516]
```

The [example](../../examples/domain.rs) accepts a standalone indexed program, inclusive lower and upper bounds, a fixed window width and optionally `--run`, `--lean` or `--rust`. In Rust, call `indexed::Program::domain_windows(lo, hi, width)`. The plan is reusable. This is an opt-in API; ordinary execution is unchanged.

For `∑i,j x[i]²*x[j]²` on −3…3, the planner discovers four distinct interaction profiles and assigns them weights `9, 4, 1, 0`. A width-23 window has a rolling index between 0 and 207. The kernel subtracts the departing weight, adds the incoming weight and reads the result from a 208-entry table.

## What the search knows

The [planner](../../src/indexed/finite.rs) accepts a single ordered pair sum over up to 32 consecutive integers, with widths 1–4,096. It evaluates every term of the original expression at every input pair with checked arithmetic. A conservative bound on the largest term times twice the squared width covers all ordered additions and update intermediates. Unsupported or unsafe domains return `None`. Outliers trigger ordered replay in the finite interpreter. Generated kernels return `None` on a failed guard; the caller must replay the source. Moment kernels have their own bound.

- **Histogram and nonlinear score.** For pair expression `f`, compute `H(a,b) = f(a,b) + f(b,a)`. Equal rows identify interchangeable readings. A histogram counts these classes. The maintained score is quadratic in the counts. Remove the old reading from the counts first, then subtract its interactions with the remaining readings and its diagonal. Add the incoming interactions and diagonal before incrementing its count.
- **Rolling lookup.** Try integer weights derived from normalized interaction rows, the diagonal, class indices and positional encodings. At each prefix length the search enumerates reachable sums of weights. Colliding prefixes must agree on the score and on the potential contribution of every next class. At the final length only the score matters. This rejects, for example, using the plain sum to determine squared spread. The search limits tables to 8,192 entries and has a budget of two million units, charging the number of classes per transition.
- **Selection.** Prefer a verified lookup when available. Otherwise prefer moments when their structural cost is at most six times the number of classes plus six, and use the histogram otherwise. This is a heuristic. All available choices can be inspected and compiled separately. A [degree-64 test](../../tests/finite.rs) exercises a case beyond the moment expansion limit.

The representation families and candidate generation rules are supplied by the compiler. The interaction classes, scalar weights, valid collisions, scores and chosen implementation are derived for each program.

## Evidence and limits

[Finite.lean](../../verification/Finite.lean) proves the score and scalar-index slide laws and preservation of equal scores and potentials under a common extension. The [export](../../src/indexed/finite/emit.rs) checks every pair in the actual input alphabet against the emitted class table. It also checks lookup results exhaustively when there are at most 512 possible input words and width is at most 16. The benchmark's large lookup tables rely on Rust's reachable-state check. A Lean pass there covers the domain profiles and general laws. Rust evaluation, code generation, bounds and the transition checker remain outside those proofs. Negative tests mutate the interaction and lookup tables.

## Frozen results

The [protocol](protocol.md), [generator](../../examples/domain_trial.rs) and [timing loop](runner.rs) were frozen at `ebda45a`. The [first draw](seed.txt) is the reported run. Every interpreter candidate, compiled candidate and Rust comparator matched every ordered reference output. All 18 domain exports passed Lean 4.36.0. [Raw sources, choices, planning costs and per-kernel times](results.tsv).

| Workloads | Distinct sources | Wins / ties / losses vs Rust | Median selected / Rust | Median selected / moments |
|---|---:|---:|---:|---:|
| Six replays | 6 | 1 / 0 / 5 | 1.486 | 1.000 |
| Twelve fresh instances | 5 | 8 / 1 / 3 | 0.898 | 0.579 |
| All | 11 | 9 / 1 / 8 | 0.957 | 0.700 |

Ratios are medians of individual time ratios; lower is better. No choice was more than 5% slower than the fastest measured generated alternative. The eighth-power spread illustrates the effect of alphabet size: three values used lookup, five used a histogram, and seven used moments. Fresh cases 4, 6 and 9 lost to Rust; case 10 tied. The cheaper of the two fresh eighth-power implementations on seven values was the handwritten moment loop.

**Planning matters.** The fresh median planning time was 175 µs. Case 4 spent 1.93 ms planning to save 2.78 µs per execution versus the generated moment kernel. Charging the whole planning cost against that saving takes about 695 calls to recover, before compilation. Warm times are useful for repeated work. They do not establish a one-shot speedup.

Reproduce on a checkout of `ebda45a` with a new output directory. This run used CPU 8, AMD Ryzen Threadripper 9970X, `rustc -O`, 11 rotating batches of 16 calls:

```sh
mise x lean@4.36.0 -- taskset -c 8 cargo run --locked --release \
  --example domain_trial -- target/domain-replay 18171639155634451111
```
