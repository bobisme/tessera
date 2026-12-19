# Tessera

Tessera is an experimental **array programming language for humans and AI agents**. Write a calculation as a pipeline, inspect every intermediate value, or describe the result you want and ask Tessera to find a program that produces it.

The language has three goals:

- **Keep array programs short and readable.** Name a shared value when it helps. Use compact array notation when the pattern is clearer in symbols.
- **Make every step inspectable.** People and agents should be able to follow the same typed graph from source to result, see where a calculation can fail, and understand why an optimization applies.
- **Make verification cheap enough to use on every edit.** State guarantees alongside the program. Let Tessera find counterexamples, generate proofs and check that a faster implementation preserves behavior.

[Command guide](GUIDE.md) · [Types and shapes](TYPES.md) · [Agent and editor API](verification/session.md) · [Proofs](verification/README.md) · [Performance](performance/README.md) · [Language design](DESIGN.md) · [Early design notes](notes/brainstorm.md)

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

With a current stable Rust toolchain, run these commands from the repository root. The interpreter works without Lean.

The CPU is the default. [Optional GPU compilation](GPU.md) emits PTX for
NVIDIA GPUs without requiring the CUDA Toolkit.

```sh
printf '5 5 2 3 3 3 1 7\n' | cargo run -q -- run examples/day1.tes
# ⟨most: 30, least: 14⟩
```

Why `30`? The two most frequent numbers are `3` and `5`. Three numbers tie for the last spot: `2`, `1` and `7`. Since `2` appeared first, the product is `3 × 5 × 2`.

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

### Check a program

```sh
cargo run -q -- check examples/day1.tes --no-lean
```

Tessera infers `Int[] → ⟨most: Int, least: Int⟩` and reports what can still go wrong: the input needs at least three distinct keys, and each product must fit in a signed 64-bit integer. You can also [declare contracts, search for failures and compare an edit against a reference](GUIDE.md#check-a-program).

### Find a program from properties

Pick a value from the input with at most half the elements on either side. The [specification](examples/median.spec) gives no instructions for finding it:

```tessera
requires input nonempty
ensures result ∈ input
ensures count(input < result) ≤ length(input) ÷ 2
ensures count(input > result) ≤ length(input) ÷ 2
```

For `[0, 1]`, both answers work. The [interactive demo](examples/median.py) asks which you want, proposes a stricter bound and waits for approval.

```sh
cargo build --release
python examples/median.py
```

Choose `0` and Tessera generates `f(xs) ← xs → selectRank(1/2, lower)`. On `[8, 2, 6, 4]` it returns `4`. Choosing `1` gives the upper median, `6`. Lean proves the approved properties determine exactly one value on every nonempty input. The interpreter uses partitioning to find it. [Other fractional ranks and proof scope](GUIDE.md#synthesize-an-order-statistic)

### Generate a program from guarantees

The entire [smallest-three specification](examples/smallest-three.spec) is four lines:

```tessera
requires input length ≥ 3
ensures result length = 3
ensures result smallest-of input
ensures result nondecreasing
```

```sh
cargo run -q -- synth examples/smallest-three.spec --no-lean --source
```

Tessera preserves those declarations and generates the function:

```tessera
f(xs) ← xs → sort → take 3
```

The execution plan keeps only the three smallest values. With **Lean 4.36.0** available on `PATH` or via `TESSERA_LEAN`, you can certify the optimized program and run a sample:

```sh
cargo run -q -- synth examples/smallest-three.spec --certify --input examples/prefixes.txt
# Sample passed: ⟨result: [-2, -1, 0]⟩
```

Lean checks that the optimized graph succeeds and satisfies every declared promise for **all admitted inputs** in the list model. The sample is a separate execution.

### Resolve ambiguity, then optimize

What if you know you want a three-key shortlist, but haven't said which three? The [interactive demo](examples/program.py) starts from an [incomplete two-output report](examples/shortlist.spec). It needs Python 3 and Lean 4.36.0.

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
  mean ((xs - μ)²)

stats ← ⟨mean: mean ∥ variance: variance⟩
```

```sh
cargo run -q -- run examples/stats.tes examples/stats.txt
# ⟨mean: 3, variance: 2⟩
```

You can also [specify six statistics](examples/report.spec) and let Tessera write the program. The [report demo](examples/report.py) shares repeated calculations, reducing 16 operations to 10. Lean checks that the optimized graph returns the same ordered values or fails on the same inputs. For instance, an integer sum can overflow before division by the count.

```sh
cargo build --release
python examples/report.py
# Input: [1, 2, 3, 4, 5]
# count: 5, total: 15, product: 120, energy: 55, mean: 3.0, variance: 2.0
```

### Specify relationships between outputs

An [equation](examples/relations.spec) can refer to a field declared later. Tessera resolves the dependencies and returns the fields in the order you wrote them.

```tessera
requires input nonempty
ensures average = total ÷ count
ensures count = length input
ensures total = sum input
ensures energy = ∑i input[i]²
ensures spread = mean ((input - average)²)
```

You can also ask for the sum of squared differences over all ordered pairs. Tessera recognizes [this equation](examples/distance.spec) and computes it in **one linear pass**. Lean checks that it agrees with the quadratic loop, including overflow.

```sh
cargo run -q -- synth examples/distance.spec --certify --input examples/stats.txt
# Sample passed: ⟨distance: 100⟩
```

See the [supported equations](GUIDE.md#relate-report-fields) and [proof](verification/README.md#spike-36-verified-pair-distance).

### Discover a faster way to sum pairs

```tessera
dispersion(xs) ← ∑i,j ((xs[i] - xs[j])² + (xs[j] - xs[i])²²)
```

Tessera expands the polynomial and checks whether shifting every value by the same amount changes it. Here the shift cancels. Even for inputs near the integer limit, Tessera can work with small offsets and combine four power sums in linear time when its overflow checks permit. [Inspect the derived algorithm and its proof](verification/README.md#spike-38-centered-polynomial-sums)

### Compile a native report

The experimental native compiler uses `rustc` to build [mixed reports](examples/analyze.tes) for the local CPU:

```sh
cargo run -q -- build examples/analyze.tes -o target/analyze-report
target/analyze-report < examples/stats.txt
# ⟨count: 5, mean: 3, variance: 2, distance: 100, largest: [5, 4, 3]⟩
```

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
- [Performance experiments](performance/README.md) — indexed reductions, native compilation and [50 programs paired with Rust implementations](performance/frozen/README.md).
- [Language design](notes/brainstorm.md) and [ergonomics corpus](corpus/README.md) — the original questions and the tasks shaping the language.
