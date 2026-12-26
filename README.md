# Tessera

Tessera is an experimental **array programming language for AI agents**. Write a calculation as a pipeline, inspect the typed graph behind it, or describe the result you want and ask Tessera to find a program that produces it.

**How fast can the clearest version run?** A program that sorts an entire array and takes three elements can keep just three candidates. Tessera can show you why that works, which assumptions it needs and, for supported programs, a machine-checked proof.

**Today:** the Rust toolchain interprets array programs, compiles supported workloads for CPUs and NVIDIA GPUs, and offers synthesis and verification for selected parts of the language. The batched Transformer has an [offline CPU example](GPU.md#offline-cpu-training-on-tiny-shakespeare) for training, validation, generation and resume, and a [Python driver](examples/batched.py) for CUDA runs.

**Direction:** a general-purpose array language in which you can write that driver too, inspect its effects and reproduce failures in a simulated environment. [Modules, packages and unified specifications](#where-tessera-is-going) come first.

[Run an example](#run-it) · [All examples](examples/README.md) · [Current language features](#current-language-features) · [Command guide](GUIDE.md) · [Types](TYPES.md) · [Arrays](ARRAYS.md) · [Agent and editor API](verification/session.md) · [Proofs](verification/README.md) · [Performance](performance/README.md) · [Design](DESIGN.md) · [Website source](www/README.md)

## What Tessera looks like

Find the three most frequent numbers and multiply them. Do the same for the three least frequent numbers. Break ties by first appearance.

```tessera
solve(xs) ←
  counts ← frequencies xs
  ⟨ most:  counts → keysByCount(desc) → take 3 → product
    least: counts → keysByCount(asc)  → take 3 → product ⟩
```

Read each pipeline from left to right. `←` binds a name, `→` passes a value to the next operation, and `⟨…⟩` returns named fields. Both branches share one frequency table.

The [glyph version](examples/day1-glyph.tes) expresses the same graph in one line:

```tessera
solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻
```

Read this one from right to left. `⊕⧻` counts, `⍖` and `⍏` rank the keys, `↑3` takes three, and `∏` multiplies them.

### Run it

Run from the repository root with a current stable Rust toolchain. CPU execution needs neither Lean nor CUDA. [Optional NVIDIA GPU compilation](GPU.md) emits PTX without requiring the CUDA Toolkit.

```sh
printf '5 5 2 3 3 3 1 7\n' | cargo run -q -- run examples/day1.tes
# ⟨most: 30, least: 14⟩
```

Why `30`? The two most frequent numbers are `3` and `5`. Three numbers tie for the last spot: `2`, `1` and `7`. Since `2` appeared first, the product is `3 × 5 × 2`.

## Design goals

- **Keep programs short and readable.** Use names for shared work and glyphs where they make a pattern easier to see. Both examples above describe the same typed graph.
- **Make clear programs fast by default.** Aim to match or beat hand-optimized Rust on the same hardware. Use inferred types and mathematical structure to reduce work and allocation while preserving checked failures.
- **Measure performance reproducibly.** Compare against strong baselines on frozen and unseen inputs. Report losses alongside wins and separate single-core results from parallel speedups. In one [fresh trial](performance/discovery/README.md), specialized Rust won 38 of 48 cases.
- **Make execution inspectable.** Follow a result back to its inputs, see where it can fail and ask why the compiler chose a plan. The goal is to make the same evidence available in the terminal, editor and agent API.
- **Make verification affordable on every edit.** Find counterexamples, check guarantees and reuse proofs when their assumptions still hold. Keep a successful sample, an exhaustive bounded test and a general proof distinguishable.

## Current language features

Support varies by program and target. See the [capability matrix](notes/language/capability-matrix.md) and [seven workload gates](notes/language/programs.md#what-to-build-and-measure). Native CPU builds cover selected computations and [ordered applications](GUIDE.md#deploy-the-ordered-cpu-examples), including the [loopback HTTP worker](GUIDE.md#deploy-the-http-worker). [Durable workflows](notes/language/next.md#durable-execution) are planned.

### Packages and application code

- One `.tes` file per module, private definitions, inline `pub`, selective imports, aliases, explicit wildcards and re-exports. [Try a library and its consumer](examples/packages/README.md).
- `tessera.toml`, local and Git dependencies, explicit fetching, locked offline builds, editions and an [embedded standard library](stdlib/1/lib.tes).
- Public interface browsing, documentation examples, publication checks, API and wire-schema differences, migration checks and a primitive catalogue.
- [Nominal and opaque variants](TYPES.md#nominal-variants), exhaustive matches, records, tuples, sequences, lexical closures, specialization and pipeline captures.
- [Unicode text and bytes](TYPES.md#text-and-bytes), graphemes, UTF-8 errors, [bounded JSON](GUIDE.md#bounded-json) and [single-use streams](TYPES.md#single-use-streams).
- [Ordered iteration](GUIDE.md#traverse-and-update-state-in-order), folds, scans, short-circuit exits and checked progress limits.
- [`std.machine`](GUIDE.md#model-state-machines-with-stdmachine) folds and scans event histories with typed rejections, ignores and ordered command values.
- [Billing recovery simulation](GUIDE.md#simulate-billing-recovery) models lost replies, reconciliation and keyed retries with an independent in-memory ledger.

### Effects, tasks and simulation

- [Inferred effects](GUIDE.md#inspect-possible-effects), explicit grants, arguments, environment, standard streams, clocks, process outcomes and [Secret restrictions](TYPES.md#secret-types).
- Scoped file loans, ownership transfer, bounded reads, atomic replacement and cleanup on failure. Compare [whole-file](examples/std-word-count-cli.tes) and [streaming](examples/std-word-count-stream.tes) word count.
- Structured task scopes, bounded FIFO channels, cancellation, deadlines and [scoped TCP and HTTP](GUIDE.md#bind-scoped-tcp-and-http). The [HTTP example](examples/packages/http-service/src/service.tes) models queue saturation separately from the single-connection worker.
- Seeded Philox sampling, reproducible training windows, OS entropy and Ed25519 signing with opaque keys.
- [Virtual providers](notes/language/systems.md), deterministic task choices, timers, scripted faults, invariants, bounded exploration, restart and power loss. Try the [persistent store](examples/persistent-store.tes) and [replicated register](examples/replicated-register.tes). Packet delivery and partitions use a Rust simulation driver.

### Testing, observability and replay

- [Unit, table and property tests](GUIDE.md#run-native-tests), generators, shrinking, simulation cases, mutation checks, changed-line coverage and [CI proof gates](GUIDE.md#ci-evidence-and-proof-gates).
- [Built-in observability](notes/observability/README.md): source-linked events, bounded traces, loss counts, queries, history and device telemetry on supported paths.
- [Isolated replay](notes/observability/replay.md), first divergence, incident minimization and reviewed regression proposals. Scalar replay excludes task scopes; scheduler replay checks runnable choices and causal events separately.

### Functions and notation

- Left-to-right pipelines: `xs → sort → take 3 → product`.
- Right-to-left glyph notation for [compact frequency queries](examples/day1-glyph.tes).
- Named functions and indented local bindings with `←`.
- Implicit input for point-free definitions such as `mean ← sum ÷ length`.
- Three ways to call a unary helper: `mean xs`, `mean(xs)` and `xs → mean`.
- Shared results when the same helper receives the same graph input.
- [Generic helpers](TYPES.md#generic-helpers-and-local-values) specialized at their call sites.
- [Symbolic helper signatures](TYPES.md#symbolic-helper-signatures) bind shared value types, extents and nominal identities independently at each call.
- Named functions as arguments: `x → apply(square)` calls `apply(square, x)`.
- Multiple array parameters in a typed entry function, as in [matrix multiplication](examples/matmul.tes).
- Ordered, named results: `⟨mean: μ ∥ variance: v⟩`.
- Local records and field access such as `stats.rows`.
- Pairs with `pair(a, b)`, `.first` and `.second`.
- [Scalar control flow](TYPES.md#scalar-control-flow): lazy `if`, short-circuit Boolean operators and comparison chains, and strict `where`.
- [Typed options and results](TYPES.md#option-and-result), with scoped `?`, explicit error conversion and ordered `tryFold` in scalar programs.
- [Pure parallel maps and checked integer sums](GUIDE.md#run-pure-callbacks-in-parallel) in the CPU interpreter.
- Line comments with `#` and documentation comments with `##`, visible on editor hover.

### Numbers, types and shapes

- Exact integers of any size in `tessera run`, and 64-bit integers in executables, which stop with an error instead of wrapping.
- Inclusive integer ranges such as `Int[-12..12]`, and the sized types `I64` and `U8`.
- Finite double-precision `F64` and single-precision `F32` array programs.
- Decimal and scientific notation in real array expressions.
- Arithmetic with `+`, `-`, `×`, `÷`, ASCII `*` and `/`, and postfix `²`.
- Elementwise `abs`, `sign`, `sqrt` and `exp` on supported numeric types.
- Optional [type signatures](examples/typed.tes) with input and output checks.
- Inferred integer ranges, vector lengths and outstanding runtime checks.
- Vectors, matrices and higher-rank arrays: `Vec Int n`, `Matrix F64 m k`, `Array F32 [b,t,d]`.
- Fixed and symbolic dimensions in the same shape, as in [three-channel images](examples/channels.tes).
- Shared dimension names that require matching extents across inputs.
- Runtime dimension bindings with `--dims` and inference of a uniquely determined missing dimension.
- Wildcard output extents with `_` and shape-preserving inspection of empty arrays.

### Vector operations and statistics

- `sum`, `product` and `length`, including empty sum and product identities.
- Sorting, reversing and taking a checked prefix with `sort`, `reverse` and `take N`.
- Filtering positive integers with `positive`.
- Ordered frequency tables with `frequencies` and the `Counts` type.
- [Insertion-ordered maps and sets](TYPES.md#maps-sets-and-text-frequencies), including Unicode rune frequencies and explicit sorted JSON.
- Ascending and descending frequency rankings with first-appearance tie breaking.
- [Fractional rank selection](GUIDE.md#synthesize-an-order-statistic), including lower and upper medians.
- Prefix sums with `scanSum` and sums of fixed-width rows with `rowSum`.
- [Sliding sums and lagged differences](examples/trends.tes) with `windowSum` and `lagDiff`.
- Indexed sums over elements, such as `∑i x[i]²`.
- Sums over pairs, such as `∑i,j (x[i] - x[j])²`.
- [Mixed reports](examples/analyze.tes) combining filtering, statistics, indexed reductions and ranked vectors.

### Multidimensional arrays and linear algebra

- Scalar broadcasting and trailing-axis broadcasting with singleton dimensions and CPU shape checks.
- [Explicit element and row mapping](ARRAYS.md#map-elements-or-rows-explicitly) with `map` and `mapRows`.
- Axis reductions such as `image → sumAxis 2`.
- Flattening and reshaping in logical row-major order, with one inferred extent in `reshape [_,3]`.
- Transposing the last two axes or exchanging arbitrary axes with `swapAxes`.
- Matrix products with `@`, including [batched products](examples/batches.tes) with matching batch axes.
- One- and two-operand `einsum` with explicit output axes.
- Diagonals, [traces](examples/trace.tes) and axis permutations through index labels.
- [Batched query–key scores](examples/scores.tes) and multi-head projections through tensor contractions.

### Differentiation and machine learning

- Reverse-mode differentiation of scalar objectives with `grad(loss, w)`.
- Gradients with the same shape as the differentiated input.
- [Loss, gradient and updated weights](examples/gradient.tes) returned together.
- Inspection of forward values and derivatives in the same calculation.
- Softmax and layer normalization along a selected axis.
- [Scaled dot-product attention](examples/attention.tes) and [multi-head self-attention](examples/self-attention.tes).
- F32 embeddings, causal attention and cross-entropy in [character language models](examples/char-lm.tes).
- [Stacked decoder blocks](examples/stacked.tes) and [batched Transformer training graphs](examples/batched.tes).
- [CPU Shakespeare training](examples/shakespeare_train/main.rs) with grouped gradients, AdamW, rollback, checkpoint resume, validation and generation. The driver combines Rust and [Tessera](examples/shakespeare.tes).

### Contracts, synthesis and verification

- Input requirements with `requires` and successful-return guarantees with `ensures`.
- Typed signatures and contracts together on supported definitions, [cross-package checks](examples/packages/analysis/src/selection.tes), reachable-hole diagnostics and correlated hole filling.
- Predicates for length, sign, ordering, distinctness and membership.
- [Relationships between output fields](examples/specs/relations.tes), including references to fields declared later.
- Runtime contract checks and inference of additional guarantees with `suggest`.
- Bounded searches for failing inputs and [behavior changes between programs](GUIDE.md#find-a-behavior-change).
- [Specification completeness checks](GUIDE.md#does-a-contract-determine-the-answer) with examples of competing legal answers.
- Suggested repairs for ambiguous specifications and interactive refinement by example.
- Synthesis of selection pipelines, frequency rankings, order statistics and scalar reports.
- Joint synthesis of multiple outputs with shared calculations.
- [Reusable synthesis helpers](GUIDE.md#compose-reusable-helpers) and learning parameterized patterns from example programs.
- Lean certificates for supported contracts and graph transformations, with [proof reuse across edits](GUIDE.md#see-which-proofs-survive-an-edit).

### Compiler, runtime and developer tools

- `type`, `inspect` and `plan` for inferred facts, reference values and optimization decisions.
- Stable bounded selection in place of a full ranking when only a prefix is needed.
- Guarded linear-time rewrites of supported pairwise sums, with [integer safety diagnostics](GUIDE.md#inspect-integer-safety-on-an-input).
- [Sliding-window plans](GUIDE.md#derive-a-sliding-calculation) chosen using input length and magnitude.
- Native CPU compilation for supported reports and shape-polymorphic arrays.
- Linux CPU builds can emit a `--dependency-inventory` with selected runtime components, the ELF loader and direct shared libraries.
- Checked symbolic extents, ranked maps, shared forward computations, backing-storage accounting, opt-in buffer reuse and memory budgets for selected CPU kernels.
- Checked scalar and array C interfaces and typed host-array transfers on supported paths.
- [Optional NVIDIA backends](GPU.md#numerical-choices) with ordered PTX, tree reductions and cuBLAS matrix products.
- [Persistent GPU sessions](GPU.md#persistent-sessions) with SGD, AdamW, checkpoint restore and rollback on numerical failure.
- `fmt` for source formatting and `rename` for scope-aware renaming.
- `lsp` for editor diagnostics, hover, navigation and code actions.
- [JSON-RPC sessions](verification/session.md) for speculative edits, graph inspection, plan comparisons and proof-gated promotion.
- Source-linked pipeline, glyph and typed graph views with reviewed edits against exact source snapshots. See the [matched agent trials](performance/authoring/agent-trials/README.md).
- [`tessera context`](GUIDE.md#retrieve-source-linked-context) returns budgeted JSON pages for symbols, expression positions and static failures.

## What works today

### Inspect the calculation

Use `cargo run -q -- type examples/day1.tes` without any sample data. Tessera
reports that both selections need at least three distinct keys. The
[typed example](examples/typed.tes) also shows optional signatures, inferred
integer ranges and a helper that takes another function.

For [multidimensional arrays](ARRAYS.md), try `cargo run -q -- plan examples/matmul.tes`.
One compiled matrix product accepts different values of `m`, `k` and `n`.

```sh
printf '5 5 2 3 3 3 1 7\n' | cargo run -q -- inspect examples/day1-glyph.tes
```

`inspect` shows the reference calculation, including the type, shape and value of each step. Here are the two rankings from the trace. Both read `%1`, the same table:

```text
%2 = KeysByCount { descending: true } %1 : Int[5] = [3, 5, 2, 1, 7]
%5 = KeysByCount { descending: false } %1 : Int[5] = [2, 1, 7, 5, 3]
```

Reversing the first ranking would reverse the ties. `cargo run -q -- plan examples/day1.tes` shows how Tessera can retain just three keys in each direction while preserving first appearance.

Four distinct keys are enough to expose the mistake:

```sh
printf '2 3 5 7\n' | cargo run -q -- run examples/day1.tes
# ⟨most: 30, least: 30⟩
```

All four counts tie. Both rankings must start with `2, 3, 5`. Reversing one ranking would give `7 × 5 × 3 = 105`. This is the kind of counterexample a faster plan has to survive.

### Check a program

```sh
cargo run -q -- check examples/day1.tes --no-lean
```

Tessera infers `Int[] → ⟨most: Int, least: Int⟩` and reports what can still go wrong: the input needs at least three distinct keys, and in an executable each product must fit in 64 bits. You can also [declare contracts, search for failures and compare an edit against a reference](GUIDE.md#check-a-program).

### Find a program from properties

Pick a value from the input with at most half the elements on either side. The [specification](examples/specs/median.tes) gives no instructions for finding it:

```tessera
pub median(input)
  spec
    requires input nonempty
    ensures result ∈ input
    ensures count(input < result) ≤ length(input) ÷ 2
    ensures count(input > result) ≤ length(input) ÷ 2
  ← ?
```

For `[0, 1]`, both answers work. The [interactive demo](examples/median.py) asks which you want, proposes a stricter bound and waits for approval.

```sh
cargo build --release
python examples/median.py
```

Choose `0` and Tessera generates `f(xs) ← xs → selectRank(1/2, lower)`. On `[8, 2, 6, 4]` it returns `4`. Choosing `1` gives the upper median, `6`. Lean proves the approved properties determine exactly one value on every nonempty input. The interpreter uses partitioning to find it. [Other fractional ranks and proof scope](GUIDE.md#synthesize-an-order-statistic)

### Generate a program from guarantees

The [smallest-three specification](examples/specs/smallest-three.tes) leaves the implementation open with `← ?`:

```tessera
pub smallestThree(input)
  spec
    requires input length ≥ 3
    ensures result length = 3
    ensures result smallest-of input
    ensures result nondecreasing
  ← ?
```

```sh
cargo run -q -- synth examples/specs/smallest-three.tes --no-lean --source
```

Tessera preserves those declarations and generates the function:

```tessera
f(xs) ← xs → sort → take 3
```

The execution plan keeps only the three smallest values. With **Lean 4.36.0** available on `PATH` or via `TESSERA_LEAN`, you can certify the optimized program and run a sample:

```sh
cargo run -q -- synth examples/specs/smallest-three.tes --certify --input examples/prefixes.txt
# Sample passed: ⟨result: [-2, -1, 0]⟩
```

Lean checks that the optimized graph succeeds and satisfies every declared promise for **all admitted inputs** in the list model. The sample is a separate execution.

### Resolve ambiguity, then optimize

What if you know you want a three-key shortlist, but haven't said which three? The [interactive demo](examples/program.py) starts from an [incomplete two-output report](examples/specs/shortlist.tes). It needs Python 3 and Lean 4.36.0.

```sh
cargo build --release
python examples/program.py
```

```text
For [1, 2, 3, 4, 5, 6, 7, 1], what should shortlist contain?
  1. [1, 2, 3]
  2. [2, 3, 4]
```

Choose **1** for the most frequent keys. Tessera shows the proposed guarantees and waits for approval. It then synthesizes and certifies the report, discovers that the shortlist can reuse the seven-key ranking, proves the replacement equivalent, and runs it. Choose **2** for the least frequent keys and the two outputs need different rankings.

Agents can run the same [resumable workflow](verification/session.md#spike-33-resumable-programming) through `tessera serve` over JSON-RPC. Editors can use `tessera lsp` for diagnostics, hover, code actions and the same semantic requests. In [33 warm trials](verification/README.md#spike-33-resumable-programming), the three requests from question through verified optimization took **11.18 ms median**, excluding startup and human decision time.

### Compute statistics and compile reports

Functions can combine whole-array arithmetic with local bindings. This [population variance calculation](examples/stats.tes) subtracts the mean from every element, squares the differences and averages them:

```tessera
mean ← sum ÷ length

variance(xs) ←
  μ ← mean xs
  mean ((map(toF64, xs) - μ)²)

stats ← ⟨mean: mean ∥ variance: variance⟩
```

```sh
cargo run -q -- run examples/stats.tes examples/stats.txt
# ⟨mean: 3, variance: 2⟩
```

You can also [specify six statistics](examples/specs/report.tes) and let Tessera write the program. The [report demo](examples/report.py) shares repeated calculations, reducing 16 operations to 10. Lean checks that the optimized graph returns the same ordered values or fails on the same inputs. For instance, an integer sum can overflow before division by the count.

```sh
cargo build --release
python examples/report.py
# Input: [1, 2, 3, 4, 5]
# count: 5, total: 15, product: 120, energy: 55, mean: 3.0, variance: 2.0
```

### Specify relationships between outputs

An [equation](examples/specs/relations.tes) can refer to a field declared later. Tessera resolves the dependencies and returns the fields in the order you wrote them.

```tessera
requires input nonempty
ensures average = total ÷ count
ensures count = length input
ensures total = sum input
ensures energy = ∑i input[i]²
ensures spread = mean ((input - average)²)
```

You can also ask for the sum of squared differences over all ordered pairs. Tessera recognizes [this equation](examples/specs/distance.tes) and computes it in **one linear pass**. Lean checks that it agrees with the quadratic loop, including overflow.

```sh
cargo run -q -- synth examples/specs/distance.tes --certify --input examples/stats.txt
# Sample passed: ⟨distance: 100⟩
```

See the [supported equations](GUIDE.md#relate-report-fields) and [proof](verification/README.md#spike-36-verified-pair-distance).

### Discover a faster way to sum pairs

```tessera
dispersion(xs) ← ∑i,j ((xs[i] - xs[j])² + (xs[j] - xs[i])²²)
```

Tessera expands the polynomial and checks whether shifting every value by the same amount changes it. Here the shift cancels. Even for inputs near the integer limit, Tessera can work with small offsets and combine four power sums in linear time when its overflow checks permit. [Inspect the derived algorithm and its proof](verification/README.md#spike-38-centered-polynomial-sums)

### Compile a native report

On x86-64 GNU/Linux, `tessera build` compiles [mixed reports](examples/analyze.tes) with Cranelift, or with LLVM if you add `--release`, and needs no Rust toolchain. On other platforms it uses `rustc`. For the limits of native builds and how to go back to the Rust backend, see the [native CPU backend guide](notes/language/native-backend-guide.md).

```sh
cargo run -q -- build examples/analyze.tes -o target/analyze-report
target/analyze-report < examples/stats.txt
# ⟨count: 5, mean: 3, variance: 2, distance: 100, largest: [5, 4, 3]⟩
```

## Try packages and tests

Try the [two-package statistics example](examples/packages/README.md) with `tessera run examples/packages/analysis examples/stats.txt`. Local and Git packages support private helpers, selective imports and public re-exports. You can [check and fill a vector contract](examples/packages/README.md#check-and-fill-a-vector-contract) in a `.tes` file. The [module design](notes/language/modules.md) describes the broader typed array and verification work still in progress.

The toolchain embeds `std.array`, `std.math`, `std.stats`, `std.linalg`, `std.nn`, `std.text`, `std.bytes`, `std.collections`, `std.json` and `std.csv` for offline use. See [standard module imports and precision](examples/packages/README.md#toolchain-standard-modules), [attention with gradients](examples/std-attention.tes), the [Unicode word-count example](examples/std-word-count.tes), and [bounded JSON](GUIDE.md#bounded-json). Run `tessera prelude` to list the implicit edition 1 names.

Run native unit, table and property tests with `tessera test [PATH]`; use `--json` for structured results, `--list` for discovery only, or `--seed N` to select a property seed. [`tessera test FILE --examples CASES.json`](GUIDE.md#compare-with-given-examples) compares a function with given inputs and outputs, and runs its properties on variations of those inputs. See [native tests](notes/language/systems.md#native-tests) for exact assertions, checked-failure matching, and recording and replaying explicitly public property cases.

Use [`tessera test --ci PATH`](GUIDE.md#ci-evidence-and-proof-gates) for versioned CI evidence. With `--prove` or `--require-proof REPORT.json`, passing runtime tests cannot substitute for current proof evidence.

Use [`tessera test --coverage PATH`](GUIDE.md#test-coverage-and-changed-sites) for native test coverage, or `tessera coverage --diff main PATH --fail-under 90` to gate changed source lines.

Use `tessera random --help` for replayable, seed-driven sampling. The [numerical sampling interface](notes/language/systems.md#numerical-sampling-v1) shows how to derive typed keys, draw row-major integer and unit-float batches, and checkpoint reproducible window offsets.

Use [`std.crypto`](GUIDE.md#bind-secure-entropy) for OS-backed entropy and
Ed25519 signing with opaque keys.

## Where Tessera is going

The [next language design](notes/language/next.md) covers agent editing, symbolic types, data libraries, state machines and standalone durable applications. Specifications live in `.tes` definitions. See [the synthesis examples](examples/specs) for supported predicates. The following example also illustrates planned features.

```tessera
use stats (mean)

## Population standard deviation.
pub stddev(xs) : Vec F64 n → F64
  spec
    requires n > 0
    ensures result ≥ 0
  ←
    μ ← mean xs
    mean ((xs - μ)²) → sqrt
```

An unfinished definition can use `← ?`. The checker should show which callers depend on that promise. The guarantee above describes successful returns; it leaves open whether the calculation can overflow. It also admits a function that always returns zero. [Checking what a specification actually determines](DESIGN.md#what-does-the-contract-determine) matters as much as checking the implementation.

Three applications guide the next design decisions:

| Application | What the language needs |
|---|---|
| Word-count CLI | Unicode text, byte streams, recoverable errors and [inferred effects with runtime permissions](notes/language/execution.md#effects-and-authority). |
| Persistent store | [Deterministic simulation](notes/language/systems.md#deterministic-simulation) of failed writes and restarts. Turn a sufficiently complete [execution trace](notes/observability/replay.md) into a regression test without touching live files. |
| Shakespeare training driver | Reusable functions, structured parameters, explicit random streams and checkpoints. [Built-in observability](notes/observability/README.md) should explain a run without forcing every intermediate tensor into memory. |

The [language design index](notes/language/README.md) connects these proposals to [seven application reviews](notes/language/programs.md). Run the [workload gates](notes/language/programs.md#what-to-build-and-measure) to check the executable examples, expected diagnostics, cross-package proof, editor integration and CPU checkpoint resume. The implementation is still experimental.

## Scope and further reading

Tessera is a research prototype. The verified programming workflow covers supported integer-vector selections, frequency rankings, fractional ranks and [scalar reports](GUIDE.md#generate-a-scalar-report). The Lean proofs cover the graph model; the Rust interpreter, translation to Lean and native code generator are tested separately. A bounded search can expose a counterexample, and finding none leaves the question open.

- [Command guide](GUIDE.md) — syntax, contracts, helper learning, execution plans and proof reuse.
- [Session protocol](verification/session.md) — speculative revisions, example-guided refinement, runtime measurements and proof-gated promotion.
- [Verification experiments](verification/README.md) — theorem statements, proof boundaries, independent replay and timings.
- [Held-out discovery trials](performance/discovery/README.md) — optimized plans rose from 30/48 to 48/48 on replay. Specialized Rust won 38 of 48 cases on a fresh draw.
- [Agent programming pilot](performance/agents/README.md) — first attempts, tokens, certification and runtime for Rust, Tessera pipelines and synthesized programs.
- [Learning shift circuits](performance/agents/circuits.md) — discover cancellation across branches, reuse factors and compile the resulting plan.
- [Rolling state and the blind exam](performance/state/README.md) — learn which sums to combine, check the updates and measure transfer to six independently designed problems.
- [Finite-domain discovery](performance/domain/README.md) — compare rolling lookup tables, class histograms and polynomial moments on the same programs.
- [Automatic window planning](performance/domain/inference.md) — infer dense, strided and sparse alphabets directly from readings and measure when specialization pays off.
- [Learning window costs](performance/costs/README.md) — train a strategy selector on execution times and evaluate it on new lengths, widths and an unseen degree.
- [Discovering identities](performance/laws/README.md) — distinguish two answers to a spread specification, infer a formula from observations and prove it in Lean.
- [Structural transfer](performance/structure/README.md) — use scaling and symmetry to recover new coefficients, then compare with the same rule without training.
- [Composing learned laws](performance/composition/README.md) — swap two training libraries and measure how relevant experience changes discovery.
- [Choosing observations](performance/active/README.md) — distinguish competing formulas and challenge guesses that fit only two answers.
- [Learning common factors](performance/factors/README.md) — recover a shared polynomial from expanded identities and reuse it on mixed-degree problems.
- [Finding overlapping families](performance/groups/README.md) — discover which laws share a factor in a mixed library and measure the effect of two new examples.
- [Discovering gap penalties](performance/gaps/README.md) — infer changing rates from examples and check a sorted sweep in Lean.
- [Revising gap formulas](performance/gaps/refinement.md) — use counterexamples to find hidden rate changes without a supplied curvature or breakpoint bound.
- [Synthesizing from gap properties](performance/gaps/properties.md) — ask where valid answers differ most, then prove when the requirements force one answer.
- [Compiling relative array constraints](performance/bounds/README.md) — synthesize reusable earliest and latest schedules and prove their bounds for every input.
- [Performance experiments](performance/README.md) — indexed reductions, native compilation and [50 programs paired with Rust implementations](performance/frozen/README.md).
- [Early brainstorm](notes/brainstorm.md) and [ergonomics corpus](corpus/README.md) — the original questions and the tasks shaping the language.
