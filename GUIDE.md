# Tessera command guide

To write a program, start with [WRITING.md](WRITING.md): one short page with the
syntax, the library by task and the common errors. This guide is the reference.

[Language overview](README.md) · [Run and inspect](#run-and-inspect) · [Functions](#functions-and-shared-values) · [Glyphs](#two-ways-to-write-day-1) · [Synthesis](#generate-a-program-from-a-contract) · [Checking](#check-a-program) · [Optimization](#inspect-an-optimization) · [Session API](verification/session.md)

Run these commands from the repository root with a current stable Rust toolchain. Ordinary execution needs only Rust and Cargo. For proof checks, install Lean 4.36.0 and make `lean` available on `PATH` or set `TESSERA_LEAN` to its executable.

```sh
cargo run -- run examples/day1.tes examples/day1.txt
# ⟨most: 186276, least: 193050⟩
cargo run -- inspect examples/day1.tes examples/day1.txt
cargo test
```

`cargo nextest run` runs the same tests faster, because it runs test files in
parallel. It takes the same filters, such as `--lib` or `--test cli`. It skips
documentation tests; run those with `cargo test --doc`.

Add `--json` to `run`, `inspect` or `build` to receive a JSON failure object
on the last stderr line, with a nonzero exit status. Successful output keeps its usual
format. Use `class` for decisions and `message` for display. The object can
include an `operation`, `target`, `counts` (`unit`, `observed`, `permitted`), and source
spans. `declaration` points to the failed clause or operation; `call` points
to the inlined helper invocation when available. Spans use one-based `line`
and zero-based half-open UTF-8 byte columns (`start`, `end`).
Standalone binaries emitted by `build` retain their current diagnostics.

## Narrow values and inspect refinement obligations

Import `std.refine` to validate a port or require a sequence with a first
item. `port(n)` returns `Ok(PortNumber)` for `1..65535` and
`Err("port out of range")` otherwise. `PortNumber` is an alias for the
checked integer range, so callers can use it directly in signatures.

`nonEmpty(items)` returns `Some(NonEmpty[a])` or `None`.
`cons(first, rest)` constructs the same opaque type from an explicit first item.
Use `first` to recover the item without another check. `rest` returns an
ordinary `Seq a`: the tail of a singleton is empty. If a caller needs a
nonempty tail, it must narrow again. Similarly, `port + 1` returns `Int`;
validate the result before passing it to another `PortNumber` parameter.

```sh
printf '%s\n' '[65535,[8]]' | tessera run tests/fixtures/refinements/main.tes
tessera obligations tests/fixtures/refinements/main.tes
tessera obligations tests/fixtures/refinements/runtime.tes
tessera type tests/fixtures/refinements/changed_port.tes
```

`obligations PATH [--only NAME]` type-checks the scalar entry and emits JSON
without reading application input. It reports three statuses:

| Status | Meaning |
|---|---|
| `proved` | A literal, declared interval, or supported branch comparison establishes the predicate at this operation. |
| `runtime_checked` | The operation performs the check on the execution path; the report makes no claim it will succeed. |
| `unresolved` | A previously available fact about an input does not justify the same fact about the result. A fresh check is needed if a later use requires it. |

Each row includes the predicate, operation and reason, with source `site`,
inlined `call` and contributing `guards` when available. The report covers
explicit `toInt[lo..hi]` conversions, sequence indexing at zero, and selected
arithmetic, slice and filter operations that can lose a fact. For example,
the port factory's range guard proves the conversion safe on its successful
branch; inspecting an unchecked input followed by `toInt[1..65535]` reports
a runtime check. Evidence is local to the typed value and branch. A report
does not change typing, skip checks, certify arbitrary predicates or imply
termination. An invalid typed use still fails with the usual diagnostic.

## Look up a primitive

```sh
tessera primitives keysByCount
tessera primitives '∏' --json
tessera plan examples/day1.tes --primitives
```

`tessera primitives --json` lists the edition's implemented core operations.
Each entry gives argument order, arity, glyphs, signature, result shape,
tie and empty-input rules, effects, checked failures, laws, target eligibility
and simulation behavior. For example, `keysByCount` preserves first occurrence
on ties. A glyph query returns its named operation. `einsum` has separate
entries for one and two operands.

`plan --primitives` returns JSON in graph slot order. It shows lowered
operations, so a matrix contraction can appear as `matmul`. Arguments and
literals have a null primitive. Constructors eliminated during lowering have
no runtime slot. The `targets` list describes possible backends; a particular
program must also pass the backend's type, shape and whole-graph checks.
`simulation: "pure"` means the operation needs no host model. Reserved
prelude names such as `map` have no entry until implemented.

The [ergonomics corpus](corpus/README.md) lists 24 tasks and the edge cases driving the next additions.

The [frozen performance corpus](performance/frozen/README.md) pairs 50 short
programs with Rust implementations. Its experimental pipeline stages include
`windowSum`, `lagDiff`, `scanSum`, `rowSum`, `sign` and `abs`.

For persistent sessions, use `tessera serve` for JSON-RPC agents or `tessera lsp` for editors. Both support graph inspection, speculative edits, execution and certification over stdio. [Protocol guide](verification/session.md) · [Example client](examples/session.py)

Try the [end-to-end programming demo](verification/session.md#spike-33-resumable-programming): run `cargo build --release` and `python examples/program.py`. Decide which keys belong on a shortlist and review the new promises. Tessera synthesizes a report, certifies it with Lean, searches for a cheaper equivalent and runs the result.

To [refine an ambiguous specification by example](verification/session.md#spike-32-refine-a-specification-by-example), run `cargo build --release` and `python examples/refine.py`. Choose an output for `[0, 1, 2]`, review the proposed guarantees, then decide whether to certify the program.

Try the experimental [indexed reductions](performance/indexed.md): `cargo run -- plan examples/moments.tes` shows how three functions share one summary. `run` uses the guarded plan; `inspect` evaluates the original sums.

To try [native compilation of a mixed report](performance/composite.md), choose a fresh output path. On x86-64 GNU/Linux, `build` compiles with Cranelift and needs no other tools.

```sh
cargo run -- build examples/analyze.tes -o target/analyze-report
target/analyze-report < examples/stats.txt
# ⟨count: 5, mean: 3, variance: 2, distance: 100, largest: [5, 4, 3]⟩
```

Pass `--json` to `tessera run` or to a generated CPU executable to get a
single failure object on stderr and a nonzero exit. For example:

```sh
cargo run -- build examples/trace.tes -o target/trace
printf '1 2\n' | target/trace --dims n=2 --json
```

For checked failures the object includes `class`, `operation` and `message`,
plus `counts`, `declaration`, `call` and `related` where available. Counts include a
`unit`, `observed` and `permitted` value. Source spans use one-based lines
and zero-based, half-open UTF-8 byte columns. A successful run retains its
usual output format. CUDA executables do not use this failure protocol.

On a terminal, Tessera uses aligned fields, colored headings and text glyphs. Set `NO_COLOR=1` for the same layout without color, or `TERM=dumb` for plain output. Pipes and redirected streams stay plain. `plan --lean`, `suggest --header` and `synth --source` always emit undecorated source.

## Generate a program from a contract

Start with [four clauses and an implementation hole](examples/specs/smallest-three.tes):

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
cargo run -- synth examples/specs/smallest-three.tes --input examples/prefixes.txt
```

Tessera finds `f(xs) ← xs → sort → take 3`, checks that the declarations hold and selects bounded smallest-three execution. The sample returns `[-2, -1, 0]`. Lean 4.36.0 checks the universal selection contract and the prefix optimization. Use `--no-lean` to skip those steps. The sample is optional and plays no role in choosing the program.

To save and run the complete program, including its original contract:

```sh
cargo run -q -- synth examples/specs/smallest-three.tes --source > generated.tes
cargo run -q -- run generated.tes examples/prefixes.txt
```

`synth -` reads `.tes` source from stdin. Use `--only NAME` to choose a hole. `--source` writes only after all requested checks succeed. Use a fresh output path because shell redirection truncates an existing file before Tessera starts. For a self-contained expression, `--write` fills the selected hole in place after validating the edit.

The [search](verification/README.md#spike-11-program-synthesis) requires a complete `Int[] → Int[]` specification. It tries pipelines up to four stages using `sort`, `reverse` and `take` with a declared length. Positive selection adds `positive` and allows a fifth stage. It preserves all clauses and rejects candidates with unresolved runtime conditions. For ambiguous headers, try `spec --repair` to review alternatives.

Scalar formulas such as `mean-of` and `sum-of` also work with a typed signature. A result declared as `F64` or `Int` is returned as that value; one declared as `⟨result: F64⟩` stays a record.

To inspect the evidence for a declaration and its body separately:

```sh
cargo run -q -- spec examples/sort.tes --json
cargo run -q -- spec examples/specs/shortlist.tes --json --field extended
```

`spec FILE.tes|- --json` reports the input domain, existence of a legal
result, determination, and implementation obligations. Use `--only NAME`
to select a definition, `--field NAME` to ask about one field, or
`--select EXPR` to ask about a field or a checked reduction of a vector
field (`length`, `sum`, or `product`). Existence still covers the full
result. A JSON report exits with status 0 when it exhibits an admitted
input and establishes both existence and determination across the domain;
read `implementation` separately. The text command and `--repair` retain
their original behavior.

With `--input FILE` (or `--input -` for stdin), the determination question
applies to one admitted input. The input is a whitespace-separated integer
vector. A concrete query exits with status 0 if it proves agreement on
that input. The other obligations still describe the original contract and
body.

```sh
cargo run -q -- spec examples/specs/frequency-ties.tes --json \
  --select 'product result.popular' --input examples/specs/frequency-ties.txt
cargo run -q -- spec examples/specs/frequency-ties.tes --json \
  --select 'product result.rare' --input examples/specs/frequency-ties.txt
```

On `[5,5,2,2,3,3,1,7]`, every legal popular ranking has product `30`.
The rare rankings `[1,7,2]` and `[1,7,5]` give `14` and `35`. The
refutation shows both full legal records and their selected values.
Without `--input`, a bounded search can find a disagreement but agreement
on sampled inputs cannot prove a domain-wide conclusion.

For [supported selection contracts](verification/README.md#spike-17-backward-search), `synth` works backward from the requested order and membership to rule out impossible paths. It then checks the remaining candidates forward. Compare the two searches on the same specification:

```sh
cargo run -q -- synth examples/specs/positive-three.tes --no-lean
cargo run -q -- synth examples/specs/positive-three.tes --no-lean --enumerate
```

The guided search checks 8 forward candidates and applies 56 backward rules. Enumeration checks 51 candidates. Both produce the same program. Omit `--no-lean` to verify the winning program with Lean.

### Synthesize an order statistic

```sh
cargo run -q -- spec examples/specs/median.tes --repair
```

The command exits with status 1 for ambiguity. It shows two possible additions. The [interactive demo](examples/median.py) asks for the boundary decision and certifies the selected program. Use Python 3 and Lean 4.36.0 after `cargo build --release`.

To specify the lower first quartile directly:

```sh
cargo run -q -- synth - --certify --input examples/stats.txt <<'EOF'
quartile(input)
  spec
    requires input nonempty
    ensures result ∈ input
    ensures 4 × count(input < result) < 1 × length(input)
    ensures 4 × count(input > result) ≤ 3 × length(input)
  ← ?
EOF
# Sample passed: ⟨result: 2⟩
```

The counts include duplicates. Use complementary proportions `p/q` and `(q-p)/q` with `0 < p < q ≤ 9`. The shorthand `count(input < result) ≤ length(input) ÷ q` uses integer floor division in this property. Leave both bounds non-strict to see a distinguishing input. A strict bound on smaller elements chooses the lower value at an integral boundary; a strict bound on larger elements chooses the upper one. Two strict bounds can exclude every value. Membership rules out averaging the two middle elements.

This fragment supports a single `Int` output named `result` and an explicit nonempty requirement. `run` partitions a copy of the input. `inspect` sorts the copy and reads the corresponding index. The [quantile theorem](verification/README.md#spike-37-property-driven-rank-synthesis) applies to the sorted list model.

### Generate a scalar report

```tessera
requires input nonempty
ensures total sum-of input
ensures average mean-of input
ensures spread population-variance-of input
```

Each field names one formula. `count-of`, `sum-of`, `product-of` and `sum-of-squares-of` return checked integers. On empty input their values are 0, 0, 1 and 0 respectively. `mean-of` and `population-variance-of` return binary64 values (`F64`, rounded, not exact real numbers) and require an explicit `requires input nonempty` or `requires input length ≥ N` with positive `N`.

```sh
cargo run -q -- spec examples/specs/report.tes
cargo run -q -- synth examples/specs/report.tes --certify --input examples/stats.txt
# Sample passed: ⟨count: 5, total: 15, product: 120, energy: 55, mean: 3, variance: 2⟩
```

`spec` reports a deterministic formula with possible arithmetic failure. Integer folds check every intermediate value in input order. Mean divides the checked sum by the count after conversion to binary64. Population variance averages the squared deviations from that rounded mean, dividing by `n`. Arithmetic failure in any field fails the whole report.

Use `--no-lean --source` for executable source alone or `--certificate` for a Lean module. The [resumable workflow](verification/session.md#scalar-reports) can also prove that sharing arithmetic preserves behavior. Reports support up to 16 scalar fields and 32 operations, with input length lower bounds. Vector fields, custom formulas, learned helpers and branch proofs are outside this mode.

### Relate report fields

```sh
cargo run -q -- synth examples/specs/relations.tes --certify --input examples/stats.txt
# Sample passed: ⟨average: 3, count: 5, total: 15, energy: 55, spread: 2⟩
```

Use one declaration per field, with spaces around operators as in [the example](examples/specs/relations.tes). Fields may refer to later declarations. Aliases such as `ensures result.copied = result.total` inherit the referenced formula. The resolver rejects unknown fields, duplicate definitions and cycles.

| Equation form | Meaning |
| --- | --- |
| `ensures n = length input` | Input count |
| `ensures s = sum input` or `ensures p = product input` | Ordered checked fold |
| `ensures e = ∑i input[i]²` | Checked sum of squares |
| `ensures m = s ÷ n` | Rounded mean; `s` must resolve to the sum and `n` to the count |
| `ensures v = mean ((input - m)²)` | Population variance centered on the declared mean |
| `ensures d = ∑i,j (input[i] - input[j])²` | Squared distance over all ordered pairs, including both directions |

The quotient and variance require an explicit positive length bound. `ensures m × n = s` is a stronger request than rounded division can guarantee: `(1 ÷ 49) × 49` evaluates to `0.9999999999999999` in binary64. Tessera rejects that inversion. Choose `m = s ÷ n` explicitly if rounding is intended.

The distance equation also accepts `ensures d pair-distance-of input`. For this field, `inspect` runs the quadratic reference, while `run` uses a linear calculation. Empty and singleton inputs yield zero. The result for `[1, 2, 3, 4, 5]` is 100. [How overflow is preserved](verification/README.md#spike-36-verified-pair-distance).

### Rank distinct keys by frequency

```sh
cargo run -q -- synth examples/specs/frequent-three.tes --input examples/prefixes.txt
```

The [specification](examples/specs/frequent-three.tes) asks for three different keys, most frequent first:

```tessera
requires input distinct-count ≥ 3
ensures result length = 3
ensures result most-frequent-of input
ensures result frequency-nonincreasing
ensures result ties-by-first-occurrence
```

Tessera generates `f(xs) ← xs → frequencies → keysByCount(desc) → take 3`. For `[5, -1, 0, 3, 5, -2, 3, 7]` the answer is `[5, 3, -1]`. The two keys with count two appear in first-seen order. Of the four keys with count one, `-1` gets the last place because it appeared first.

Use `least-frequent-of input` and `frequency-nondecreasing` for the reverse frequency priority. First occurrence still wins ties. The [proof](verification/README.md#spike-18-stable-frequency-ranking) covers every quota with enough distinct input keys.

### Certify a synthesized program

```sh
cargo run -q -- synth examples/specs/top-three-seven.tes --certify --input examples/ranking.txt
cargo run -q -- synth examples/specs/top-three-seven.tes --certify --source > ranking.tes
cargo run -q -- synth examples/specs/top-three-seven.tes --certificate > Ranking.lean
```

`--certify` requires Lean to prove that the optimized graph succeeds and satisfies every entry promise for every admitted input in the list model. Here, seven distinct input keys suffice for both the three-key shortlist and the seven-key extended ranking. Lean checks the shared computation, output lengths, frequency order and first-occurrence ties together.

Use `--certify --source` to emit Tessera only after verification succeeds. A missing checker or unsupported clause leaves stdout empty. `--certificate` exports Lean source for [independent replay](verification/README.md#spike-24-certified-synthesis) without running Lean. The supported contracts cover smallest/largest selections from all or positive inputs and stable most/least frequent rankings, with matching input count bounds. Ordinary `synth` remains available for other contracts.

By default, Lean computes whether each operation succeeds under the declared input bounds and whether each output satisfies its contract. The exported proof contains the graph, bounds and named goals. [How the checker works and what it costs](verification/README.md#spike-27-verified-selection-checker).

For comparison, add `--branch-proofs` to `synth --certify` or `synth --certificate` to use the earlier execution trace and reusable selection lemmas. In that mode, `Selection proofs reused: 1/2` means Lean reused one of two distinct selection proofs. `--fresh` starts with no reused terms. [Incremental certification measurements](verification/README.md#spike-25-incremental-certification).

### Synthesize several outputs together

Name each output in its `ensures` clauses. All fields share the same `requires input` clauses. The [frequency summary](examples/specs/frequency-summary.tes) requests both the most and least frequent keys:

```sh
cargo run -q -- spec examples/specs/frequency-summary.tes
cargo run -q -- synth examples/specs/frequency-summary.tes --input examples/prefixes.txt
```

Tessera discovers a common count table and emits a local binding:

```tessera
f(xs) ←
  counts ← xs → frequencies
  ⟨ popular: counts → keysByCount(desc) → take 3
    rare: counts → keysByCount(asc) → take 3 ⟩
```

The sample returns `⟨popular: [5, 3, -1], rare: [-1, 0, -2]⟩`. To see both branches reading the same slot, save the emitted program to a fresh file and inspect it:

```sh
cargo run -q -- synth examples/specs/frequency-summary.tes --source > summary.tes
cargo run -q -- inspect summary.tes examples/prefixes.txt
cargo run -q -- plan summary.tes --lean
```

[Multi-output synthesis](verification/README.md#spike-19-multi-output-synthesis) currently supports independent integer-vector fields with primitive stages. Each field must have a complete specification. Field order follows first declaration. Imported helpers, learned libraries and `spec --repair` remain single-output features.

### Share the largest requested prefix

When two outputs request the same ranking at different cutoffs, Tessera compares the cost of retaining the full ranking with taking the larger prefix once. Try the [top-three and top-seven contract](examples/specs/top-three-seven.tes):

```sh
cargo run -q -- synth examples/specs/top-three-seven.tes --input examples/ranking.txt
cargo run -q -- synth examples/specs/top-three-seven.tes --input examples/ranking.txt --no-joint
```

The default plan generates:

```tessera
f(xs) ←
  top7 ← xs → frequencies → keysByCount(desc) → take 7
  ⟨ shortlist: top7 → take 3
    extended: top7 ⟩
```

`--no-joint` keeps the shared full ranking and takes each prefix separately. Both programs have four operations. Only the first lets the bounded ranker retain seven keys. The frequency table still counts every distinct key. [Joint search](verification/README.md#spike-20-joint-prefix-planning) compares ranking storage, and keeps the original plan when the maximum quota exceeds 16 or another output needs the full rank.

### Compose reusable helpers

Give `synth` a [sort](examples/sort.tes) and a [prefix operation for sorted inputs](examples/helpers/first.tes):

```sh
cargo run -- synth examples/specs/smallest-three.tes \
  --use ordered=examples/sort.tes --use first=examples/helpers/first.tes \
  --input examples/prefixes.txt
```

Tessera checks each public definition and discovers this call order:

```tessera
ordered(xs) ← xs → sort
first(xs) ← xs → take 3
f(xs) ← xs → ordered → first
```

`requires first.input nondecreasing` applies to the argument of `first`. Sorting satisfies that requirement, so the caller can still pass unsorted data. In `ensures first.result smallest-of input`, `input` also refers to the helper's argument. Tessera checks these clauses at compile time. The planner can still combine the sort and take across the calls.

Add `--source` to emit a standalone file with the entry contract, scoped contracts and selected definitions. Each `--use` file or package must export one implemented definition. Search aliases do not add imports to your module. `--write` refuses candidates that need helper edits. See [search limits and measurements](verification/README.md#spike-12-composition).

### Learn helpers from programs

`--learn DIR` scans public implementations in the directory's `.tes` files, ordered by defining file and name. Re-exporting the same definition does not add another example. Private definitions and holes are excluded.

```sh
cargo run -q -- learn corpus/learning
cargo run -q -- synth examples/specs/smallest-three-desc.tes --learn corpus/learning --input examples/prefixes.txt
```

The [six example programs](corpus/learning) all use `sort → take 3`. Tessera infers a standalone contract for that pipeline, checks where it can safely be called, and estimates whether those calls save enough to justify the helper. On the separate descending-order task, it generates:

```tessera
learned1(xs) ← xs → sort → take 3
f(xs) ← xs → learned1 → reverse
```

The sample returns `[0, -1, -2]`. Use `learn corpus/learning --source learned1` for the full helper with its contract. Names reflect the current ranking and can change when the corpus changes. Save the source outside the corpus to pin a particular definition for `--use`.

`learn DIR` reads regular `.tes` files directly in the directory, without rewriting them or saving state. `synth --learn DIR` repeats discovery and falls back to primitive search if nothing qualifies. Learned and explicit helpers share the eight-helper limit. The [cost model](verification/README.md#spike-13-library-learning) estimates repeated operations and library overhead; actual search time can increase.

### Learn a parameter from different quotas

```sh
cargo run -q -- learn corpus/quotas
cargo run -q -- synth examples/specs/smallest-seven.tes --learn corpus/quotas --input examples/prefixes.txt
```

The [training programs](corpus/quotas) use `take 2`, `take 3`, `take 4` and `take 5`. Tessera finds one parameter shared by the operation and two contract clauses:

```tessera
requires input length ≥ k
ensures result length = k
ensures result smallest-of input
ensures result nondecreasing

learned1(k, xs) ← xs → sort → take k
```

The [new specification](examples/specs/smallest-seven.tes) requests exactly seven results. Tessera substitutes `7` throughout the template and checks the concrete helper before using it. The sample returns `[-2, -1, 0, 3, 3, 5, 5]`.

`k` is a compile-time parameter. To save the template for `synth --use`, keep the exported formatting:

```sh
cargo run -q -- learn corpus/quotas --source learned1 > smallest.template
cargo run -q -- synth examples/specs/smallest-seven.tes --use low=smallest.template
```

Use `synth --source` to get a runnable `.tes` program. The template itself is a library input. [How the parameter is inferred and tested](verification/README.md#spike-14-parameterized-helpers).

### Certify a learned contract for every quota

```sh
cargo run -q -- learn corpus/quotas
cargo run -q -- learn corpus/quotas --lean learned1
```

The first command asks Lean to check the template's contract before you choose a quota. The second prints the generated theorem for inspection. In the integer-list model, for every `k` and input of length at least `k`, the strict take succeeds, returns exactly `k` elements, preserves the required multiplicities and puts the values in the promised order. The proof covers both smallest and largest selection, with either output order.

`synth` and `check` match this rule against entry programs and scoped helpers. Each report names the covered definitions. Changing only `k` can reuse the contract proof across CLI invocations. A bounded optimization still has its own quota-specific obligation. Exported source carries no trusted receipt.

For templates outside the [supported shapes](verification/README.md#spike-15-universal-selection-contracts), compiler inference still checks specializations. `learn --no-lean` skips certification. `learn --lean NAME` emits Lean source without invoking the prover.

### Compose a proof from operation laws

The [positive selection example](examples/specs/positive-three.tes) asks for the three smallest strictly positive values, in descending order:

```tessera
requires input positive-count ≥ 3
ensures result length = 3
ensures result smallest-of positive-input
ensures result nonincreasing
```

```sh
cargo run -q -- synth examples/specs/positive-three.tes --input examples/prefixes.txt
```

Tessera generates `f(xs) ← xs → positive → sort → take 3 → reverse`. The sample returns `[5, 3, 3]`. The `positive-input` qualifier restricts the eligible values to those greater than zero. Both `smallest-of` and `largest-of` count repeated occurrences.

Lean checks one proof assembled from the filter, sort, strict take and reversal laws. The last reversal changes presentation while preserving the selected values. A separate proof checks the bounded execution plan. To inspect both obligations:

```sh
cargo run -q -- synth examples/specs/positive-three.tes --source > positive.tes
cargo run -q -- plan positive.tes --lean
```

The [compositional proof generator](verification/README.md#spike-16-compositional-proofs) handles a single sorted selection in a linear integer-vector pipeline. `check --explain-reuse` shows which proofs were checked or reused.

## Check a program

```sh
cargo run -- check examples/day1.tes --input examples/day1.txt
cargo run -- check examples/stats.tes
cargo run -- check examples/day1-glyph.tes --against examples/day1.tes
```

`check` infers output properties and lists conditions that remain for execution, such as having three distinct keys. The `%` numbers refer to `inspect` nodes. Passing a sample means it ran successfully; no expected answer is inferred. A check without `--input` does not wait for data.

### Several errors at once

`run`, `check` and `build` report all errors that do not follow from each other,
at most 20, and the editor marks the same ones:

```text
p.tes:2:23: unknown name 'gone'
p.tes:2:33: unknown name 'modulo'; import it with 'use std.math (modulo)'
p.tes:3:40: unknown name 'range'; import it with 'use std.seq (range)'
`tessera fmt` adds the missing imports
```

The first line is the error that stopped the run. The others follow in source
order. Syntax errors, broken imports and unknown names come together. Once
there are none, each definition can report one type error, or one syntax error
inside its body. `run` and `build` only report the definitions they use. A
definition that uses a broken one adds no error of its own.

`check` also reads the bodies of tests, properties and benches, and reports unknown
names, wrong types, and a test without an assertion. A function with a signature is
checked even if nothing calls it. In a `sim`, `check` compares the arguments of `main`
and of each `check` line with the functions that they name. It runs none of these, and
does not read the bodies in `tests/integration`.

For an unknown name before a dot, as in `option.mapSome(…)`, the error names the
import `use std.option as option`. `tessera fmt` adds it, unless the file uses
`option` as a name of its own anywhere.

With `--json`, `message` is the first error, `others` lists the rest, and `notes`
has the closing lines. A single error has neither `others` nor `notes`.

### Helpers without a signature

A helper such as `twice(f, x) ← f(f(x))` has no parameter types of its own. Each
call supplies them, so `check` and the editor check its body at every call that
checked code makes, and report `twice: checked at call sites`:

```text
twice(f, x) ← f(f(x))

main(x) : Int → Int ← twice(n ↦ n + 1, x)
```

An error inside such a helper also names the call: `called from main.tes:line 3`.
If no checked code calls the helper, `check` warns that it was not checked. Passing
it to a function that never applies it does not count. Add a signature or a call.

### What can the compiler infer?

```sh
cargo run -- check examples/prefixes.tes --no-lean
```

```text
Inferred on success:
  frequent: length = 3, nonempty, distinct, submultiset of input
  smallest: length = 3, nonempty, nondecreasing, smallest values of input
  latest: length = 3, nonempty, submultiset of input
  gains: length = 3, nonempty, elements > 0, submultiset of input
```

Three distinct keys imply at least three input elements. That settles the length checks for `smallest` and `latest`. The input still needs at least three positive entries for `gains`. The interpreter retains all its runtime checks.

`check` fails if the compiler detects that no input can succeed, as in `x → take 2 → take 3`. Unresolved runtime guards alone do not fail a check. To look for an actual failure, try:

```sh
cargo run -- check examples/stats.tes --find-failure
```

This intentionally exits nonzero: the empty vector causes division by zero in `mean`. The search tries up to 1,555 inputs, shortest first, including zeros and integer extremes. A successful search for a failing input demonstrates that some inputs are outside the program's domain. Exhausting the search leaves any unresolved conditions open.

These [compiler inferences](verification/README.md#spike-5-program-guarantees) are independent of the Lean checks below.

### Retrieve source-linked context

Use `context` to get a ranked JSON page about a definition, an expression
position, or a static failure. It reads saved source without running the
program or tests, granting provider access, or invoking Lean.

```sh
tessera context tests/fixtures/context/summary.tes summarize --budget 1200
tessera context tests/fixtures/context/summary.tes --at 7:7 --budget 1200
tessera context tests/fixtures/backends/bad-shape.tes main --budget 1200
```

`PATH` selects a `.tes` file or a package entry. A symbol can be local or a
visible import, including dotted namespace names. `--at` uses one-based lines
and UTF-8 **byte** columns. It shows the syntax at that position with its
enclosing definition's compiler context, plus an expression type when the
typed frontend has a matching operation span. Anchors use one-based lines
and zero-based, half-open UTF-8 byte columns.

The page prioritizes causes and warnings, then the selected expression,
definition, types, contracts, remaining checks, effects, references, callers,
and native tests. References include higher-order uses as well as direct calls.
The report includes tests that directly name the target; it does not infer
transitive test coverage or attest that a contract or test passes. Imported
definitions expose the declaration, signature if present, contract locations,
and effects. Private dependency bodies and their callers are out of scope.
Secret-dependent context is reduced to its declaration and an omission reason.
If package-wide discovery fails, the report falls back to the entry's import
closure. When that cannot resolve, only an entry-anchored diagnostic category
is available.

`--budget` defaults to 1200. It charges one unit per UTF-8 byte of the entire
compact JSON response, including its newline, as a conservative proxy for
input tokens. `cost` is the actual charge. `remaining` counts facts still
available by kind; `limitations` describes unavailable context and
`withheld_warnings` counts suppressed resolver or compiler warnings. Pass
`next` back as `--cursor CURSOR` with the same path and query. If a fact
doesn't fit on an empty page, raise the budget to the returned `minimum_budget`
and use its `next` cursor. The source `snapshot` and query bind cursors to the
same revision. To reopen a `cause`, pass its `id` as `--failure ID` in place
of the symbol or `--at` query. IDs refer to static causes from this command;
they do not open runtime incidents or read trace payloads.

On the [five measured package repairs](performance/authoring/repairs/interface-trials/README.md),
adding a cold context page to the two source buffers increased median visible
tokens from 497 in the frozen source arm to 914 in the current CLI arm. Both
arms passed all five tasks on the first submission. Start with source and
query context when you need compiler facts about a definition or failure.

### Discover a contract

```sh
cargo run -- suggest examples/prefixes.tes
cargo run -- suggest examples/stats.tes --header
```

`suggest` reads a program and separates existing declarations, new promises on successful return, input requirements for review, and runtime checks that would remain after adding those requirements. It uses compiler inference and needs neither sample data nor Lean. It never edits the file.

For `stats.tes`, `--header` prints just:

```tessera
ensures variance nonnegative
```

Prepend the lines you want to keep to the existing source, then run `check`. `--header` emits only **new promises**. It emits nothing when there are none. The full report also suggests `requires input nonempty` for statistics, because the mean divides by the input length. Adding that clause changes which inputs the caller may submit, so it needs separate review. Arithmetic overflow remains possible.

`suggest` refuses detected contradictions and unconfirmed existing promises. It describes properties of the current implementation; a bug can also satisfy those properties. Keep independent examples and review the [synthesis limits](verification/README.md#spike-7-contract-synthesis).

### Hidden preconditions in public definitions

`tessera check` reports a public definition that fails on some inputs its
`spec` does not exclude. Callers cannot see a definition's body, so they
cannot anticipate a precondition it does not declare. In
[the stats package](examples/packages/stats/src/basic.tes), `mean` divides
by the length of its input:

```text
basic.tes:2:5: note: public mean can fail unless `requires xs nonempty`, which callers cannot see; …
```

Before suggesting a clause, `check` applies it to a copy and checks a caller
that passes the same requirement on. When that caller checks, the report is
a warning that names the clause, and the editor offers it as a quick fix.
Today callers of a definition with a `spec` only check when its body is a
list pipeline (`sort`, `take`, `reverse`, `positive`, frequency ranking).
For other definitions, such as `mean`, the report is a note: document the
condition instead. Private helpers and dependency packages are not reported.

### Declare an entry contract

```tessera
requires input length ≥ 3
requires input positive
ensures result length = 3
ensures result nondecreasing
ensures result positive

smallest(xs) ← xs → sort → take 3
```

```sh
cargo run -- check examples/contract.tes --no-lean --find-failure
```

Place one clause per line before all definitions. `input` refers to the entry argument. Use `result` for a single unnamed result or a field name such as `variance` for a record. All requirements apply together. Both `run` and `inspect` enforce requirements before execution and promises on return.

Vectors support `length = N`, `length ≥ N` (also `>=`), `nonempty`, `nondecreasing`, and `nonincreasing`. Integer vectors also support `distinct`. `positive` and `nonnegative` apply to numeric scalars or every element of a vector. An empty vector satisfies element predicates; add `nonempty` when required. Count tables and helper functions have no contract syntax yet.

`ensures result length = input` says the result has as many elements as the entry input. Two input-only clauses count distinct values or positive entries: `requires input distinct-count ≥ 3` and `requires input positive-count ≥ 3`. For example, `[1, 1, 2, 0]` satisfies both: it has three distinct values and three positive entries.

`check` uses the requirements to infer each promise. Change `sort` to `reverse` above and it finds `[1, 1, 2] → [2, 1, 1]`, violating `nondecreasing`. Both refuted and unconfirmed promises fail `check`, even with `--no-lean`. An inferred promise describes successful returns; arithmetic can still fail. `--find-failure` searches only admitted inputs and reports an inconclusive search if none qualify. [Validation and limits](verification/README.md#spike-6-executable-contracts).

### Specify sorting

```tessera
ensures result permutation-of input
ensures result nondecreasing

ascending(xs) ← xs → sort
```

Run `cargo run -- check examples/sort.tes --find-failure`. With the two declarations removed, `suggest --header` recovers them from the body.

`permutation-of input` preserves every integer and its multiplicity. Reversing the input satisfies that clause but can violate the ordering clause. Filtering before sorting can preserve order while discarding values. Together the two clauses [uniquely determine the sorted result](verification/README.md#spike-8-relational-contracts) on return.

For filters and prefixes, `ensures result submultiset-of input` allows dropping entries. Given `[3, 1, 3]`, it accepts `[3, 3]` and rejects `[1, 1]`. Both relations apply to integer vectors and allow reordering.

### Does a contract determine the answer?

```sh
cargo run -- spec examples/sort.tes
cargo run -- spec examples/specs/smallest-pair.tes
```

`spec` examines declarations alone. It accepts integer-vector results, including records of named vectors. Use `result` for a single output or `result.field` for a record field. Use `spec -` to read from stdin. You can write the contract before choosing an implementation:

```tessera
pair(input)
  spec
    requires input length ≥ 2
    ensures result length = 2
    ensures result submultiset-of input
    ensures result nondecreasing
  ← ?
```

```text
Ambiguous: both outputs satisfy every promise.
     input     │  [0, 0, 1]
     output A  │  [0, 0]
     output B  │  [0, 1]
```

The header allows any two input entries in sorted order. It leaves open which entries to select. The full sort contract above determines exactly one result.

Only `Complete` exits successfully. The other outcomes include `Ambiguous`, `No valid output` for an admitted input, and `Inconclusive` when [the rules and search](verification/README.md#spike-9-specification-completeness) cannot decide. `check` separately examines whether a program keeps its promises on return. A complete specification can have a broken implementation.

### Compare possible completions of a caller

```sh
cargo run -- completions examples/specs/tie-gap.tes --only main --select result --input examples/specs/tie-gap.txt
```

On `[2, 3, 5, 7]` all counts tie. The `tieOrder` hole permits any
permutation. The most- and least-frequent rankings both use that
permutation to break ties, so their products agree for all 24 choices.
The JSON reports `determined`, with both `min.value` and `max.value`
equal to `0`. If the two branches call separate hole declarations with
the same contract, the result can be `75` (`105 − 30`).

The analysis uses one return per resolved declaration and equal argument.
Imports, aliases, and inlining a caller do not create fresh declarations.
The `min` and `max` witnesses list the chosen arguments and returns;
their values are extrema of the examined successful paths. `ambiguous`
requires two different witnessed values. `determined` requires a
nonempty exhaustive search with no observed checked caller failures;
otherwise, without a disagreement, the result is `inconclusive`.

This is a bounded check on one input for scalar integer selections from
untyped integer-vector callers with unary vector holes. It assumes the
holes return successfully and satisfy their declared contracts at the
observed calls; it does not establish a program realizing the choices on
all inputs. Implemented helpers with signatures or contracts are outside
this analysis. `run` and `build` still reject reachable holes. `synth
--only NAME --write` fills a single declaration, so every alias and call
to it uses the same implementation.

### Repair an ambiguous specification

```sh
cargo run -- spec examples/specs/smallest-pair.tes --repair
cargo run -- spec examples/contract.tes --repair
```

For the pair above, Tessera offers two **alternatives**:

```text
Option 1  keeps A, rejects B
  +  ensures result smallest-of input

Option 2  keeps B, rejects A
  +  ensures result largest-of input
```

Choose the clause that matches your intent. `smallest-of input` means that a result of length *k* contains exactly the *k* smallest input entries, including repeated values. `largest-of input` selects from the other end. These clauses allow any presentation order and leave *k* open. The length and ordering clauses in the example settle those choices.

The [repair search](verification/README.md#spike-10-specification-repair) adds promises only, checks the full revised specification and leaves the file untouched. Each proposal keeps one displayed output and rules out the other. When a body is present, Tessera also reports whether it can infer the revised promises on return and looks for a failing execution if needed. An ambiguous original still exits nonzero, even when a repair is available.

### Probe specification adequacy

`spec --adequacy` asks whether a checked scalar `Result` specification rules
out undesirable alternatives. It emits a versioned JSON report. The
[receipt fixtures](examples/specs/adequacy.tes) include a weak contract and a
strengthened version:

```sh
tessera spec examples/specs/adequacy.tes --only weak --adequacy --account account:owner
tessera spec examples/specs/adequacy.tes --only strong --adequacy --account account:owner
```

`weak` accepts a constant zero-unit receipt for every sampled input, accepts
another account's owner, allows two receipts differing only in `units`, and
even accepts `Ok` where the implementation returns `Err("declined")`.
`--account PARAM:FIELD` declares the intended equality between a requested
account and an `Ok` payload field. Use `PARAM:result` for a scalar `Ok`.
The probe checks another admitted input that differs only in that account.
It does not infer which identifiers denote accounts or establish that the
requester is authorized. `strong` rules out those examples in this search.

Other runnable cases in that file:

| `--only` | What the report shows |
|---|---|
| `closed` | Both Boolean inputs are rejected, at different requirement sites. |
| `conflict` | All four `Result Bool Bool` candidates are rejected for one admitted input. |
| `vacuous` | The implementation only produces `Err`; the success trigger has no observed exercise. |
| `checked` | An admitted zero divisor fails in the body before the guarantee can run. |
| `beyondSamples` | No sampled input satisfies `n = 12345`; the report is inconclusive. |
| `undecided` | The guarantee itself fails on candidate `Ok` values; this is distinct from rejecting every return. |
| `authority` | A source-located `io.stdout` requirement is absent from the review policy. `--allow io.stdout` acknowledges it; neither command prints the receipt. |

The witness inputs are positional JSON arguments and returns use `{"ok":…}`
or `{"err":…}`. The report separates observed alternatives, exhaustive
finite rejection, bounded absence, and static capability requirements.
A witnessed constant is legal across the sampled admitted inputs; it could
also be intentional. An observed `Err` paired with an accepted `Ok` shows
the contract does not require that observed failure, and still needs an
intent decision. An unobserved variant is a coverage clue; arbitrary
predicate guards and semantic obligations are not inferred.

The search supports pure scalar `Result` entries with up to four `Int`,
`Bool`, `String`, or `Unit` arguments; payloads can also be flat records with
up to four such fields. It tries 128 inputs and up to 128 generated returns
per input plus the observed return, with at most 256 lowered scalar steps.
Small bounded integer types, Booleans and unit can be enumerated exactly
when the product fits the budget; other integer and string inputs are
sampled. External operations, repetition, collections, and classified data
are excluded from evaluation. Authority reports compare statically required
provider capabilities to the repeatable `--allow` review options (empty by
default); these options grant no execution authority. The command never
binds a provider and does not check deployment permissions or temporal
behavior. A skipped search reports its reason. The exit code indicates
whether the report was produced; read `status` for `findings`,
`inconclusive`, or `no_findings_in_bounds`. The last status is not a proof
of adequacy.

### Inspect assurance manifests and assumptions

`assurance manifest PATH` emits a JSON inventory for one entry in a `.tes`
file or package. `assurance assumptions PATH` reports the same subject,
assumptions, evidence statuses and open obligations without the detailed proof
receipts and runtime witnesses. Both accept `--only NAME` to select a local
definition.

```sh
tessera assurance manifest examples/specs/adequacy.tes --only strong --account account:owner
tessera assurance manifest examples/specs/adequacy.tes --only weak --account account:owner
tessera assurance assumptions examples/specs/adequacy.tes --only beyondSamples
tessera assurance assumptions examples/specs/adequacy.tes --only authority --allow io.stdout
tessera assurance assumptions examples/contract.tes --only smallest
mise x lean@4.36.0 -- tessera assurance manifest examples/contract.tes --only smallest --prove
```

The versioned reports identify the selected definition, edition, package
version and resolved snapshot. Source clauses have module and one-based line
locations. Possible effects and runtime conditions are static information;
the manifest's adequacy counts and witnesses record what the bounded scalar
probe actually observed. Both queries set `specification_authority` to
`not_checked`; [source review](#review-and-publish-a-source-patch) verifies
the policy and signers used for promotion.
`weak` supplies counterexamples to candidate-uniqueness
and account binding. `strong` reports `no_findings_in_bounds`, and
`beyondSamples` reports bounded absence of an admitted input. Neither absence
is a proof. Finite conflicts, concrete witnesses and static authority gaps
have separate evidence labels. An adequacy finding's `index` points into
`evidence.adequacy.findings` in the corresponding manifest.

External providers are listed as unbound. `--allow` is the independent
adequacy review allowlist; the `authority` example still reports an open
deployment obligation even after acknowledging `io.stdout`. The query binds
no providers, grants no authority, and runs no native test suite.

By default the query lists eligible local Lean applications without
requesting proofs. `--prove` uses Lean 4.36.0; `--require-proof CI.json` and
`--reuse-proof CI.json` consume reports from
[`test --ci`](#ci-evidence-and-proof-gates) and use its checker, admission
policy, and dependency checks. For each application the query lists the
statement, dependency key, entry assumptions, status, and any receipt's
axioms and origin. When a CI report covers only part of the current entry,
matching and uncovered applications are reported separately. A caller who
supplies a CI report must trust its producer;
the compatibility checks do not authenticate it. These proofs are about
eligible local list-model claims; graph lowering and execution remain trusted.

Use `unresolved_obligations` for missing bodies, uncovered proof applications,
unconfirmed contracts, provider and callback gaps, and adequacy findings or
limits. Exit status reports whether the subject could be resolved and the
query produced a report. Findings, inconclusive searches, and missing, stale,
or invalid evidence stay in JSON and do not fail the query. A missing source
or definition emits a JSON setup error and exits nonzero. Use `test --ci`
when you need a test or proof gate.

### Check contract and optimization proofs

For eligible prefix optimizations, `check` verifies the generated ordered-prefix and short-input claims. The first claim needing a fresh proof triggers a build of the embedded proof library in a temporary directory. Install Lean 4.36.0 via mise or put `lean` on PATH; `TESSERA_LEAN` can override discovery with an absolute executable path. `--no-lean` explicitly skips proofs. Programs without eligible contract or prefix claims need no Lean installation. To run the suite including the Lean integration tests, use `cargo test -- --include-ignored`.

### Find a behavior change

Copy `examples/day1.tes` to `edited.tes`, change `desc` to `asc`, and run:

```sh
cargo run -- check edited.tes --against examples/day1.tes
```

```text
Counterexample: [2, 2, 3, 5, 7]
  reference: ⟨most: Int(30), least: Int(105)⟩
  candidate: ⟨most: Int(105), least: Int(105)⟩
```

The local Lean proof can still pass: ascending selection implements ascending ranking correctly. The comparison fails because the edit changed the requested ranking.

`--against` first flags any new requirement or missing reference promise for review. It compares parsed clauses, so even a logically stronger replacement promise can require review. Keep the reference under separate review to protect accepted guarantees.

It then compares the two unoptimized graphs on the optional sample first, then on all 5,461 vectors of length 0–6 over `[2, 3, 5, 7]`. It compares ordered, typed output fields and success versus failure. When both fail it ignores differences in diagnostics. A search with no successful cases is inconclusive and exits unsuccessfully. Agreement on a finite set cannot establish equivalence on other inputs, particularly negative values, zeros or longer vectors.

### Minimize failures and check a repair

Pass the original entry, a proposed repair, an independently maintained
reference entry, and public inputs. Each entry can be a standalone `.tes`
file or an application package.

```sh
fixtures=tests/fixtures/repair
tessera case repair "$fixtures/numbers-broken.tes" "$fixtures/numbers-candidate.tes" \
  "$fixtures/numbers-reference.tes" "$fixtures/numbers.json" --public
tessera case repair "$fixtures/history-broken.tes" "$fixtures/history-candidate.tes" \
  "$fixtures/history-reference.tes" "$fixtures/history.json" --public
```

The first example reduces a checked integer overflow to
`[9223372036854775807, 1, -1]`. Removing `-1` would also make the reference
overflow, so it keeps that element. The second reduces the failing order
history to `[1, 2]` (authorize, then ship). `[2]` fails at a different
source location and is retained as a separate fixture. Use the broken entry
in place of either candidate to get a failing report.

The fixture file is a JSON list of named inputs. Use `int_vector` or
`f64_vector` with `values` for numerical vectors, or `event_history` with
`events` for a scalar entry taking a single JSON-readable sequence. For
nominal events, accept public codes or records and construct the variants
inside the entry. Shrinking deletes contiguous groups and individual elements,
preserving order, the baseline's first failure class, operation, declaration
and call sites, and a successful reference run. The limits are 16 KiB, 32
fixtures, 128 elements per fixture, and 128 deletion attempts per failure.
The report records the shrink budget and does not guarantee the shortest
possible witness.

The command runs the candidate on both the supplied and reduced inputs. Its
JSON report includes all fixture outcomes, linked failure spans and the
three loaded source snapshot IDs. Success requires at least one
source-linked baseline failure with a successful reference, and matching
candidate and reference display outputs on every checked input. A reference
failure is inconclusive; a candidate failure or disagreement on an
oracle-admitted input fails the check. Both verdicts exit unsuccessfully
with the JSON report on stdout. Load and type errors are reported on stderr.

`--public` authorizes disclosure of the three loaded source closures and
fixture data in the report. Secret-dependent and provider-backed entries are
rejected. The command uses the CPU interpreter and does not apply or approve
source changes. This is a regression check over the supplied examples; it
does not generate events, compare hidden values or numerical
warnings, establish contract preservation, or bound the work of a single run.

To generate checked repair candidates from the baseline:

```sh
fixtures=tests/fixtures/repair
tessera case repair --generate "$fixtures/quota-broken.tes" \
  "$fixtures/quota-reference.tes" "$fixtures/quota.json" --public
```

Generation tries up to 12 distinct single-token edits in fixture order.
It looks at the first baseline failure's declaration and call spans in
the standalone file or selected package. It tries neighboring nonnegative
decimal integer literals (including a `take` or `drop` count and simple
`quotient` or `remainder` arguments) and selected arithmetic operator substitutions.
The reference is only used as an executable oracle; no edits are read
from it. Each candidate is compiled in memory and checked on the same
original and reduced fixtures. The report includes the byte-range edit,
the cause that prompted it, any compile rejection, and any remaining
fixture failures. In the command above, `3 → 2` passes and `3 → 4` both
retains a bounds failure and returns the wrong prefix on another fixture.
Exit success means at least one candidate passed the supplied cases.
When no supported edit exists, the witness is still reported and the
command exits inconclusively. Generation does not compose edits or modify
files.

### Reuse proofs across processes

```sh
cargo run -q -- check examples/day1.tes --fresh --explain-reuse
cargo run -q -- check examples/day1-glyph.tes --explain-reuse
```

The first command asks Lean to check both claims and refreshes their local receipts. The second rebuilds the graph, identifies Lean and authenticates the same two claims from disk. A full hit skips building the proof library and starting the worker. A partial hit sends only missing claims to Lean. Samples, input checks and `--against` comparisons still run when requested.

`check`, `synth` and `learn` enable [local proof reuse](verification/README.md#spike-21-persistent-lean-receipts) by default on Unix. `--fresh` starts a private worker and rebuilds the library when there are claims to prove. It bypasses existing evidence while retaining reuse within the invocation and refreshing successful receipts. `TESSERA_CACHE_DIR=off` disables persistence and worker sharing. `--no-lean` skips verification entirely.

The default directory is `$XDG_CACHE_HOME/tessera/proofs-v1`, falling back to `~/.cache/tessera/proofs-v1`. You can set `TESSERA_CACHE_DIR` to a trusted absolute path outside the checkout. Keep the directory private to your account. Receipts record earlier Lean checks; anyone with access to the local key can issue them. Use `--fresh` for independent replay or after modifying the installed Lean libraries in place. Removing the cache simply forces new checks.

### Keep Lean warm

On a receipt miss, Tessera automatically starts or contacts a [shared local worker](verification/README.md#spike-22-lean-startup). New claims still go through Lean. The worker handles one batch at a time, starting each from the same imported environment, then exits after 60 idle seconds. Later workers can reuse an authenticated compiled library. Set `TESSERA_WORKER=local` to keep receipt and compiled-library reuse while limiting the worker to one invocation.

For example, run these within a minute of each other. With an empty cache, the second process submits a new bounded ranking claim to the first worker:

```sh
cargo run -q --release -- synth examples/specs/smallest-three.tes
cargo run -q --release -- synth examples/specs/smallest-seven.tes
```

Pass several program paths to `check` or start `cargo run -- check --batch` and enter one path per line. Repeat a path after saving an edit; each request reloads that source. The optional reference and sample are loaded once. Lean reuses the imported library, and Tessera remembers successful claims for this invocation. Each report ends with a `Status:` line. EOF ends the session. A parse error, failed sample, counterexample, inconclusive comparison or unconfirmed requested proof makes the final exit status nonzero, even if subsequent edits pass.

`--input -` reads a sample from stdin outside batch mode. In batch mode use a sample file.

### See which proofs survive an edit

```sh
cargo run -- check --fresh --explain-reuse examples/day1.tes examples/day1-glyph.tes
cargo run -- check --fresh --batch --explain-reuse
```

The first command checks two ranking claims on the named program. Switching notation retains both. In batch mode, try changing just the first `take 3` to `take 5` and resubmitting the path. One claim stays active, one becomes inactive and Lean checks one new claim. Undo the edit and Tessera restores the earlier receipt without calling Lean.

`--explain-reuse` lists the issuing revision, checker version, theorem and its axiom dependencies. The operation count compares graph slots and their inputs with the preceding checked graph. Claim counts are **distinct mathematical statements**: two sites can use one proof. The timer covers the verification session's work, including first-use Lean startup, excluding parsing, sample execution, bounded comparisons and printing.

Tessera rebuilds the typed graph and checks optimization eligibility on every edit. A receipt covers its rule for arbitrary count rows or integer lists. Changing the input can change the answer while leaving that rule valid. Use `--against` to check for behavior changes. [Experiment and limitations](verification/README.md#spike-3-reusing-checked-claims).

## Inspect integer safety on an input

For a standalone indexed sum, `plan --safety` reads the input from stdin. It explains which accumulator widths suffice and why the original ordered additions are safe. Try the [sum of all pair products](examples/interaction.tes):

```sh
printf '2000000000 -2000000000\n' | cargo run -q -- plan examples/interaction.tes --safety
# Indexed reduction · 2 inputs
# Moments: i64, combine: i128, center = 0. Source intermediates fit i64.
# result = 0 · i64 prefixes safe: ordered row bounds [-4000000000000000000, 4000000000000000000].
```

Change the input to three copies of each number, positive first. The sum is still zero. `--safety` requests replay because it cannot establish that every running sum fits. `run` gives the exact result, and an executable stops at `(i=0, j=2)`, where its 64 bits end.

In this diagnostic `Moments` describes the running power sums. `combine` describes the arithmetic that converts those sums to the answer. Both are internal choices; they do not change the result. For a record, the diagnostic analyzes one shared indexed plan. The mixed interpreter can group fields differently. [Proofs, limits and timings](verification/README.md#spike-42-accumulator-selection)

## Derive a sliding calculation

```tessera
smooth(xs) ← xs → windowSum 31 → windowSum 31 → windowSum 31
```

```sh
cargo run -q -- plan examples/smooth.tes
cargo run -q -- plan examples/smooth.tes --lean | lean --stdin
```

Each output depends on 91 values. The third difference depends on just four, with weights `1, -3, 3, -1` at offsets `0, 31, 62, 93`. Three running sums from right to left reconstruct the output. `plan` compares this candidate with rolling updates and direct execution for the declared length or an illustrative 1,024 elements. `run` uses the actual length and checks the input magnitude. It can choose different algorithms on either side of `abs` or `sign`. `inspect` retains the original steps.

The Rust API can reuse these weights across edits:

```rust
use tessera::composite::{Program, Workload};

let p = Program::parse("smooth(xs) ← xs → windowSum 31 → windowSum 31 → windowSum 31")?;
let mut live = p.live(vec![0; 512], Workload { reads: 10, edits: 1000, bytes: 8192 });
assert_eq!(live.recurrence(), Some((3, 4))); // order, maximum rows per edit
live.edit(120, 7)?;
live.edit(121, -3)?;
println!("{}", live.values()?);
```

`edit` checks the change and defers rendering. `replace` also returns the complete result. A failed edit restores the previous input. With many more reads than edits, the planner can cache the output directly. A small workspace budget can rule out caching altogether. [Proof scope and timings](verification/README.md#spikes-3941-sliding-recurrences)

## Run and inspect

For `run` and `inspect`, omit the input path to read whitespace-separated integers of at most 64 bits from stdin. `inspect` shows each graph node, its source, shape and full value. Both Day 1 branches read the same ordered counts. Ties retain first appearance in either direction.

Try saving this as `pair.tes`:

```tessera
pair(values) ← values → take 2 → product
```

Integer vector stages: `frequencies` (follow with `keysByCount(asc)` or `keysByCount(desc)`), `take N`, `product`, `reverse`, `sort`, `positive` (keep values > 0). `sum` and `length` also accept real vectors. The graph checks stage types before reading input. Length checks happen at runtime: `take` requires at least N elements. Input is numeric, so `01` and `1` are the same key.

Arithmetic supports `+`, `-`, `×` (`*`), `÷` (`/`) and postfix `²`. Multiplication and division bind before addition and subtraction; pipelines come last. Scalars broadcast, but two vectors must have equal lengths. Integers use checked i64 arithmetic. Division gives the f64 nearest to the exact quotient. An integer beside an f64 needs a conversion, `toF64(n)` or `map(toF64, xs)`, because an f64 cannot hold every whole number above 2^53. Lengths and small literals convert by themselves. Division by zero and nonfinite results fail. Empty sums and products are 0 and 1; mean on an empty input fails at division.

## Functions and shared values

```tessera
mean ← sum ÷ length

variance(xs) ←
  μ ← mean xs
  mean ((map(toF64, xs) - μ)²)

stats ← ⟨mean: mean ∥ variance: variance⟩
```

```sh
cargo run -- inspect examples/stats.tes examples/stats.txt
# ... ⟨mean: 3, variance: 2⟩
```

Start each definition in column one and indent local bindings. The last definition runs on the input. In a point-free body, bare unary stages receive that input: `mean` divides its sum by its length. With an explicit parameter, write `mean xs`, `mean(xs)` or `xs → mean`. If a name could mean either a function value or an implicit call, give the definition an explicit parameter.

Direct calls evaluate arguments left to right. Pipelines evaluate the flowing
value first, then the arguments written at the stage, and pass the flowing value
as the **last** argument: `xs → take(3)` calls `take(3, xs)`. Write `_` to put it
somewhere else: `line → text.removePrefix(_, "- ")`. If the first and the last
parameter of a function are both `String`, the `_` is required, because a
mix-up would have no type error.
Fewer arguments bind a prefix when the result is used as a function:
`firstThree ← take 3` can be used as `firstThree(xs)` or `xs → firstThree`.
Captured expressions are evaluated at binding time and reused. A pipeline still
needs enough explicit or captured arguments to fill every parameter before the
flowing input. `take` takes a nonnegative integer literal as its count.

Write `x ↦ expression`, `(x, y) ↦ expression`, or `() ↦ expression` for
a lexical lambda. A helper such as `scaleBy(k) ← x ↦ x × k` returns a
function that can be called locally, passed as a callback (including to
an imported helper), or used as a pipeline stage. Write `_` for an argument
the body does not use, as in `fold((n, _) ↦ n + 1, 0, xs)`. A parameter can
take a tuple apart, in a lambda and in a named function:
`dist((x, y): (Int, Int)) → Int ← x × x + y × y`. A lambda bound to a
name can have a `match` or several indented lines as its body. For example:

```tessera
scaleBy(k) ← x ↦ x × k
main(x) : Int → Int ←
  twice ← scaleBy(2)
  x → twice → (n ↦ n + 1)
```

A local value, the parameters of a lambda and a local function can state their
types. Give all parameters of a lambda a type, or none:

```tessera
main(xs: Seq Int, limit: Int) → Int ←
  small(x: Int) → Bool ← x < limit
  start : Option Int ← None()
  best ← fold((b: Option Int, x: Int) ↦ if small(x) then Some(x) else b, start, xs)
  best → getOr(0)
```

These types are only checked. A program with them compiles to the same code as
without, unless a value gets its type from them, as in `x : F64 ← 3`.
[Types](TYPES.md#types-inside-a-body) has the details.

Put parentheses around a parameter type that is a function. Separate its
arguments with `×`, and write `()` if it takes none:

```tessera
type Test ← Int → Bool

count(keep: Test, xs: Seq Int) → Int ← length(filter(map(keep, xs), xs))
combine(f: (Int × Int → Int), x: Int) → Int ← f(x, x + 1)
main(x: Int) → Int ← count(n ↦ n > 1, [x, 2]) + combine((a, b) ↦ a × b, x)
```

`check` then checks the body against the declared type, even if nothing calls
the function, and each call checks the function that it passes. If the function
type is an alias from another module and its result type is declared there too,
`check` says that the body is checked only where it is called. A function that
is passed but never applied is checked only for its number of arguments. A
function type cannot return another function yet; leave out the whole
signature for those.

Write `Type a` for a type that each call chooses. The function and the other
arguments share it:

```tessera
each(f: (Type a → Type b), xs: Seq (Type a)) → Seq (Type b) ← map(f, xs)
main(x: Int) → Seq Bool ← each(n ↦ n > 1, [x, 1])
```

`check` tries the body on types it knows nothing about. If the body needs more,
such as numbers it can add, `check` says so and each call is checked instead.

Each lambda uses the immutable bindings visible where it was created.
A parameter of the lambda can shadow an outer name; a caller's local
bindings cannot change what the lambda captures. Captured data uses the
original value slot, so an initializer runs once and failures in it
retain their original source location.
Inside a lambda, `result?` returns `Err` from that invocation. The caller
can inspect that result or use its own `?` to return the error. A captured
array view keeps its backing storage and logical layout; `compact` copies
its logical elements into dense storage without changing the values.

### Compose and handle recoverable errors

Use `Result value (ErrorSet (ReadError, WriteError))` to let `?` return
either error unchanged. The members are non-opaque, non-secret,
non-parameterized variant types. You can name an error set with an alias
and include that alias in another set: members flatten and duplicates
collapse by type identity. A function without an annotation can infer
the set from its `?` expressions and its final `Result`. An annotation
must admit every returned or propagated error. Use `mapErr` when you need
to convert an error, such as wrapping a shared `IOError` to distinguish a
read failure from a write failure.

`std.option` has the usual steps for a value that may be missing:

| Helper | Result |
|---|---|
| `mapSome(mapper, option)` | Applies `mapper` to the value in `Some`. |
| `andThen(mapper, option)` | The same for a `mapper` that returns an `Option` itself. |
| `orElse(option, other)` | The first option if it has a value, otherwise the second. Both are evaluated. |
| `okOr(option, error)` | A `Result`, so that `okOr(row.name, MissingName)?` returns early for `None`. |
| `toOption(result)` | `Some` for `Ok`, and `None` for any `Err`. |
| `keepIf(test, option)` | The option if its value passes, otherwise `None`. |
| `values(options)` | The values of those that have one. |
| `firstSome(options)` | The first `Some` in a sequence. |
| `isSome(option)` | Whether there is a value. |

Use `std.error.context` when the caller only needs to report the error. It
turns any error into text that keeps the cause, so results with different
error types can share one function:

```tessera
use std.error (context)
use std.fs as fs
use std.text as text

limit(path) : String → Result F64 String ←
  content ← context(f"reading {path}", fs.tryReadText(path, 100))?
  context(f"reading the limit in {path}", text.parseF64(content))

main() : () → Result F64 String ← context("starting", limit("limit.txt"))
```

If the file is missing, this fails with
`starting: reading limit.txt: NotFound`.

Match every possible constructor or supply a catch-all. Guarded arms
cannot supply coverage. Constructors with the same spelling in separate
modules stay distinct. This handler is exercised in
[`handled.tes`](tests/fixtures/error-sets/handled.tes):

```tessera
handle(result) : Result Int (ErrorSet (read.ReadError, write.WriteError)) → Int ←
  match result
    Ok(value) → value
    Err(read.Failed(offset)) → offset
    Err(write.Failed(written)) → if written then 22 else 23
```

`?` returns a modeled `Err` immediately. Checked arithmetic and contract
failures, resource exhaustion, host aborts and task cancellation still take
their own paths. A modeled uncertain outcome such as
`CommitDurabilityUnknown` keeps that payload; propagation makes no claim about
whether the operation committed. An unhandled error set at the CLI carries
the original constructor and payload. When it directly wraps one located
`IOError`, `--json` includes the operation's source spans in `related`.
Composed `Result` propagation is a CPU interpreter feature.

Scalar functions with a signature can declare pure `requires` and `ensures`
predicates in a `spec`, whether or not they return `Result`. A postcondition
receives the actual `result`. For a `Result` this includes an `Err` returned by `?` or produced by scoped cleanup. To check a payload,
call a pure predicate that matches the variants; use `isOk(result)` to guard
a success-only check. For a function returning `Result`, scalar coverage
reports the `ok` and `err` counts reaching each `ensures` in `returned_variants`,
so a run set that exercised only `Err` gives no evidence for its `Ok` branch.
False predicates report a contract violation; an arithmetic or bounds failure
in a predicate reports `predicate_evaluation`. The scalar interpreter and
standalone CPU builds with supported operations run clauses in source order
within each phase: `requires` before the body, `ensures` against its returned
value. The first checked failure stops execution, skipping later clauses
and effects; effects already performed stay visible. With `--json`, a false
predicate points to its clause and, for a helper, its call site. A predicate
evaluation error keeps the failing operation's spans and includes the clause
as a related span.

#### How `check` tests a scalar contract

`tessera check` and the editor run each of these functions on a fixed list of
example inputs and look for one that breaks an `ensures` clause:

```tessera
pub same(n) : Int → Int
  spec
    ensures result = n
  ← n + 1
```

```text
same.tes:3: same: refuted: n = 0 returns 1, which breaks `ensures result = n`
```

| Message | Meaning | `check` |
|---|---|---|
| `refuted: n = 0 returns 1, …` | This input breaks the clause. | Fails |
| ``no input satisfies `requires` `` | Every value was tried and none is allowed. | Fails |
| `every input fails before returning` | Every value was tried and no call can succeed. | Fails |
| `no counterexample in 7 inputs; not proved` | The clauses held on these inputs. Another input may still break them. | Passes |
| `checked for all 4 inputs` | The argument types are small enough to try every value. | Passes |
| `contract not checked: …` | Nothing was learned, for the reason given. | Passes |

A clause describes the value a call returns, so an input on which the body
fails does not break it. The message counts those inputs separately, as well as
inputs on which a clause itself failed or that took too long.

The search tries at most 256 inputs, always the same ones, with a fixed limit on
steps and memory for each. They include boundary integers, finite reals, short
sequences and the numbers and strings written in the program. It never performs
an effect: a function that prints or reads a file is reported as not checked. It
does not yet choose values for variants, `Map`, `Set` or `Bytes` arguments
(`bn-460v`). Functions without a signature, and those taking `Vec F64 n`,
cannot declare scalar clauses yet (`bn-1fk8`).

A contract on a list of integers is checked by
[inference and Lean](#generate-a-program-from-a-contract) instead.

Use `quotientResult(n, d)` when integer division is a recoverable operation.
It returns `Err("DivisionByZero")` for a zero divisor, and `Err("Overflow")` for the
smallest `I64` divided by `-1`. Plain `quotient` and checked failures
in either argument still stop execution. An `Err` that the entry returns exits with
status 1; `run --json` reports the error, and effects already performed remain
visible.

### Carry aligned columns in products

An interpreter entry can accept a JSON record (or tuple) with array and
scalar fields of different types. This batch signature shares `n` among
the IDs, the rows of the embeddings, the mask, and the labels:

```tessera
type Batch ← ⟨ids: Vec Int n ∥ samples: (Matrix F32 n 2, Vec Bool n) ∥ labels: Vec String n⟩
```

```sh
tessera run tests/fixtures/heterogeneous-products/batch.tes tests/fixtures/heterogeneous-products/full.json --stdout
tessera run tests/fixtures/heterogeneous-products/batch.tes tests/fixtures/heterogeneous-products/empty.json --stdout
tessera run tests/fixtures/heterogeneous-products/batch.tes tests/fixtures/heterogeneous-products/bad-extent.json --stdout
```

The argument list is a JSON array containing the batch object. Tessera
checks every input's type and shape before the body can print or request
another provider action. The last command fails at input admission and
reports where `n` was first bound and where it disagreed. Empty batches
are valid: the matrix's width is still `2` when it has zero rows. If an
empty axis hides a named inner extent, another input must supply that
extent. An output can refer to input extents; `_` leaves an extent
independent, as with the lengths returned by `filter`.

IDs retain their full checked `Int` representation; each embedding cell
is rounded to finite binary32 when read. Masks require JSON booleans and
labels require JSON strings. A product does not promote its fields to a
common type; arithmetic mixing `F32` with a typed `Int` or `F64` needs
an explicit conversion. Shared extents show equal sizes, not shared
dataset identity. See [records and tuples](TYPES.md#records-and-tuples)
for product and target limits.

### When named extents are checked

An entry whose inputs are only arrays, or arrays and numbers, compares its
shapes before it runs. This program is refused, because nothing shows that
`n` is 3:

```tessera
main(xs) : Vec Int n → Vec Int 3 ← xs
```

An entry that also uses text, `if`, a comparison, an item such as `xs[0]`,
`filter` or a provider still has its types checked first, but its named and
declared extents are compared when it runs. The inputs are compared before the
body starts, and the result after it ends:

```tessera
main(xs, ys) : Vec Int n × Vec Int n → String ← f"{sum(xs) + sum(ys)}"
```

With `[[1,2],[3]]` this fails with `Nat 'n' from argument 1 axis 0 is 2, but
argument 2 axis 0 has 1`.

### Input

Every program reads its arguments as one JSON list with an item for each. If
all of them are numbers or arrays of numbers, it also reads only the numbers,
argument after argument and row by row. The body makes no difference, and
neither does the way in which the program is built (except `--target cuda`,
which reads only numbers):

```sh
echo '[[1,2],[3,4]]' | tessera run add.tes   # main(a, b) : Vec Int n × Vec Int n → …
echo '1 2 3 4' | tessera run add.tes         # the same input
```

A list always has the item for each argument, so one vector is `[[1,2,3]]`.
`[1,2,3]` would be three arguments; it is refused with a message that says so.

Plain numbers do not say where an argument ends. One unknown length follows
from how many there are. With more unknown lengths the program asks for them:
`ambiguous shape: supply --dims name=value,...`. `--dims n=2` gives the length
`n`, and a list must agree with it. A list needs `--dims` only for a length
that it cannot show, such as `b` in a `Matrix Int a b` without rows. An entry
with an effect, or with other arguments than numbers and arrays of numbers,
takes no `--dims`.

#### Text in, text out

An entry with one `String` parameter that returns `String`, or a `Result` with
a `String` in `Ok`, can run on plain text:

```sh
tessera run report.tes --text < in.txt > out.txt
tessera run report.tes in.txt --text --only summary
```

The input is read as UTF-8 and reaches the program unchanged, with its line
endings. The result is written as it is, without a newline at the end. A
returned `Err`, other failures and warnings go to stderr; an `Err` or a failure
gives the exit status 1 and prints no text. Any other signature is refused.
`--json` turns a failure into JSON and leaves the text alone. `--stdout` is
refused, because printed lines would mix with the result.

### Constants

At top level, a name without parameters is a value if its body is one:

```tessera
limit ← 100
names : Seq String ← ["a", "b"]
total ← sum
```

Use `limit` as `limit`: `limit()` and `limit(xs)` are errors. The type is
optional. A `pub` constant that uses a type declared with `type` needs one, as a
function does. `total` stays a function, because its body
needs an input: call it as `total(xs)`. The body decides which it is, so
`mean ← sum ÷ length` is a function too. So is a name for a lambda or for a call
with too few arguments. It takes the arguments that are still missing, and can be
called, passed on and exported like any other function:

```tessera
double ← x ↦ x × 2
inc ← add(1)
doubleAll ← map(double)
```

Here `double(3)` is 6, `inc(3)` is `add(1, 3)`, and `doubleAll(xs)` is
`map(double, xs)`. If the function calls itself,
name its parameters instead: `fact(n: Int) → Int ← …`.

Tessera evaluates a constant where it is used, each time. If it fails, as in
`bad : Int ← quotient(1, 0)`, only a run that uses it fails. For a large table
in a loop, bind it to a local name before the loop. A constant can't have an
effect: `start ← time.monotonicNow()` is an error, and `start() ← …` makes it a
function.

### Helper calls and nullary entries

Use `f()` to invoke a nullary helper. Tessera never calls it for you: where data
is needed, a bare `f` is an error that says to write `f()`. A bare `f` can be
passed or bound as a function without running its body. An entry with no inputs needs the scalar
signature `() → ResultType`, an explicit `main()` declaration, and empty input.
`run`, `inspect`, and standalone CPU `build` support pure nullary entries
returning products and nominal variants with supported payloads. They preserve
the order of checked operations and evaluate only the selected branch or
`match` arm. See the [nullary entry example](tests/fixtures/application/nullary-main.tes).
Function values are resolved while lowering the graph; they
aren't runtime inputs, outputs, or conditional results. Scoped resource borrows
from [`withFile`](#native-paths-process-inputs-and-standard-streams) are
available to lexical callbacks in the provider-backed interpreter.

### Move owned resources

On the scalar CPU interpreter, `OwnedFile`, `NetHandle`, and `Stream` are
affine: a value may be dropped, but it cannot be moved twice. A file or
socket moved into a tuple, record, variant, `Option`, `Result`, or sequence
is thereafter used through that container. Fields and pattern bindings
refer to the same storage; disjoint fields can be moved independently.
`task.readFile` and socket `read`, `write`, and `accept` borrow the handle for
the call. `task.send` transfers an owned file into a file channel, or returns
it in `Err` if the channel is closed. In either case, use the returned or
received handle rather than the original binding.

Ordered `map` can move each element into its callback. A repeated callback
can borrow a live captured resource synchronously; moving a capture could
reuse it on a later iteration and is rejected. `parMap` and spawned tasks
cannot capture these resources, even inside aggregates, and `parMap` cannot
take affine elements. Streams remain standalone; they cannot contain affine
elements or capture resources in their deferred callbacks. Indexing or
slicing an affine sequence moves the sequence as a whole, and `scan` cannot
save successive affine states. After a conditional move, a later use is
rejected if any branch could have moved the value.

An owned file stays registered to its task or channel until cleanup, even
when dropped by an array operation or left unused on `?`, failure, or
cancellation. Cleanup joins pending I/O before releasing each handle once.
See the [transfer](tests/fixtures/resources/affine-transfer.tes) and
[cancellation](tests/fixtures/resources/affine-cancel.tes) fixtures.

An unannotated pure scalar helper can specialize independently at each
call. `tessera type` checks its [numeric and equality constraints](TYPES.md#generic-helpers-and-local-values)
with the types at that call. If a primitive's types are ambiguous, use an
argument of a concrete type. Function parameters and functions computed by
effectful expressions have one type across uses of the same binding.

`tessera plan` distinguishes **CPU code specialization** from **CPU forward
sharing**. The optimized array build can emit one body for repeated small,
straight-line helpers with matching resolved code and static shapes. Each
call supplies its own data and source sites, including captured values.
Forward sharing additionally requires identical ordered inputs and a
previously completed eligible call; reverse mode keeps the original uses.
Observed CPU builds record each executed step's selected array path, even
when several calls use the same emitted body.
Recursive expansion reports a call chain. A program that exhausts the
call, depth, graph-node, or CPU array specialization limit receives a
diagnostic before execution.

Tessera expands each call of a helper in place, up to 4,096 calls. A program
that needs more compiles the helpers that repeat most once, and calls them,
until the rest fits. Results, the first failure and its place stay the same. This needs a signature without names for
types or lengths, and no function parameters or effects; the message for a
program that is still too large names the helper that repeats most. A called
helper has some costs: each call charges memory units for its values, facts that
depend on the arguments of one call are not used inside it.

### Call ranked array helpers from a typed entry

A scalar or provider-backed entry can call a pure typed array helper with
dense numeric inputs. For example, the
[host-to-array fixture](tests/fixtures/application/host-array.tes) reads text
through an explicitly bound filesystem provider, counts words and characters,
then passes a numeric matrix to a `sumAxis` plan. The array helper returns a
tuple of row totals and their sum. `plan --explain` identifies the call in
execution order.

The boundary requires matching rank and element precision. It binds dimension
names afresh from actual shapes at each invocation and applies the same checked
operations as an ordinary array entry. A `Seq` must be converted with `stack`
before crossing; passing text directly, contracts on ranked helpers, or host
operations inside a ranked helper are rejected while planning. A shape mismatch
that depends on runtime values fails at the call and suppresses later effects.
Product extents such as `b*c` are unsupported in signatures at this boundary.
The interpreter executes mixed graphs through the explicit provider API.
The [ordered CPU backend](#deploy-the-ordered-cpu-examples) can compile a
directory read, a pure ranked helper and `printOrFail` in one application.
It checks input extents before the first output effect. A pure entry can
also build a standalone CPU executable for a mixed
pipeline using `words`, `length`, dense literals or `stack`, and ranked calls.
For an all-`String` entry, both executors read a JSON array of strings from stdin:

```sh
tessera build tests/fixtures/application/text-array.tes -o target/text-array
printf '["one two"]\n' | target/text-array
# ⟨result: ([9, 1], 10)⟩
```

Native builds can call such a helper, which takes and returns only numeric
arrays, with [two exceptions](#what-native-builds-refuse) (`bn-1xv0o`). Arithmetic, `sum` and `product` of a matrix need no
helper, also beside text or records:

```text
main(m, means, name) : Matrix F64 _ _ × Vec F64 _ × String → String ←
  apart ← m - means
  f"{name}: {sum(apart × apart)}"
```

### Build a pure application for the CPU

`build` compiles pure scalar branches, guarded matches, lexical callbacks and
ordered loops into a standalone executable. It supports text and UTF-8 byte
conversion, sequences, dense collections with concrete or anonymous extents,
ordered maps and sets, products, `Option`, `Result`, `ErrorSet`, and nominal
variants with supported payloads, including parameterized opaque variants.
Built-in numeric/Boolean arguments
retain the whitespace protocol; an entry with a text or structured argument
takes a single JSON array of arguments. Nominal variants must be constructed
inside the program.

```sh
tessera build examples/std-json.tes -o target/json-roundtrip
printf '%s\n' '["{\"z\": [3.200, true], \"a\": null}"]' | target/json-roundtrip
printf '%s\n' '["{\"x\":1,\"x\":2}"]' | target/json-roundtrip --json
tessera build examples/packages/http-service/src/workload.tes -o target/http-queue
printf '20\n' | target/http-queue
tessera build examples/replicated-register.tes -o target/register
printf '%s\n' '[{"version":1,"value":"first"},{"version":1,"value":"first"},[],true]' | target/register
```

The queue workload models requests as data and needs no sockets or providers.
It is one of the slower programs to build. Use `--only oversized` to build its
smaller framing-limit entry, which takes no arguments.
The JSON executable compiles the Tessera parser and writer loops. It preserves
key order and number spelling and reports a returned `Err` with exit status 1.
`--json` reports checked failures with operation and source spans. Malformed
launcher JSON can have less detailed diagnostics than `tessera run`.

On x86-64 GNU/Linux, a plain build is a native build with Cranelift. It needs no
`rustc`, C compiler or linker, and refuses by name what native builds do not
support. If the Rust backend can build the program, the message ends with the
command for it, which has `--backend rust` and needs `rustc`. On other platforms,
such as ARM and macOS, a plain build uses the Rust backend until native builds
are ported to them.

Add `--release` to compile with LLVM instead. The build takes longer and the
program is usually faster:

```sh
tessera build examples/std-json.tes -o target/json-release --release
```

It runs `tessera-llvm`, which [a checkout builds once](notes/language/native-backend-guide.md#build-the-llvm-helper).
Without that file the build stops and says how to get it. `--release` is not a
`--profile`, and selects the production one.

A package can choose the backend of its builds in `tessera.toml`:

```toml
[build]
backend = "llvm"
```

The names are those of `--backend`: `rust`, `cranelift` and `llvm`. An option
wins over the setting. `--profile durable`, `simulation` and `replay`, training
and CUDA targets always use Rust. The setting of a dependency is ignored.

The register binary accepts admitted deliveries and checks the merge
postcondition. Packet scheduling and fault injection remain in the simulation
driver. Native CPU support does not extend to legacy vector contracts or to
operations lacking native lowering inside a predicate.

Host-bound information flow policies apply to the embedded interpreter.

### What native builds refuse

A native build runs what `tessera run` does, with the same results, failures and
effects, except that it can do without a list that `run` makes, and then has no limit
on its length. These are the other exceptions that we know of. The build stops with the line and the
name in the last column, and leaves no file.

| What | For example | The message names |
|---|---|---|
| Loops with a decreasing number; `loopFuel` works | `main(n: Int) → Int ← loopDecreasing(k ↦ if k = 0 then Stop(7) else Continue(k - 1), n)` | `loopDecreasing` |
| `parMap` and `parSum`; `map` and `sum` work | `main(xs: Seq Int) → Seq Int ← parMap(x ↦ x + 1, xs)` | `parMap` |
| `bitAnd`, `bitOr`, `bitXor` and `countOnes`; `bitNot` and the shifts work | `use std.bits (bitOr); main(n: Int) → Int ← bitOr(n, 4)` | `intAnd` |
| Streams that the program makes with `streamFrom` | `main(n: Int) → Result (Seq Int) Int ← takeUpTo(2, streamFrom([n, 2, 3]))` | `streamFrom` |
| with `unfoldStream` | `main(n: Int) → Result (Seq Int) Int ← takeUpTo(2, unfoldStream(s ↦ Ok(Some((s, s + 1))), n))` | `stream callback argument` |
| or changes with `mapStream`; `fs.streamFile` works | `use std.fs as fs; main(p: String) → Result (Seq Int) IOError ← takeUpTo(2, mapStream(b ↦ Ok(length(b)), fs.streamFile(80, p)))` | `mapStream` |
| Files that tasks own; `fs.withFile` works | `use std.task as task; run(unit) ←; c ← task.fileChannel(1); 1; main() → Int ← task.scope(run)` | `fileChannel` |
| Waiting in a task inside its own `withFile`; outside of tasks it works | `use std.fs as fs; use std.task as task; read(f) ←; _ ← task.yield(); fs.readUpTo(1, f); work(unit) ← isOk(fs.withFile("a", ReadOnly, read)); run(unit) ← task.join(task.spawn(work, ["fs.readFile"])); main() → Option Bool ← task.scope(run)` | `yield` |
| `std.crypto`; `sha256Hex` works | `use std.crypto (verify); main(k: Bytes, m: Bytes, s: Bytes) → Bool ← verify(k, m, s)` | `verify` |
| Values that hold a `Secret` | `pub type Rows ← Seq (Secret String); empty() → Rows ← []; main(n: Int) → Int ←; p ← empty(); n` | `literal` |
| A helper over a `Vec` or `Matrix` with `map` or `reshape`, called beside text or records; arithmetic and `sum` work | `double(xs: Vec Int n) → Vec Int n ← map(x ↦ x + x, xs); main(xs: Vec Int n) → String ← f"{sum(double(xs))}"` | `map` |
| `selectRank`; `std.stats.quantile` works | `main(x); spec;   requires length x ≥ 0; ← x → selectRank(1/2, lower)` | `select_rank` |

Limits for recursive functions are [with their rules](TYPES.md#functions-that-call-themselves). A
result can have at most 64 named fields, and a value at most 256 parts in all. Parameter
scopes of `std.origin`, and some predicates in contracts, are refused by name too.
`cargo test --test native_claims` tries each example: `tessera check` has to accept it,
and a native build still has to refuse it.

### Compile heterogeneous array products and grouped CPU training

A pure scalar entry can accept a JSON product containing dense `Int`, `F32`,
`Bool` and text vectors or matrices. Named `Nat` extents are bound across
arguments and nested fields before the entry runs. An empty outer axis can
use another field as a witness for its hidden dimensions. The binary checks
declared result shapes against the same bindings, even for empty results.
Conversions between numeric types still have to be explicit.

```sh
fixtures=tests/fixtures/native-training
tessera build "$fixtures/batch.tes" -o target/batch
target/batch < tests/fixtures/heterogeneous-products/full.json
target/batch --json < tests/fixtures/heterogeneous-products/bad-extent.json
```

For grouped training, compile a forward array program and a build-time
[group declaration](tests/fixtures/native-training/group.json):

```sh
tessera build "$fixtures/train.tes" -o target/train \
  --grouped-training "$fixtures/group.json" --numerical-policy cpu-grouped-v1 \
  --dependency-inventory > target/train-deps.json
target/train < "$fixtures/request.json" > target/training-result.json
```

The group declaration maps entry inputs by name using ordered `[field, child]`
pairs. A child is an input name or another list of pairs. `objective` names a
scalar floating result (`result` for an unnamed return); `parameters` lists
paths to leaves or subrecords to optimize. Optional `ties` list sets of leaf
paths that share a weight; the first leaf in group declaration order owns the
shared state. Grouped training supports homogeneous ranked `F32` or `F64`
entries accepted by the CPU grouped-gradient checker, with default AdamW
options. It rejects discrete ID parameters, maps inside a gradient request,
and entries that already calculate `grad`. `--train INPUT` is a separate
integer planning option.

`cpu-grouped-v1` selects the existing optimized CPU grouped-gradient schedule
and AdamW semantics. The entry fixes the storage precision; checked
intermediates and accumulation use each CPU kernel's existing rules
(including some widened intermediates for `F32`). Tied contributions follow
the reference reverse order and round at input precision. Progress numbers
round-trip in their entry precision. Checkpoints use integer float bit
patterns. This policy does not promise parity with GPU schedules or bitwise
agreement across platforms, Rust versions or math libraries.

The executable reads one JSON object with a complete `initial` group and a
list of `batches` containing only unselected leaves. A tensor is
`{"shape":[...],"values":[...]}` with flat row-major values. A successful
run returns pre-update losses and nested gradients in `steps`, and a final
`checkpoint` containing the weights, moments and absolute committed step.
To resume, send the returned `checkpoint` alongside `initial` and the
remaining `batches`; `initial` still supplies the schema and concrete shape
witnesses. Restore validates the recipe, version, shape, step and payload.
The binary emits no partial result on a failed batch, backward pass or update.
The caller stores checkpoints and chooses publication boundaries; requests
and results are buffered in memory.

The binary needs only the loader and system libraries listed in its inventory.
Neither the `.tes` file nor group declaration is needed at runtime. The
inventory records `numerical_policy` and `checkpoint_transport: "json_stdio"`.
This launcher has no corpus reader, sampler, validation or generation driver.

### Give a program to others

A native program contains parts of other projects: Rust crates, the Rust standard
library, and small startup files of the C toolchain. The licenses of most of them
ask that their notice goes along with each copy. `tessera notices` prints all of
the notices:

```sh
tessera notices > NOTICES.txt
```

Put the file next to the program that you give away, or wherever the program shows
its licenses. Use the `tessera` that built the program, since another version can
contain other crates. Some crates are only in programs that use files, the network
or regular expressions, and the list names the launcher that has them. You can
include the whole file for any program.

`tessera build` does not add the notices, and a program does not print them. The
file says nothing about your own code, the packages that you import, or the license
of Tessera itself. It covers native builds, not `--backend rust`. This section
sums up what the license files say. It is not legal advice.

### Inventory a standalone CPU binary

On Linux, add `--dependency-inventory` to `build` to print a versioned JSON
inventory on stdout after the binary is built:

```sh
tessera build examples/day1.tes -o target/day1 --dependency-inventory > target/day1-deps.json
printf '5 5 2 3 3 3 1 7\n' | target/day1
# ⟨most: 30, least: 14⟩
```

In a native build, `backend`, `linker` and `launcher` say how the program was
made, `runtime_components` names the version of the runtime, and `host_effects`
lists the effects that the program can use.

With `--backend rust`, `runtime_components` lists the Tessera runtime source
bundles selected during code generation for the entry, including checked
fallback paths. For example,
frequency queries select `vector_ordering`, scalar map and set operations
select `scalar_collections`, `std.json` selects `scalar_json_primitives`,
ranked helpers called from scalar code select `array_bridge`, and gradient calculations select
`array_reverse_mode`. The linker can discard unused routines inside any bundle.
The standalone CPU build runs without the Tessera frontend, interpreter,
CUDA, or a daemon. The [ordered CPU examples](#deploy-the-ordered-cpu-examples)
select directory and process providers; pure applications need none.
The [streaming ingestion report](#deploy-a-streaming-ingestion-report)
combines schema migration, table joins and segmented reductions with
bounded directory reads.

A Rust build uses `rustc` and, for the inventory, `readelf` from binutils.
When `loopback_network`, `sha256`, or `seeded_random` is selected, the build
uses Cargo offline with a single embedded lockfile and its local dependency
cache. These features can be combined; only the selected dependencies are
compiled and their Rust code is statically linked into the executable.
`elf_interpreter` is the binary's dynamic loader path (or `null`), and
`system_libraries` lists its direct ELF dependencies. The destination system
must supply those libraries and their transitive dependencies; the inventory
does not resolve them or check ABI versions. `external_services` is empty for
these entries; `storage` lists the directory binding, access
mode, and kernel and filesystem requirements when selected, and `network` the
binding and grants of a program that uses sockets or HTTP. The executable uses
normal output and diagnostic streams. It needs no Tessera executable,
source, or development tools to run. A native build runs on any x86-64 CPU. A
Rust build has `target-cpu=native`, so use a compatible CPU and OS. The inventory
flag rejects non-CPU targets and non-Linux hosts; a failed inspection does not publish the binary.

### Run the clean CPU release gate

From the checkout root, pass the path to your local copy of the pinned Tiny
Shakespeare edition:

```sh
TESSERA_SHAKESPEARE_CORPUS=/path/to/tinyshakespeare.txt just clean-cpu-release
```

The gate requires x86-64 Linux with glibc, a Rust toolchain with the locked
dependencies cached for offline builds, `readelf`, `bwrap`, GNU `timeout`,
and unprivileged namespaces. `target/tmp` must be on a filesystem supported
by the atomic replacement provider. The gate fails if a prerequisite is
unavailable and checks the corpus edition as part of the workload.

| Deployment | What the gate checks |
| --- | --- |
| Numerical | Successful output, bounds and arithmetic failures; missing loader or libc prevents startup |
| Replicated register and contracts | Convergence, stale and repeated deliveries, conflicts, failed contracts and effect order |
| Training and heterogeneous input | Grouped gradients, AdamW and checkpoint/resume parity, and checked shape and state failures |
| Table, segmented and file ingestion | Joins, empty and ragged inputs, checked arithmetic, and framed input and migration errors; bounded streaming under a 32 MiB address-space cap |
| Ordered directory applications | Whole-file and streaming word counts, exact grants, atomic replacement and staging cleanup |
| HTTP workers | Wire parity, missing binding and denied grant, malformed request and deadline cancellation; mixed HTTP, SHA-256 and seeded random status with socket cleanup |
| Simulation and replay | Seeded virtual scheduling, grant and fault outcomes, exact replay and divergence checks, and transcript mount restrictions |
| Pinned Shakespeare corpus | Edition and read-grant checks, repeated and out-of-order batches, and parity with the interpreter |
| Durable timers | Explicit provisioning, exclusive writer, restart from the committed deadline, duplicate starts and incompatible storage |
| [Fulfillment](#verify-fulfillment-across-crashes-and-upgrades) | Provider evidence after lost replies, failed refunds, deadline races, and migration of a pending charge |

The gate compares the deployed artifacts with the Tessera reference on the
same inputs after removing their temporary build sources. It checks each
binary's ELF interpreter and `DT_NEEDED` entries against its inventory and
rejects embedded Tessera symbols and alternate loader search paths. The
application sees a read-only root with just its executable, loader and
declared libraries. Ordered directory applications also see their declared
data directory, writable only when atomic replacement is declared. Virtual
profiles mount a separate transcript directory: simulation can create
recordings, and the replay profile mounts it read-only. Each application
runs in a private network namespace; the HTTP fixtures share only their
private loopback with the test peer. Negative controls verify that incomplete
inventories and declared external services are rejected, and that the
deployed environment cannot reach a live host service or launch the host
Tessera interpreter by its absolute path.

### Build the Shakespeare corpus and batch launcher

On x86-64 GNU/Linux, compile the [Tessera entry](examples/shakespeare.tes)
and grant read access to a local copy of the pinned Tiny Shakespeare edition:

```sh
tessera build examples/shakespeare.tes -o target/shakespeare-corpus \
  --dependency-inventory > target/shakespeare-corpus-deps.json
printf '%s\n' '["tinyshakespeare.txt","ROMEO:\n",{"generator":"philox4x32-10/1","seed":9001,"path":[]},17]' |
  target/shakespeare-corpus --fs-root=/path/to/corpus-dir --read=tinyshakespeare.txt
```

The input array contains the file key, prompt, versioned numerical key and
absolute training step. The executable reads the file at the existing byte
limit, checks its SHA-256 before decoding, and returns the training alphabet,
split lengths, prompt IDs and four deterministic `windows/1` rows. A denied
read returns `Read(Denied)` and a readable file within the limit with the
wrong digest returns `WrongEdition`; add `--json` for structured diagnostics.
Training, checkpoint persistence, validation and generation remain separate.

With `bwrap`, unprivileged namespaces and the pinned file available locally,
the isolated test checks repeated and out-of-order steps and failure cases
with only the executable, inventoried libraries and a read-only data mount:

```sh
TESSERA_SHAKESPEARE_CORPUS=/path/to/tinyshakespeare.txt \
  cargo test --locked --offline --test shakespeare pinned_corpus_matches_interpreter_in_clean_cpu_namespace -- --ignored
```

### Run standalone simulation and replay

Build the same ordered CPU entry with virtual providers and a seeded
scheduler on x86-64 GNU/Linux:

```sh
tessera build tests/fixtures/native-simulation/schedule.tes --profile simulation -o worker-sim
tessera build tests/fixtures/native-simulation/schedule.tes --profile replay -o worker-replay

./worker-sim --seed 42 --record run.trace \
  --stdout --timer --read=state --write=state --file state original
./worker-replay --replay run.trace
./worker-sim --replay run.trace
```

The fixture runs two generated tasks that sleep for a virtual hour and
replace the same virtual file. Try seed 45 to exercise a different runnable
order. `--record FILE` is optional and creates a new file, including when the
entry returns a checked failure. `--replay FILE` takes its seed, grants and
initial world from the transcript. The replay profile requires a transcript.

Use `--input RAW` for entry input (the normal launcher format, passed as a
flag instead of stdin); `--args --arg VALUE` supplies virtual process
arguments. `--file KEY TEXT` seeds UTF-8 contents. `--read=KEY` and
`--write=KEY` grant exact virtual keys; seeding a file does not grant access.
`--clock-monotonic`, `--clock-wall`, and `--timer` enable virtual clocks and
sleep. `--stdout` sends application print effects to the transcript; the
launcher emits only the entry result and its diagnostics. Package ceilings
and task delegation still apply. `--faults` enables a separate seeded
choice that can return `DiskFull` before an authorized atomic replacement
changes the virtual file. The
[failure fixture](tests/fixtures/native-simulation/failure.tes) demonstrates
that error with seed 2, `--input '["state"]'`, and the same file and grants.

Replay checks the format and generated build identity before running. It
then compares task paths, runnable sets and dispatch, provider requests and
outcomes, virtual time, and the final result or failure in order. It fails
at the first divergent event, before applying the corresponding provider
mutation or dispatching the task, and rejects missing or extra events.
Transcripts are limited to 16 MiB and include input and effect payloads.
They are deterministic test inputs, not authenticated logs or durable
checkpoints. Rebuilds that change generated code, grants or source sites
require a fresh recording.

Application files, output, and clocks remain virtual. The standalone
launcher uses the host only for explicit transcript input/output and for
reporting the result. The dependency inventory lists `--replay FILE` under
`transcripts.read`, and `--record FILE` under `transcripts.create` for the
simulation profile. Networking, GPU and training builds, process restart
and durable storage are unsupported by these profiles. The default
`production` profile links the live launcher without seed, replay or fault
controls. Standalone simulation runs the selected compiled entry; use
[`tessera sim`](#run-native-simulation-scenarios) for source-level scenario suites.
The [target matrix](notes/language/capability-matrix.md#native-dependency-inventory)
lists the clean-namespace gate.

### Deploy the ordered CPU examples

Build the whole-file and streaming word counters and the single-writer
store on x86-64 GNU/Linux.
Copy each executable and its relevant application data to a compatible host
with the loader and libraries in its inventory. The deployment does not need
the `.tes` files, Rust toolchain, Tessera, CUDA, or any daemon.

```sh
tessera build examples/std-word-count-cli.tes -o word-count-file \
  --dependency-inventory > word-count-file-deps.json
tessera build examples/std-word-count-stream.tes -o word-count \
  --dependency-inventory > word-count-deps.json
tessera build examples/persistent-store.tes -o store \
  --dependency-inventory > store-deps.json

mkdir demo-data
printf 'A a Β\n' > demo-data/words.txt
printf '{"x":"1"}\n' > demo-data/store.json
./word-count-file --fs-root=demo-data --read=words.txt --args --stdout -- words.txt
./word-count --fs-root=demo-data --read=words.txt --args --stdout -- words.txt
# Each prints [["a",2],["β",1]]
# ⟨result: Ok(())⟩

printf '%s\n' '["put","store.json","x","2"]' |
  ./store --fs-root=demo-data --read=store.json --write=store.json
printf '%s\n' '["get","store.json","x",""]' |
  ./store --fs-root=demo-data --read=store.json
# ⟨result: Ok(Found("2"))⟩
```

`--args` binds only the arguments after `--`; `--stdout` binds the language's
`print` effect. The launcher writes the rendered entry result separately.
Directory grants name exact keys and intersect any grants declared by the
linked packages. A write grant does not grant read access. A denied store
replacement never creates a staging file. Store `put` first reads and
validates the existing JSON, so an invalid document can fail before the
replacement is attempted. Add `--json` before `--` for machine-readable
failures.

The directory provider requires Linux 5.6, and procfs at `/proc` before
Linux 7.2.
Atomic replacement additionally requires a case-sensitive directory on
ext-family, XFS, or Btrfs and storage that honors sync. The provider stages
the new contents, syncs the file, renames, and syncs the directory before
acknowledging. Keep writers serialized and reserve `.7317-` names for the
provider. See [Run the single-writer store](#run-the-single-writer-store)
for the durability outcome and how to initialize a store.

The ordered backend supports `print`, `tryPrint`, `printOrFail`, directory
reads, file-backed byte stream pulls and cancellation, Unicode word
frequencies, atomic replacement, arguments, stdout, and
[structured tasks and loopback HTTP](#deploy-the-http-worker). Whole-file and
streaming word count share the pinned Unicode lowercase mapping in native
builds.
`withFile` and `readUpTo` lend a read-only cursor to ordered callbacks.
Standalone entries using the structured runtime (for example, tasks,
timers or loopback HTTP) reject `withFile` at build time, even when the
cursor loan and structured operation occur in separate scopes.
Standalone [simulation and replay](#run-standalone-simulation-and-replay)
support the virtual subset of these effects. General stream callbacks
and CUDA lowering of ordered effects are unsupported.
`cargo test --locked --offline --test native_ordered` runs
the applications after removing their source trees and checks denial,
malformed input, short I/O, failure order, and cleanup. With bubblewrap
and unprivileged namespaces, the [clean CPU release gate](#run-the-clean-cpu-release-gate)
also checks these applications with only the declared files mounted.

### Deploy the HTTP worker

On x86-64 GNU/Linux, build the single-exchange
[HTTP worker](examples/packages/http-service/src/worker.tes). The executable
contains the HTTP code and runs with only its listed system libraries. With
`--backend rust`, the build takes the locked HTTP and URL libraries from Cargo's
offline cache.

```sh
tessera build examples/packages/http-service/src/worker.tes -o worker \
  --dependency-inventory > worker-deps.json
printf '%s\n' '["127.0.0.1:18080",2000000000,0]' |
  ./worker --network --net-listen=127.0.0.1:18080 --clock-monotonic --timer
# From another shell while the worker is listening:
curl -s --data '[]' http://127.0.0.1:18080/
# array
```

The input is `[endpoint, budgetNs, delayNs]`. A completed reply reports
`Ok(Some(status))`; deadline cancellation reports `Ok(None)` and closes the
pending reply. A client that disconnects with a truncated request produces a
checked protocol error. The worker closes its listener after accepting one
connection. `--json` formats checked failures for callers.

`--network` binds the loopback transport. `--net-listen=ADDR` authorizes an
exact numeric endpoint. Outbound grants use `--net-connect=SCHEME,HOST,ADDR`
(`tcp` with the numeric IP as `HOST`, or `http`). A named destination needs
`--net-resolve=HOST,PORT` and a static `--net-host=HOST,IP` mapping. Package and
task ceilings remain in effect; native deployment has no ambient DNS or TLS.

Children run cooperatively. Bounded FIFO sends park when full and return the
unsent value if intake closes. Timer and channel waits retain native
continuations, and a ready handoff at the deadline wins over a timeout.
While a task [waits for a socket](notes/language/expansion.md#waiting-for-sockets),
other tasks run. Task exit closes owned sockets and scoped queues.
File channels are [unsupported](#what-native-builds-refuse). Simulation, replay and
durable resume need [their own profiles](#run-standalone-simulation-and-replay).

Run `cargo test --offline --locked --test native_tasks` for the worker,
backpressure, checked failure and deterministic deadline fixtures. To run
the worker with only the declared Linux loader and libraries, run
`cargo test --offline --locked --test native_tasks -- --ignored`.

## Comments and documentation

```tessera
## Population variance of the readings.
## Divides by n, not n - 1.
requires input nonempty
variance(xs) ←
  μ ← sum xs ÷ length xs   # shared by the squared deviations
  sum ((map(toF64, xs) - μ)²) ÷ length xs
```

`#` starts a comment that runs to the end of the line, in programs and specifications alike. A `#` inside a string, rune or `"""` block is part of the literal. A line beginning with `##` in column one documents the next top-level declaration, and `tessera lsp` shows that text when you hover over the declaration or a use of it. The declaration can be a one-line definition, a module definition such as `pub f(xs)` with a hanging signature, `spec` and `←`, an import, a type, a test or a property. Plain comment lines and header contract clauses may sit between the documentation and its declaration. A blank line, an indented `##` or anything else is an error. Line numbers in messages count comment lines, so they match the file you wrote. Commands that print source, such as `synth --source`, print it without comments.

One scanner reads source for the parsers, the formatter and the editor. It follows the [lexical design](notes/language/foundations.md#reading-source). It reports an unterminated string or rune at its opening quote, an unknown escape, an underscore that does not separate digits and an invisible bidirectional control outside a literal. An unterminated quote stops at the end of its line, so the next definition still reads normally.

[Neovim support](editors/nvim/README.md) highlights programs, contracts and comments. For `bat` and Sublime Text, use [the Sublime syntax](editors/sublime/README.md).

### Unicode identifiers

Tessera reads UTF-8. Edition 1 names use Unicode 18.0.0 XID characters and
must be in NFC; `_xs` is a name, bare `_` is a wildcard, and `xs²` uses the
name `xs`. For a decomposed spelling such as `cafe` followed by a combining
acute accent, the error gives the replacement `café`. The language server
offers that spelling as a quick fix. Raw bidirectional controls are errors,
including in comments; write `\u{…}` inside a quoted literal when you need
one in the value.

`tessera check` and the language server warn about lookalike declarations in
the same scope. Latin `A` and Greek `Α` remain separate, case-sensitive
names. Source diagnostic columns count UTF-8 bytes; editor ranges use
UTF-16 positions in the original LF or CRLF buffer.

Decimal and hexadecimal integers support digit separators (`1_000`, `0x3_e8`).
Use them in sizes such as `take 0x3`, integer bounds such as
`Int[-0x80..0x7f]`, and array extents. Numeric array expressions also accept
decimal real literals such as `1.25e-3`. Integers in those expressions are
checked as signed 64-bit values before conversion to the array's real type.

The source tools recognize quoted text, Unicode runes, and multiline text
blocks. `#` inside a literal is content. In `f"…"` interpolation, braces
enclose any one-line expression (`{item.price}`, `{length(xs) + 1}`,
`{getOr(name, "none")}`), and `{{` and `}}` give literal braces. Quotes inside
the braces need no escape. There is no format after a colon, so format a value
before you interpolate it. Ordinary strings leave braces alone. For example,
`f"total {total}"` formats a public `Int`. Strings and runes appear as they
are; other values, including variants, records and errors, appear as
`tessera run` prints them. Files, tasks and other handles have no text form.
Interpolating a [classified value](TYPES.md#secret-types) is a type error.
The numeric evaluators do not execute text, rune or interpolation expressions.

In a raw string, `r"…"`, a backslash is an ordinary character: `r"\d+"` is the
same text as `"\\d+"`, and `r"C:\temp\"` ends with a backslash. It can stand
wherever an ordinary string can, `match` patterns included. It ends at the next
quote and has no way to contain one, so write text with a quote as `"…"`.
Braces are text too: there is no raw f-string. `r "…"`, with a space, still
calls your own function `r`.

## Run native tests

```sh
tessera test examples/native-tests.tes
tessera test . --json
tessera test --list .
tessera test --list . --json
```

`test` runs named unit tests, table rows and supported properties. `--list` shows case IDs without
running them. A package path selects all
its modules under `src/` and `tests/`, including modules the entry point
does not import. `PATH` defaults to `.`. A standalone file selects its own
suite. Dependency and nested package suites are excluded.

```tessera
total(xs) ← sum xs

test "total of a singleton"
  assert total([2]) = 2

test total
  "singleton": [2] ⇒ 2
  [1, 2, 3] ⇒ 6

property "sorting preserves length and valid prefix bounds"
  for xs : Vec Int n, k : Int
    requires 0 ≤ k ≤ n
    assert length(sort(xs)) = n
    assert k ≤ length(sort(xs))
```

Colocated cases can use private names in their module. In `tests/`, use
`use package (name)` or `use package as api` to access the library's exports;
dependency aliases and `std` also expose their public interfaces. External
suites can define their own helpers.

Case IDs contain the package-relative logical module (such as `src/lib` or
`tests/stats`), declaration kind and name, and, for tables, a quoted row
label or a one-based row number. A label follows the syntax `"label": args ⇒
expected` and must be unique in its table. Labels keep row IDs stable as
rows move; unlabeled IDs follow row order. Interpret IDs within a source
revision.

For a runnable example, see [native-tests.tes](examples/native-tests.tes).
`std.test.assertNear` accepts explicit absolute and relative tolerances;
`std.test.expectFailure` checks a failure class and optionally the declaration
where it arose, as in `expectFailure(Bounds, prefix, () ↦ prefix([]))`. The
classes are `Arithmetic`, `Bounds`, `Precondition`, `Postcondition` and
`PredicateEvaluation`. A failed assertion, compilation error or exhausted work budget
fails that case and sets the exit status to 1. Each case has a fresh budget.
Use `tessera test PATH --seed 123` to repeat a run. The runner aims for 100
valid trials. Exhausting the rejection budget makes a run inconclusive
and returns a nonzero exit status.
See [generation and replay](notes/language/systems.md#generation-and-evidence)
for the bounds and how to save a counterexample with `--public`.
Tests can use text, variants, records, options, results, sequences, maps and
helpers with type signatures or contracts:

```tessera
type Command ← Help | Open(String)

parse(word) : String → Result Command String ←
  if word = "" then Err("nothing to open") else Ok(Open(word))

test parse
  "a file": "a.csv" ⇒ Ok(Open("a.csv"))
  "nothing": "" ⇒ Err("nothing to open")
```

A failed comparison shows both values and its source line:

```text
FAIL src/lib::test "open"
  src/lib.tes:7: assertion was false: left Err("nothing to open"), right Ok(Open(""))
```

Put the expected value on the right, where a literal takes its type from the
left: `sizes(words) = [1, 2]` works when `sizes` returns a `Seq Int`.

Such cases run in the interpreter that `tessera run` uses; numeric cases
keep the integer-vector evaluator. The interpreted cases have no work budget
and are left out of coverage. A unit test cannot read files, print or use
any other provider.
Simulation is unavailable in this runner.

A property can also draw text, numbers, booleans, bytes, records, tuples,
options, results, sequences, sets, maps and variants, in any number and by any
type name:

```tessera
quoted(field) : String → String ← f"\"{field}\""

unquote(text) : String → String ←
  if length(text) > 2 then slice(1, length(text) - 1, text) else text

property "quoting can be undone"
  for field: String
    assert unquote(quoted(field)) = field
```

Inputs start small and grow. They favor empty values, limits, separators, quotes
and Unicode that often break parsers, and constants that appear in the program,
so a test of `--by` handling will try the word `--by`. A failure is reduced to a
smaller input that fails in the same place, and the report shows it:

```text
FAIL src/lib::property "quoting can be undone"
  fails for field = ""
  src/lib.tes:8: assertion was false: left "\"\"", right ""
  1 draws; 1 valid; 0 rejected
```

`requires CONDITION` as the first line skips the inputs that do not meet it. An
`if` or `match` cannot hold an `assert`. For a condition that needs a binding,
write `assert not (CONDITION) or …`.

Up to 2,000 draws may miss `requires` before the run is inconclusive. A passing
run is evidence from 100 trials, not a proof. A property cannot draw an opaque
type: draw its parts and build it. `Vec` works only as `xs : Vec Int n, k : Int`,
which keeps the older generator; use `Seq` elsewhere. `tessera case property`
records only properties of that older kind.

Ordinary checks, runs, and builds omit test declarations and never load
external suites. Listing validates declaration structure and resolves module
references. It does not type-check or execute assertions, compare values,
or generate property inputs.

### Compare with given examples

`--examples FILE` calls one function on every example of a JSON file and
compares the results:

```json
[
  {"name": "two rooms", "input": "hall 3\nattic 12\n", "output": "hall     3\nattic   12"},
  {"input": "cellar 4", "output": "cellar   4"}
]
```

```sh
tessera test rooms.tes --examples cases.json
tessera test rooms.tes --examples cases.json --only total --json
```

- `input` is the argument in the form that `run` reads. A function with several
  parameters, or none, takes the list of its arguments.
- `output` is the text itself for a `String`. Other values are JSON in the form
  that `run` reads as an argument, such as `[1, 2]`, `{"name": "a"}`,
  `{"some": 1}` or `null` for an `Option`, and a list of pairs for a `Map`.
  Numbers must be equal, without a tolerance.
- For a function that returns a `Result`, `output` is the value in `Ok`.
  `{"err": …}` expects that error instead, and `{"ok": …}` names `Ok`.
- `name` is optional. `-` in place of the file reads stdin.

The function is `main`, or the one that `--only` names. It cannot use files,
printing or other effects. The program is compiled once and every example runs.
A failure shows where the texts differ. With `attic   13` in the first example:

```text
FAIL example 1 "two rooms"
  line 2 differs:
             1 | hall     3
    expected 2 | attic   13
    got      2 | attic   12
examples of main: 1 passed; 1 failed; test blocks not run: 2
```

If only the newline at the end, spaces at the ends of lines or the line endings
differ, the report says so. The first 20 failures are shown in full and the
others by number; `--json` gives all of them as data. The exit status is 1 if an
example or a property fails.

`--examples` also runs each `property` whose inputs have the same types as those
of the function, on inputs made by [varying the examples](#properties-on-varied-examples).
The last line counts the other `test` and `property` blocks, which it leaves out;
`tessera test rooms.tes` runs those.

Types that JSON cannot give, such as variants, are refused. So are a few
functions over `Vec` that only the evaluator for arrays can run (`bn-281ph`).

#### Properties on varied examples

A `property` over `input: String` draws random text, which a tool that reads a
small format nearly always refuses. The examples are inputs that it accepts. So
with `--examples`, such a property runs on 1,000 inputs made from them: lines
dropped, repeated, moved, added and mixed between examples; a word replaced by
another one of the examples or the program; a number changed by one, doubled, set
to zero or to a number near a constant of the program; and a few damaged lines.

```tessera
negative(result: Result String String) → Bool ← match result
  Ok(shown) → text.contains(shown, " -")
  Err(_) → false

property "no stock is negative"
  for input: String
    assert not(negative(main(input)))
```

A failure shows the input, reduced by lines, then words, then numbers, and what
the function returns for it:

```text
FAIL src/stock::property "no stock is negative"
  input:
    take nails 1
  main returns:
    nails -1
  stock.tes:30: assertion was false
branches that no input reached: stock.tes:16
examples of main: 2 passed; 0 failed; properties on 1000 varied inputs (seed 0): 0 passed; 1 failed
```

- The property stands in the file of the function. Outside a package, it can also
  stand in a file beside it that imports that file.
- `--seed N` selects other inputs (default 0), and `--inputs N` more or fewer.
- Without `--inputs`, the properties stop after 10 seconds together. All of them
  have run on the same inputs then, and the last line says how many:
  `properties on 212 of 1000 varied inputs (seed 0, stopped after 10 s; --inputs N runs all)`.
  With `--inputs N` there is no time limit.
- Numbers, times (`08:05`) and dates (`2024-03-04`) that grow from line to line in
  the examples do so in three quarters of the varied inputs too, so that a log
  stays valid when lines are added or moved. The rest can go backwards.
- At most a quarter of the inputs are ones that the function refuses with an
  `Err`, or whose result came up several times, unless too few others are found.
- An input that needs far more work than the examples is left out. Inputs of
  other types than text vary in their own shape, such as an item of a list.
- `branches that no input reached` lists arms of `if` and `match` that neither the
  examples nor the varied inputs used, at most five. An arm that is only a name,
  as in `else state`, is not listed.
- With `--json`, all of this is in the field `varied`.

A property that passes is evidence from these inputs, not a proof. Mistakes that
need two values in an exact relation, such as dates exactly 14 days apart, are
often missed: give an example for those.

### Benchmark a function

Declare a benchmark beside your tests. Its last line is what gets timed. The
lines above prepare the inputs and are not timed:

```text
bench "summarize 4,096 rows"
  rows ← sampleRows()
  summarize(rows)
```

```sh
tessera bench                    # every bench in the package
tessera bench --only summarize   # titles containing this text
tessera bench --save before      # keep these programs as a baseline
tessera bench --against before   # after an edit, compare with it
```

```text
src/summary::bench "summarize 4,096 rows"
  944 µs  (95% interval 936 µs to 979 µs)
  before: faster -15.2% (99% interval -19.0% to -11.4%), was 1.13 ms
```

- The time is that of the program that `tessera build` makes, so a bench uses the
  same backend: Cranelift, LLVM with `--release`, or what `--backend` or
  [`[build]` in `tessera.toml`](#build-a-pure-application-for-the-cpu) names. Only
  `--backend rust` needs `rustc`. If a native build cannot translate one of the
  benches, none is timed, and the message names it and what else you can do.
- Each benchmark is run in ten rounds. Every round starts a new process, warms up
  and times up to ten samples. The time is the median for one call.
- A call reads the inputs and leaves them as they are. A function that changes a
  value, as `seq.append(xs, ys)` does, has to copy `xs` here. Inside a program it
  can write to `xs` itself if nothing reads `xs` again, so there it can be faster
  than its bench says. With `--backend rust` each call has its own copy of the
  inputs, made outside the time.
- The call itself takes one or two nanoseconds, which are part of the time. So a
  function of less than about 20 ns is not measured well. Time many of its calls
  in one, for example with `map`.
- `--against` runs the saved programs again, taking turns with the new ones, so
  a slower or busier machine affects both. `faster` and `slower` mean the whole
  99% interval is on one side of zero. Expect about one false alarm in a hundred
  comparisons. If another backend built the saved programs, the report says so,
  because the difference then includes the change of backend.
- `noisy` means an interval is wider than 5% of the time. Close other programs or
  raise `--rounds`.
- Bind every input above the last line. The compiler may work out a call such as
  `add(2, 3)` in advance.
- `--csv FILE` writes one row per sample with columns `bench`, `round` and `ns`,
  which [tstat](examples/packages/tstat/README.md) can summarize. `--json` prints
  the report as JSON.

A benchmark must be pure, so it cannot read files or the clock. Baselines are
stored in `.tessera/bench` and only run on the machine that built them. `tessera
test` does not run benchmarks.

### Run integration tests with provider grants

Put provider-backed cases in a package's `tests/integration/` directory.
These files are excluded from the default, CI, mutation, and coverage suites.
They use the same public package and dependency imports as other external
tests. Run them explicitly:

```sh
tessera test --integration --list PATH
tessera test --integration PATH --grants FILE.toml --json
```

Execution requires an explicit grant file. Listing needs no grant file
and does not execute cases. An example grant file:

```toml
[grants]
reads = ["settings"]
writes = ["output"]
stdout = true
stderr = true
args = true
env = ["LANG"]

[files]
settings = "sample text"

[env]
LANG = "C"
```

Each named test and each table row gets fresh virtual files and empty
captured stdout and stderr streams. File names are exact keys, including
`./` if present. Use a top-level `args = [...]` for virtual arguments and
`[env]` for virtual environment values. Language code cannot access host
files, arguments, environment or streams. Fixture data does not grant access, and
omitted rights in `[grants]` deny access. The package and any reachable
dependency `[grants]` tables can only narrow the launcher grants. A denied
bare call fails the case; `tryReadText`, `tryWriteText`, `tryRename`,
`print`, and `printError` return `Err(Denied)` as a value, so a test can check that `isOk`
returns `false`. Rename requires write permission on both keys.

An integration run exits unsuccessfully if no case passes or if any case
fails, is unsupported or is inconclusive.
The integration runner uses the ordered scalar interpreter. Named cases
use local bindings and `assert` with a `Bool` condition. A failed assertion
stops that case before later operations; other cases continue. Helpers
can have type signatures and contracts, and can use variants. The runner does
not support integration properties, `std.test` intrinsics, ranked array programs, OS providers, or named simulation worlds. See the
[runnable fixture](tests/fixtures/native-integration/).

### Check local data round trips

```sh
tessera test --roundtrip --seed 71 --draws 256 --save-private campaign.json
tessera case roundtrip replay campaign.json 0
# After reviewing the selected input for public disclosure:
tessera case roundtrip promote campaign.json 0 --reviewed-public --to regression.json
tessera case roundtrip check regression.json
```

This campaign runs built-in pure CPU programs with synthetic byte sequences,
Unicode scalars, and fixed JSON argument examples. It independently checks exact
decoded values, encoded bytes, rune round trips, UTF-8 error byte offsets, and
typed input preconditions. It takes no Tessera source or sample data. The defaults
are seed 0 and 256 draws; draws must be between 1 and 4096. The JSON report gives
semantic-feature hit counts, retained cases, distinct reproduced mismatches and
unreproduced mismatches. A mismatch exits nonzero. Feature counts can overlap and
are not a source-code coverage percentage.

The report contains no seed or case values. `--save-private` creates an owner-only
file on Unix, without overwriting any existing path. Replay checks the recorded
original and, for a mismatch, its reduced input; indices are zero-based in
retention order. Before promotion, inspect the selected case in the private
file and confirm that its original or reduced input is safe to publish.
`--reviewed-public` records that decision. Promotion exports only the selected
input and schema information to a new file. After fixing a mismatch, run `check`
on the promoted fixture to verify that it passes its oracle.

### Generated interpreter plan tests

```sh
tessera test --plans --seed 71 --draws 256 --save disagreement.json
tessera case plans replay disagreement.json
```

The campaign generates small, typed, pure integer graphs with ordered results
and inputs that include empty vectors, ties, short prefixes and `Int` limits.
It runs the reference interpreter and forces each eligible prefix, rank or
distance rewrite separately. A plan blocked by an earlier checked error is
counted separately from an executed plan. The comparison checks result types,
extents and order, or the first error's node, class, operation and available
bound details. Contract-bearing graphs, other numeric policies, generated
backends and interactions between rewrites are outside the forced-plan campaign.

The separate `ordered_provider` report compares the ordered source evaluator
and lowered scalar interpreter on up to 32 draws. Each execution starts with
its own virtual filesystem and stdout. The comparison includes the ordered
read, write and print requests and their actual results, along with committed
file and stdout contents. Checked failures retain all preceding provider
calls; the report includes an arithmetic-failure witness when one is reached.
This path reports `no_eligible_optimization`: these are interpreter comparisons,
and they are excluded from the forced-rewrite totals.

On the first disagreement, the command exits unsuccessfully and prints the
case to stderr, or saves it to a new file with `--save`. The case records the
seed, draw, numeric policy, plan and outcomes. Reduction can remove graph
nodes and simplify input together; it keeps the same actually executed plan
and disagreement identity. Replay checks both the original and the reduced
case against their recorded outcomes. Ordered-provider cases also retain and
recheck both actual transcripts and committed state through reduction and
replay. A passing campaign is bounded evidence.

### Validate equality-pattern coverage

```sh
tessera test --plan-symmetry
```

For `frequencies → keysByCount(direction) → take quota`, the command compares
reference and forced-plan results on first-occurrence representatives. It also
executes both implementations on every input of lengths 0–5 over
`[Int.min, -1, 0, Int.max]`, for both directions and quotas 0–3, and checks
each implementation's outcome against its own relabelled representative.
Returned keys must transport in order; first checked errors and reported bounds
must stay the same under the mapping.

The JSON report lists individual discrepancy witnesses, tested property
counts and established coverage separately. Coverage is reported only when
both transport checks and all representative comparisons pass, and is limited
to the enumerated domain. An independent negative control breaks frequency
ties by key value: it passes every representative comparison but fails
injective relabeling. Other graphs and policies—including downstream checked
arithmetic on keys—cannot inherit the coverage.

### Check whether tests catch a mutation

```sh
tessera test --mutate examples/mutation-survives.tes --json
tessera test --mutate examples/mutation-killed.tes
```

Replacing `x × x` with `x + x` still returns 4 for `square(2)`. The second
suite tests `square(3)`: it expects 9 and the mutant returns 6.

`--mutate [PATH] [--json | --write]` requires a passing baseline of unit tests, table
rows and properties over typed values. It considers arithmetic operators,
comparisons, `and` and `or` in selected-package `src/`
definitions (or in the standalone file) that the baseline lowers. It
rebuilds affected cases from the same loaded sources, changing one source
operator and all its inlined copies per mutant. It preserves operands and
evaluation order, requires the same inferred result type, and runs each
case with a fresh work budget. It does not edit source files or load proof
receipts. A property runs on the inputs that seed 0 draws, up to 100 valid ones. Properties
that only the integer-vector evaluator runs are counted as exclusions.
Dependencies, contracts, operators written in a test and definitions that no
selected case lowers aren't mutated.

The replacements are addition ↔ subtraction, multiplication → addition,
division → multiplication, `=` ↔ `≠`, `<` ↔ `≤`, `>` ↔ `≥` and `and` ↔ `or`.
A surviving comparison usually means that no test uses the exact boundary.
Some survivors are harmless: in `if b < a then b else a`, `≤` gives the same
answer.

For each survivor, the command looks for an input that would show the change.
It calls the typed functions that reach the operator with both versions, tries
1,000 inputs for each, and then varies the inputs that came close:

```text
surviving src/arguments.tes:34:23 greater → greater_or_equal (6 affected cases)
  no test covers parse: words = ["", "a"]
    original: Err("usage: tstat summary FILE --by COLUMN --value COLUMN, or …")
    changed:  fails: slice 0..2 is out of bounds
```

Add `--write` to put these tests at the end of the file whose function they
call. Each test passes now and fails with the change it is for:

```tessera
# Unreviewed: no other test notices `≤` instead of `<` on line 68.
# This is the answer now. If it is right, delete this comment.
test "gaps case 1"
  assert gaps([⟨start: 0 ∥ end: 1⟩, ⟨start: 2 ∥ end: 3⟩]) = [⟨start: 1 ∥ end: 2⟩]
```

Review every answer: a test that records a mistake would protect it. One test
may cover several changes. A value with no literal, such as an opaque one,
cannot become a test, and the command says so. If nothing is
found, the report says how many inputs were tried and in how many the changed
operator gave another value. When that is common, the change is probably
harmless. When it never happened, the search says little. Neither is a proof.
Functions without a signature, and inputs of opaque types, are searched only
through callers.

The report gives separate outcomes:

| Outcome | Meaning |
| --- | --- |
| `killed` | At least one affected case fails against the mutant. |
| `surviving` | All affected cases pass; equivalence is unknown. |
| `proved_equivalent` | All affected cases pass and every changed typed occurrence satisfies a checked equivalence rule. The current rule covers integer `+ 0` ↔ `− 0` with a scalar literal zero. |
| `invalid` | The mutant cannot be built with the original typed graph interface. |
| `timed_out` | An affected case exhausts its deterministic work budget, and no case kills this mutant. |

The equivalence rule applies to the typed occurrences in this build;
it does not certify other specializations or backends. JSON identifies
the baseline source snapshot and each operator's relative file, one-based
line and zero-based, half-open UTF-8 byte columns. The command exits zero
when at least one mutant was built and every mutant was killed or proved
equivalent. An empty inventory or any other outcome exits nonzero.

### Generate tests from a spec

```sh
tessera test --spec examples/contract.tes
tessera test --spec examples/contract.tes --only smallest --json
```

`--spec` selects one local definition with a `spec` in the selected module
(the package entry module for a package path). Use `--only NAME` if the module
contains several specs. It runs the checked integer-vector graph using the
definition's own `requires` and `ensures` clauses. Missing implementations,
unsupported signatures or predicates, and helper contracts the linker cannot
establish are setup errors.

The bounded generator visits lengths 0 through 4 using `0, 1, -1, 2, Int.min,
Int.max` as elements. No `--seed` is needed. The report separates rejected
inputs, successful returns, and checked failures by class. Admitted inputs
that fail before returning from the body are counted as vacuous for the entry
guarantees. Each entry guarantee is checked on every body return, with its
source line and the first failing draw reported when applicable.

False guarantees and helper contract violations fail the suite. Checked
arithmetic and bounds failures are recorded; the suite can still pass when
there are successful returns and all exercised guarantees hold. No successful
returns, no guarantees, or a predicate evaluation failure without a witnessed
violation makes the suite inconclusive. Failed and inconclusive runs exit
nonzero. These tests do not change proof status.

### CI evidence and proof gates

```sh
tessera test --ci PATH --json
tessera test --ci PATH --prove --json > proof.json
tessera test --ci PATH --require-proof proof.json --json
tessera test --ci PATH --reuse-proof proof.json --json > updated-proof.json
```

`--ci` emits one `tessera.ci-evidence` JSON document (version `2`) and
accepts the native runner's `--seed`. It reports the source snapshot and
edition, actual CPU native test target, numerical policy, case and property
bounds, runtime assumptions, test outcomes, static entry conditions and
unresolved obligations separately from the proof status. CI fails when no
tests ran or any case failed, was inconclusive or was unsupported.

`--prove` checks the eligible local claims in the selected entry's linked
graph with Lean 4.36.0. A package uses `main`; a standalone module falls back
to its last executable declaration. An entry without eligible claims, a
reachable hole or an unsupported frontend cannot satisfy the proof gate.

`--require-proof` requires a matching receipt for every current application.
`--reuse-proof` imports the matching receipts and asks Lean to check only the
claims needed by the remaining applications. Both modes relink the entry
and rerun the native suite. The report lists the current `proof.applications`,
their statements, entry assumptions and dependency IDs, the receipts, and `reused`
and `checked` counts in application units. Two applications may use the same
theorem; Lean checks each outstanding statement once per run. Strict import
reports `stale` if any current application is uncovered and still returns
matching receipts. Superseded applications are dropped.

The suite snapshot is independent of the proof keys. Unrelated tests and
source locations can change while a receipt remains valid. Applications
bind checked graph inputs, the entry assumptions, relevant contract goals
and resolved transitive helper declarations. Editing a contributing helper
or rebinding its import can require a new receipt even when the statement
is unchanged. Dependencies are conservative at helper boundaries; a helper
that returns an existing graph slot can also affect later consumers of that
slot. Proof import requires the same Tessera build, admission policy and
identifiable local Lean installation. The tool identity includes the Lean
executable, full version and installed library file stamps. Use `--prove`
after changing the policy or toolchain, or to replace a version 1 report.

Use reports from a trusted producer and a trusted local toolchain. JSON
receipts do not carry kernel proof terms or signatures; import validates
their applicability and metadata.

The proof boundary is the selected Lean list-model claims, which can have
explicit hypotheses. Remaining runtime conditions and unresolved source
contracts stay visible even when a local claim is confirmed. Neither proof
mode certifies the executable or other execution targets. CI mode does not
collect coverage or run the separate spec or documentation suites.

### Review and publish a source patch

From a Git repository, create a dedicated publication ref from the commit
you want to review. Use a unified diff with `a/` and `b/` paths relative to
the repository root. Omit `--package` for a package at the repository root.
Inspection works without an installed policy. Publication requires a
policy and two detached Ed25519 signatures.

```sh
git update-ref refs/tessera/review/repair HEAD
tessera review change.diff --ref refs/tessera/review/repair --package app --simulate > review.json
```

Review stages the entire patch in a temporary Git index and resolves the
before and after trees separately. The `tessera.source-review` report includes
the changed paths and candidate tree,
the [semantic diff](#compare-package-behavior), CI evidence, and simulation
results with exact trial coordinates. Native test failures include the test
runner's counterexample when available; failed simulation trials include
their execution evidence.

#### Install the promotion policy

Run the publishing command in an operator-controlled Git repository with
trusted Tessera, Git, and Lean binaries and environment. Restrict direct
writes to the Git directory (including refs, config and objects) to the
operator or publishing service account. Authors submit the patch and
signature files as data. Running against an author's writable clone does
not enforce a publishing boundary.

The operator pins a direct commit at `refs/tessera/policy/repair`, paired
with `refs/tessera/review/repair`. The policy commit has two root blobs:
`policy.json` and `policy.sig`. The JSON has these fields:

```json
{
  "schema": "tessera.review-policy.v1",
  "reference": "refs/tessera/review/repair",
  "package": "app",
  "specification": "FULL_COMMIT_OID",
  "owner": "OWNER_RAW_PUBLIC_KEY_HEX",
  "author": "AUTHOR_RAW_PUBLIC_KEY_HEX",
  "approver": "APPROVER_RAW_PUBLIC_KEY_HEX"
}
```

Use `"."` for the root package. `specification` refers to the owner's chosen
baseline Git commit. Each key is 32 bytes written as 64 hex digits. The
operator verifies enrollment and assigns the keys to separate custodians.
The owner signs the exact JSON bytes; `policy.sig` is the raw 64-byte
signature. For Ed25519 PEM keys, one way to sign and install the policy is:

```sh
# Specification owner, in their own signing environment
openssl pkeyutl -sign -rawin -inkey owner.pem -in policy.json -out policy.sig

# Repository operator, after verifying enrollment and policy
baseline=$(jq -r '.specification' policy.json)
policy_blob=$(git hash-object -w policy.json)
signature_blob=$(git hash-object -w policy.sig)
tree=$(printf '100644 blob %s\tpolicy.json\n100644 blob %s\tpolicy.sig\n' "$policy_blob" "$signature_blob" | git mktree)
policy=$(git commit-tree "$tree" -p "$baseline" -m 'Install review policy')
git update-ref refs/tessera/policy/repair "$policy"
```

#### Attest and publish

After installing the policy, run the inspection again. A passing report
with publishable evidence includes `assurance.signing.author` and
`assurance.signing.approval`. Each signer signs the exact bytes of their
own field without a trailing newline. For example, in each signer's own
environment:

```sh
# Author
jq -j '.assurance.signing.author' review.json > author.txt
openssl pkeyutl -sign -rawin -inkey author.pem -in author.txt -out author.sig

# Approver, after verifying the author attestation and reviewing the evidence
jq -j '.assurance.signing.approval' review.json > approval.txt
openssl pkeyutl -sign -rawin -inkey approver.pem -in approval.txt -out approval.sig
```

An operator can supply `--attest author.sig` alone to regenerate the report
and verify authorship before sending it to the approver. To publish:

```sh
tessera review change.diff --ref refs/tessera/review/repair --package app --simulate \
  --attest author.sig --approve approval.sig
git show refs/tessera/review/repair
```

The gate runs the selected package's complete native unit, table and property
suite, checks the eligible Lean 4.36.0 claims of its CI entry, and explores
every simulation declared in that package's production sources, using the
declaring module's typed scalar `main`. `--simulate` authorizes virtual
providers only. Each scenario runs its first two seeds,
up to two declared fault masks and up to two schedules. By default the proof
policy checks proofs locally. For inspection, `--require-proof REPORT` requires
all current receipts from a CI report and `--reuse-proof REPORT` reuses
compatible receipts and checks remaining claims. These flags still run tests
and simulation. Publication requires local checking because caller-supplied
reports are outside the operator's trust boundary.

Both signatures bind the repository, publication ref, base commit, patch,
candidate tree, package snapshots, Tessera build, policy commit and proof
checker identity. Publication restages and rechecks the candidate. Git locks
and compares both refs in one transaction. Attestations are valid only for
the exact reviewed inputs; restoring those inputs can make old signatures
valid again. Use a new policy commit to revoke earlier attestations.
The published commit records the review ID and policy commit in its message.
Working tree files, the caller's index and checked-out branch are never used
as evidence or modified. A late publication conflict may leave Git objects
that no ref points to.

The gate compares existing source specifications from both the policy
baseline and current base against the candidate. It rejects changes to their
clauses, declared signatures, protected exports, and resolved contract and
type helpers (including transitive dependencies). This conservative
comparison can reject equivalent rewrites. Specification changes require
a separate operator-controlled transition. `assurance manifest` and
`assurance assumptions` inventory declared clauses; the review report
records the policy commit, baseline, keys and verification results.

This command accepts regular `.tes` source edits in one selected package.
Its local path dependencies must be committed in the same Git tree. Manifest,
lockfile, inline test and simulation declaration edits are rejected, and
external or Git dependencies are unsupported. Production helpers used by
checks can still change and remain part of the review. The gate does not
check reverse dependents outside the selected package, live integrations,
other targets, full behavior equivalence, or all schedules. It reports
failures without inventing a repair.

### Test coverage and changed sites

```sh
tessera test --coverage PATH
tessera test --coverage PATH --json --fail-under 90
tessera coverage --diff main PATH --json --fail-under 90
tessera coverage --diff main PATH --html coverage.html --lcov coverage.info
```

These commands run the native unit, table and property suite once on the
checked CPU test graph. `--seed N` also applies here. Reports show package-local
source lines reached during that run, function bodies entered after admission,
and runtime `requires` and `ensures` checks attempted. A line earns one hit per
test execution or property draw that reaches it, including a draw that sees a
checked failure there. A checked failure stops credit for work skipped later
in that execution. Excluded declarations, such as holes and signatures that
need another target, are visible in the raw denominator.

`coverage --diff REV` reads a local Git commit and counts only selected sites
in the current working sources, including untracked modules in the suite.
It uses package-relative file, owning definition, source role, and ordered
trivia-free rows. Ambiguous rows and candidates with changed context count
as changed. Removed sites are listed outside the current denominator. Renames
appear as removals and additions. The tool does not run tests at the baseline
or transfer evidence from it.

`--fail-under PERCENT` gates eligible current or changed **lines** using the
exact fraction, with up to two decimal places in the threshold. At 90%,
8/10 fails and 9/10 passes. A complete run with 0/0 is not applicable and
passes the coverage gate. No executions, failed, unsupported or inconclusive
tests, unavailable baseline source, or counter loss mean missing evidence and
fail the gate even when the reported fraction meets the threshold.

`--json` emits `tessera.test-coverage/1` with the source snapshot, runtime
build, bounds, site records and the threshold outcome. `--html FILE` exports
the human report. `--lcov FILE` exports eligible selected lines only, with no
function, contract, failure, target, exclusion, matching or completeness data.
Both exports are local files and refuse to overwrite existing paths. Test
coverage does not include individual expressions or branch arms, dependency
bodies, generated code, or provider-backed and device runs. A coverage gate
does not establish any proof claim.

For public integer fixtures, `tessera coverage --suggest PROGRAM --public-inputs`
accepts repeatable `--input FILE` baseline cases and optional `--json`. It
looks for unobserved `take` boundaries on the reference graph, executes
candidates, and tries shorter inputs while preserving newly observed hits and
the outcome class. With `examples/day1.tes` and baseline files containing
`1 1 2` and `1 2 3`, it proposes `1 2 3 4`. Each proposal is an input for
review; the command writes no fixtures. Remaining gaps may be unreachable or
outside the bounded search.

## Browse a public interface

`tessera exports PATH [--json] [--expanded]` lists the entry module's public
names. For a package path it prefers the library. `tessera reference PATH
[--expanded]` renders the same information as Markdown, with qualified
headings for public namespace members. Editor hover uses the same resolved
declarations, including the spelling at the cursor and the re-export chain.
Use `--expanded` to show structural aliases expanded in a signature. Public
signatures cannot expose private type aliases. For typed array programs,
expanded output also lists inferred result shapes, per-call shape bindings,
and any runtime shape checks.

The interface lists declared contracts, inferred input conditions where
available, possible effects and checked failures. Target eligibility means
the current code generator accepts the definition; it does not establish
that the toolchain or hardware can run it. A missing body is shown explicitly.
Definitions that depend on missing bodies have conditional evidence; public
views show visible dependency names and count inaccessible dependencies.
Source locators carry a snapshot digest. Editor navigation checks the exact
source bytes before using the recorded range. Markdown pages use package-relative
locations and are limited to 8 MiB. `--grant-source-links` adds links to
public declaration locators within the page, pinned to their source snapshot.

### Run parameterized opaque variants

The [opaque variant fixtures](tests/fixtures/opaque_variants) use a
generic `Box`, phantom currency and transaction-state arguments, and a
port factory that checks `1 ≤ n ≤ 65535` before returning a value. The
entry uses these types and factories through public re-exports.

```sh
variants=tests/fixtures/opaque_variants
printf '443\n' | tessera run "$variants/main.tes"
printf '0\n' | tessera run "$variants/main.tes"    # contains Err("port out of range")
tessera type "$variants/mixed_currency.tes"       # rejected: currencies differ
tessera type "$variants/committed_as_open.tes"    # rejected: expected Open
tessera type "$variants/private_constructor.tes" # rejected: constructor is private
```

See [parameterized opaque variants](TYPES.md#parameterized-opaque-variants)
for constructor inference, validation, and state typing.

### Choose encodings for shapes, join keys, and protocol states

Use a shared symbolic extent for a fixed-rank contraction. In
`Matrix F64 r k × Matrix F64 k 1 → Matrix F64 r 1`, both inner axes
must agree. An ordinary `Seq Int` shape descriptor is useful when sizes
are data; validate its rank, row count, row widths and weight length
before doing the arithmetic.

For joins, project keys explicitly. Two `Int` keys can type check even
when one is a receipt ID and the other is an order ID. Carry the domain
in the key type, for example `⟨order: Int⟩` and `⟨receipt: Int⟩`, so the
join can reject the wrong field. The example specializes a helper against
concrete records; it does not infer a table schema or a key relationship.

When the state is known at a call site, use an opaque `Transaction[state]`
with phantom `Open` and `Committed` types. When the state arrives as data,
match a value variant and return a checked error for an invalid transition.
The phantom argument checks the state of the value passed to `commit`.
It does not consume the original `Open` value.

```sh
kinds=tests/fixtures/parameter_kinds
printf '1 2 3 4 5 6\n' | tessera run "$kinds/shape-dense.tes" --dims r=2,k=2
printf '%s\n' '[[2,2],[[1,2],[3,4]],[5,6]]' | tessera run "$kinds/shape-list.tes"
tessera type "$kinds/shape-dense-mismatch.tes"          # conflicting inner extents
printf '%s\n' '[[{"id":{"order":1},"label":"one"}],[{"orderId":{"order":1},"paid":true,"receiptId":{"receipt":2}}]]' |
  tessera run "$kinds/join-structural-key.tes"
tessera type "$kinds/join-structural-key-mismatch.tes"   # incompatible key labels
printf '7\n' | tessera run "$kinds/protocol-typed.tes"
tessera type "$kinds/protocol-state-mismatch.tes"       # expected Open, got Committed
```

See the [target matrix](notes/language/capability-matrix.md#shape-join-and-protocol-encodings)
and the [evaluation](notes/investigations/bn-v0u5/report.md).

### Update a field across record shapes

Put a base record before the first `∥`:

```tessera
bump(row) ← ⟨row ∥ price: row.price + 1⟩
```

Call `bump` with `⟨price: 10 ∥ label: "sale"⟩` or
`⟨active: true ∥ price: 12⟩`. Both results retain their own field order,
labels and types. The compiler checks each use against its concrete input
and rejects a missing field, duplicate replacement or incompatible value.
Use another `∥` to replace more fields in the same expression.

Run the [example](examples/record-update.tes) with a typed scalar entry:

```sh
printf '10\n' | tessera run examples/record-update.tes
tessera check examples/record-update.tes --no-lean
```

This syntax is available in the CPU scalar interpreter and in native CPU
builds of supported scalar entries. See [record types](TYPES.md#records-and-tuples)
for the row inference and visibility rules.

### Keep rows, masks, and optimizer state aligned

Import `std.origin`. `withRows(rows, callback)` binds a fresh origin for each
load, even when two loads contain exactly the same values. Inside the callback,
`project(f, rows)` and `mask(predicate, rows)` walk the same rows in order and
keep their origin. `select(mask, rows, callback)` takes only a mask from those
rows and gives the callback a new origin for the selected rows. Select whole
rows before taking columns so one decision is applied to every column.
`zipAligned(left, right)` pairs projections of the same origin; `values(rows)`
returns an ordinary sequence. `join(left, right, callback)` inner-joins rows
of `(key, value)` into `(key, leftValue, rightValue)` with a fresh origin.
Duplicate keys produce all matches in left-row order, then right-row order.
Keys must be hashable and have the same type.

`withParameters(parameters, callback)` introduces a parameter origin.
`state(init, parameters)` initializes one state value per parameter, and
`pairState(state, parameters)` checks the origin before pairing. Scoped values
may be passed to helper calls but cannot be returned from their owning
callback, including inside a record, collection or variant. Origin callbacks
cannot schedule tasks. Row scopes can also use standalone CPU lowering.

```sh
origins=tests/fixtures/scoped_origins
printf '%s\n' '[[[2,"two"],[-1,"minus"],[4,"four"]],[5,3]]' | tessera run "$origins/aligned.tes"
tessera type "$origins/foreign_mask.tes"    # rejected even at equal lengths
tessera type "$origins/foreign_state.tes"   # rejected even at equal lengths
tessera type "$origins/escape.tes"          # rejected inside a wrapped return
```

### Project, filter, join, and aggregate tables

`std.table` operates on typed rows in a `withRows(sequence, callback)` scope.
Use `project(f, rows)` to select or compute fields. It keeps the row origin
and emits one output per input in order. Use `zipAligned(left, right)` to
pair projections from that origin, or `values(rows)` to leave the scope
with an ordinary sequence.

| Operation | Result rows and order |
|---|---|
| `filterRows(predicate, rows, callback)` | One decision per row, in input order. Keeps matching rows in that order. `mask` and `select` are available when a decision needs to be reused on aligned projections. |
| `innerJoin(left, right, callback)` | `(key, leftValue, rightValue)` for every match, in left-row order and then right-row order. Rows with no match are dropped. |
| `leftJoin(left, right, callback)` | `(key, leftValue, Some(rightValue))` for every match in the same order. Each unmatched left row yields `(key, leftValue, None)` in its place. |
| `groupAggregate(keyOf, step, seed, rows, callback)` | One `(key, aggregate)` per distinct key, in order of first appearance. After extracting keys in input order, folds each group in row order with `step(accumulator, row)`, starting from `seed` for each group. |

Filter, join and aggregate result callbacks each receive a fresh origin. Input
masks cannot be applied to those results, even at equal lengths. Joins
take scoped `(key, value)` rows; use `project` to construct them from
records. Key domains must agree (integer ranges may widen). Hashable keys
are `Int`, `I64`, `U8`, `Bool`, `Rune`, `String`, `Bytes`, and tuples, records, sequences
and variants of hashable parts. Floating-point and `Option` keys are rejected; decide
explicitly how to handle absent keys before the join. Payloads may be
optional: `Some(None)` from a left join means a matching right row whose
payload was absent.

No uniqueness is assumed for join keys. A left row matching `k` right
rows produces `k` inner-join rows and `max(1, k)` left-join rows.
With `L` left and `R` right rows, the upper bounds are `L × R`
and `L × max(1, R)`, respectively. Filter and grouped aggregate emit
at most one row per input row, and both return empty rows on empty input.
These are cardinality bounds; both joins materialize their outputs and
have no caller-supplied row budget.

`tessera plan --explain` shows where the interpreter pushes selection into the ordered
predicate scan: when the mask is used once, immediately selects the same
rows, and the predicate has no effects, Tessera emits the selected rows
without allocating a Boolean mask. The predicate still runs once per
row in source order, and the result callback still receives a fresh
origin after all decisions succeed. Reused masks and masks applied to a
separate aligned projection stay materialized. Tessera does not move a
filter across a projection, join or group fold; doing so could drop
failures or change left-join misses.

Joins index the right side and retain its within-key order. For a small
bounded `Int` key type, the planner can use a dense index with `width + 1`
offsets and `R` row positions (machine words). At runtime it requires
`width ≤ max(64, 4 × R)` and at most 1 MiB of index buffers; if the
domain is unsuitable or the buffers cannot be reserved, it uses the hash
index. The hash index uses memory proportional to the right input and
has no separate fixed budget. The 1 MiB limit does not include inputs
or output rows. Duplicate keys can still make the output much larger
than either input.

```sh
printf '%s\n' '[[{"key":2,"label":"sale","active":true}],[{"key":2,"text":null}]]' |
  tessera run tests/fixtures/relational-table.tes
tessera plan tests/fixtures/relational-table.tes --explain
tessera plan tests/fixtures/relational-table.tes --explain --no-data-opt
tessera type tests/fixtures/backends/table-key-mismatch.tes
tessera type tests/fixtures/backends/table-null-key.tes
tessera type tests/fixtures/backends/table-stale-mask.tes
```

Pure table pipelines with supported scalar callbacks can also be built as
standalone CPU binaries. They keep runtime origin checks and materialize
the predicate mask before selection. The [event ingestion example](examples/ingest-events.tes)
filters rejected readings, joins readings to sites, groups them in first-seen
order, and computes per-site running and final totals:

```sh
tessera build examples/ingest-events.tes -o ingest-events --dependency-inventory
printf '%s\n' '[[{"device":"a","amount":2,"accepted":true},{"device":"a","amount":4,"accepted":true}],[["a","west"]]]' |
  ./ingest-events
# ⟨result: ⟨sites: ["west"] ∥ offsets: [0, 2] ∥ running: [2, 6] ∥ totals: [6]⟩⟩
```

The executable reads the JSON argument array on standard input. It needs
no interpreter, CUDA, or external service. Applications that also use
supported host operations use the ordered CPU launcher and its normal grant
checks. Parameter/state scopes and provider-backed tenant restore remain
interpreter-only. Native builds do not add execution-contract metering to
table operations. See the
[target matrix](notes/language/capability-matrix.md#typed-tables).

### Restore a persisted tenant ID

Persist the ordinary `String` returned by `origin.tenantId(tenant)`.
`origin.restoreTenant(storedId, callback)` checks the ID against all bound
grant layers and asks a trusted Rust `EffectProvider::validate_tenant` to
confirm it is still active. Only then does it pass a new scoped tenant value
to the callback and wrap the callback's value in `Ok`. The host should use
stable, non-recycled IDs. A stored string carries no authority; revalidation
runs on every restore.
A denied grant or a modeled registry error is returned as `Err(IOError)`;
missing provider support is a preflight failure.

For a complete provider-backed example, run
`cargo test --locked --offline --test scoped_origins restore_revalidates`.
The default CLI launcher does not supply a registry. Other protected
operations still need their own grants.

### Derive a public record codec

Add an indented `codec VERSION` after a public record type alias. The
version is a positive 32-bit integer and is independent of the package
version and language edition.

```tessera
pub type Reading ← ⟨id: Int ∥ active: Bool⟩
  codec 1
```

```sh
printf '%s\n' '{"active":true,"id":7}' | tessera codec encode readings.tes Reading
# [1,[["id",7],["active",true]]]
printf '%s\n' '[1,[["id",7],["active",true]]]' | tessera codec decode readings.tes Reading
# {"active":true,"id":7}
```

The optional last argument to either command is an input file (`-` for
stdin). Input is limited to 8 MiB. Select re-exported types by their public
names, including namespace paths. `exports --json` exposes the ordered schema
and declaration spans; `exports` and `reference` show the version and layout.

`ordered-json/1` encodes the version and payload as a two-element JSON
array. The payload for each record is an array of `[field name, value]`
pairs in declaration order. Logical input and decoded output use JSON
objects for records. Tuples use JSON arrays; `Unit` uses `null`. Supported
leaves are `Int` and `I64` (both signed 64-bit), `U8`, finite `F64`, `Bool`, and `String`.
Encoding rejects duplicate, missing and extra fields. Decoding requires
the exact version, field names, order, and value types.

The derivation follows public transparent aliases and rejects private
type paths, opaque and unsupported nominal types, and `Secret`, including
inside nested fields. A failure identifies the source type and the codec
request. Derivation and reference rendering only read declarations. The
CLI codec transforms explicit input; it never runs the program.

### Ingest and migrate records with `std.schema`

In a typed CPU entry, a declaration with `codec VERSION` also supplies a
revision descriptor. Call the type name with no arguments, such as `Reading()`,
to pass its version and derived record layout to `std.schema`. The descriptor
keeps its defining version and layout through imports and re-exports.

```tessera
use std.schema

pub type ReadingV1 ← ⟨id: Int ∥ active: Bool⟩
  codec 1

pub type ReadingV2 ← ⟨id: Int ∥ active: Bool ∥ source: String⟩
  codec 2

upgrade(old) : ReadingV1 → Result ReadingV2 String ←
  valid ← schema.validate(row ↦ row.id > 0, old)?
  Ok(⟨id: valid.id ∥ active: valid.active ∥ source: "legacy"⟩)

main(wire) : String → Result ReadingV2 String ←
  updated ← schema.migrate(ReadingV1(), ReadingV2(), upgrade, wire)?
  schema.parse(ReadingV2(), updated)
```

| Operation | Behavior |
|---|---|
| `version(revision)` | Get the declared version. |
| `wireVersion(wire)` | Read the version in a complete `ordered-json/1` envelope. Matching the version alone does not validate the payload. |
| `ingest(revision, json)` | Decode a logical JSON object to the record type. Reject duplicate, missing, and unknown fields. |
| `parse(revision, wire)` | Decode a wire document with exactly the declared version, labels, order, and types. |
| `print(revision, value)` | Print the versioned wire form. A value with an incompatible record type is a type error. |
| `validate(predicate, value)` | Run a Boolean predicate on a decoded or constructed value; return the value or `Err("schema predicate failed")`. |
| `compare(old, next)` | Report both versions, exact structural `sameLayout`, and `directlyReadable` (same version and layout). This does not compare application predicates. |
| `migrate(old, next, convert, wire)` | Require an increasing version, decode with the old revision, apply a conversion returning `Result NewRecord String`, and print with the new revision. |
| `roundTrip(revision, value)` | Execute `parse(revision, print(revision, value)) = Ok(value)` for a sample. This is a check, not a proof. |

Retain old declarations alongside new revisions. Supply defaults in the
conversion, as with `"legacy"` above. Neither parser fills missing fields,
overwrites duplicate fields, or drops unknown fields. A failed migration
returns an error and no replacement wire. Callers choose which revisions and
migrations to admit, and when to replace stored data. Use `wireVersion` for
dispatch if needed, then validate the selected layout.

The [versioned ingestion fixture](tests/fixtures/versioned-schema.tes) uses
the [frozen revision 3 wire](tests/fixtures/codec_record_v3.json) and tests an
added field, a reordered layout, and a rejected migration:

```sh
printf '%s\n' '["[3,[[\"last\",-7],[\"first\",[[\"active\",true],[\"note\",\"hello\"]]],[\"point\",[2.5,null]]]]","{\"last\":-7,\"first\":{\"active\":true,\"note\":\"hello\"},\"point\":[2.5,null]}"]' > schema-input.json
tessera run tests/fixtures/versioned-schema.tes schema-input.json
tessera build tests/fixtures/versioned-schema.tes --target cpu -o schema-ingest
./schema-ingest < schema-input.json
tessera type tests/fixtures/schema-layout-error.tes
```

The interpreter and standalone CPU use the same application codec and accept
the CLI's `ordered-json/1` format. Equivalent finite reals may use different
decimal spellings across the library and CLI. Schema reads take one complete
Unicode document (up to 8 MiB and 65,536 JSON values); printing is limited to
8 MiB. The supported types are the public record codec types listed above.
The wire identifies the revision and layout, so an application that stores
multiple schema families must track the family separately. The library does
not perform storage updates or register durable workflow revisions. See the
[target matrix](notes/language/capability-matrix.md#versioned-schema-probes).

#### Deploy a streaming ingestion report

[`ingestion-report.tes`](examples/ingestion-report.tes) reads a bounded
JSON Lines device registry and a stream of binary-framed events. Build it
on x86-64 GNU/Linux and copy the binary and data to a compatible CPU host
with the loader, libraries and directory provider listed in the inventory.

```sh
tessera build examples/ingestion-report.tes -o target/ingestion-report \
  --dependency-inventory > target/ingestion-deps.json
python3 performance/ingestion/report.py fixture target/ingest-good positive
python3 performance/ingestion/report.py fixture target/ingest-bad negative
target/ingestion-report --fs-root=target/ingest-good \
  --read=registry.jsonl --read=events.frames </dev/null
# ⟨result: Ok(⟨rows: 5 ∥ migrated: 2 ∥ matched: 6 ∥ sites: [("west", 6), ("east", 12)]⟩)⟩
target/ingestion-report --json --fs-root=target/ingest-bad \
  --read=registry.jsonl --read=events.frames </dev/null
# Exit 1, empty stdout: event row 2: schema predicate failed
```

Each event has a two-byte unsigned big-endian length (1–4096 bytes),
followed by one UTF-8 payload. A `C` marker selects the current logical JSON
record; `L` selects a revision-1 ordered-JSON record. The explicit migration
renames `cents` to `amount` and marks legacy events accepted. Validation
requires 1–32 Unicode scalars per name and an integer amount in `0..1000000`.
The first bad frame, UTF-8 sequence, schema, or predicate stops the run;
event row numbers start at one. No partial report is emitted.

The registry is limited to 8 KiB and 64 rows. The application accepts at most
1,000,000 events and keeps at most 64 events per join batch. The inner join
skips unmatched devices and keeps every registry match, including duplicates.
Only accepted events join. A segmented reduction sums the matched amounts,
and the report preserves first matched site appearance across batches.
Empty inputs are valid. The binary reads regular files with exact grants;
neither data file can be written through this entry.

Run both deployment gates on a Linux host with bubblewrap and unprivileged
namespaces:

```sh
cargo test --offline --locked -j2 --test native_deployment heterogeneous_report \
  -- --include-ignored
```

The gates inherit a 32 MiB Linux address-space cap and process an event
file larger than that cap. See the [measurement report](notes/investigations/bn-1gvi/report.md)
for reproducible timings and peak RSS. Frame and batch limits belong to this
example; the native runtime does not promise a general memory meter.

### Check and publish reference examples

```sh
tessera test --doc PATH --json > evidence.json
tessera reference PATH --evidence evidence.json
tessera test --doc PATH --publish reference.md --grant-destination reference.md
```

A reference preview prints Markdown to stdout. It never runs examples.
Prose from public documentation is rendered as plain text; aliases are
searchable by their qualified public names. An optional local evidence
report displays the results of a prior run. Changes to the selected
source, resolved dependencies, execution model or toolchain make those
results stale. Preview only reports from a trusted source: the renderer checks
the snapshot, fence outcomes and totals but cannot authenticate the report.
Example checks are illustrative evidence and do not change
the proof status of the declaration.

Under `##` documentation comments, a `tes` fence can contain one
assertion-based native test. A `tes usage` fence instead contains a table
targeting a public callable, imported through `package`. For example:

````text
## ```tes usage
## use package (total)
## test total
##   [2, 3] ⇒ 5
## ```
````

The reference labels these as expected rows. Native tables outside public
documentation stay private. Doc tests use an isolated consumer with no
host grants. Use `tes compile-fail CLASS` for a required diagnostic, or
`tes illustration` for unchecked snippets. Failed examples report a
diagnostic class or a fixed failure category without runtime values.

Local publication is part of the explicit `test --doc` command. It
requires the same exact local path in `--publish` and `--grant-destination`,
and writes a new file only after all mandatory checks pass against the
current snapshot. It does not overwrite an existing file. The preview
report is for display; publication obtains its own check results.

### Review API changes

```sh
tessera api-diff old-library new-library
tessera api-diff old-library new-library --consumer application
```

Pass two module files or packages. The JSON report compares public paths,
expanded and inferred signatures, ordered record fields, precision, contracts,
effects, checked failures, implementation status and code generation targets.
It compares public variant cases and resolved constructor payload types.
Opaque representations stay private.
It also flags changes to selected explicit numeric operations in reachable
bodies. It ignores package version labels, comments and whitespace.

For public types with a derived codec, the report compares `codec_format`,
`codec_version`, and `codec_layout`. A renamed, reordered, added, removed,
or retyped field changes the wire layout, including in nested records.
Schema version changes are potentially breaking even when the layout and
package version stay the same. Codec comparisons ignore declaration spans
and transparent alias spellings.

`--consumer` loads the application's production modules against the old
library. The same old files must be reachable. Review candidate import and
reference sites by one-based line and UTF-8 byte column. Adding an export
can collide with an existing binding under `(*)`, even if the old wildcard
imported no names. Multiple public aliases may point to the same call sites.
For type-checked scalar bodies, `match_non_exhaustive` marks a match whose
unguarded patterns leave a new case uncovered, and `match_removed_case`
marks an arm that names a removed case. This follows resolved constructors
through imports and re-exports, including nested patterns. A catch-all can
cover an addition; it does not preserve references to a removed constructor.
`match_unreachable_arm` marks an arm made redundant by a case removal.

`evidence_required` flags new promises and removed assumptions, including
clause replacements. The comparison is structural: it does not decide logical
implication, compare arbitrary bodies, recompile the consumer against the
new library or infer wire formats implemented by library code. Match review
covers changes to case names, skips uncheckable bodies, and does not predict
the effect of changed payload types on coverage. An empty `changes` array
gives no behavioral guarantee.
Exit status records whether the review ran successfully.

### Compare package behavior

```sh
tessera semantic-diff tests/fixtures/semantic-diff/before tests/fixtures/semantic-diff/after
```

Pass two resolved package snapshots. To review how a library change
affects an application, pass the before and after application packages
with each snapshot wired to its corresponding dependencies. The command
scans production modules in the selected package, including modules
outside its entry, and the dependency modules they load. It selects the
library as the public interface when a package has both a library and a
main. The JSON report includes:

- Public API facts and re-exports that resolve to a different declaration.
  A unique, same-module match with the same normalized declaration and
  resolved dependencies is reported as a rename candidate. The old
  export can still break callers if the old spelling is gone.
- Changed declarations and affected callers, with the before and after
  resolved reference sites, declared and inferred contract facts,
  inferred capabilities and checked-failure classes, and derived codec
  schemas. Reference locations use package-relative paths and one-based
  lines and UTF-8 byte columns. Package authority changes are reported
  separately from inferred capabilities.
- Available checked plan summaries and before/after diagnostics. The
  integer planner reports shared slots. Primitive and potential failure
  sites are listed in compiler slot order, which does not predict the
  first runtime failure on an input. An unavailable plan remains unknown.
  `suspension_changed` identifies changes in `noSuspend` constraints,
  possible suspension reasons and latent stream pulls. Absent facts are unknown.
- Before and after snapshot IDs, and evidence that needs rechecking when
  source provenance, a declaration, its authority, or its dependencies
  change. A formatting-only edit may change a snapshot without changing
  behavior facts. Recheck entries identify possible obligations, not
  stored proofs or their validity.

This is a static review. It does not run providers, tests, or proofs.
The command exits nonzero if a snapshot cannot be resolved, with the
failing side identified. Otherwise, read the report even on success:
it can contain changed behavior or a diagnostic that blocks checking.
For callers staging changes in memory, `modules::semantic_diff::compare`
accepts resolved `Project` values and returns the same snapshot IDs.
Use `load_with_overlays` for staged edits to existing source files and
a separate package directory when staging additions, deletions or
manifest edits.
`SnapshotId::of` can check a fresh resolution before approval is used;
the ID covers observed production sources and resolved configuration.
Atomic patch application and checks of other files are the caller's
responsibility.

### Preview an edition migration

```sh
tessera migrate my-package --to 1 > edition.patch
tessera migrate my-package --to 1 --verify edition.patch
git -C my-package apply --check "$PWD/edition.patch"
```

Select a package directory, its `tessera.toml`, or a standalone `.tes` file
using module syntax.
Edition `1` is the only supported target. The preview makes an implicit package
edition explicit and formats the package's `.tes` sources and local test
modules. It also replaces names that this toolchain renamed: the type `Real` is
now `F64`, and `toReal`, `parseReal`, `uniformReal`, `uniformRealAt`,
`moduloReal`, `remainderReal` and `decimalReal` end in `F64` instead. The types
`Byte` and `UInt8` are now `U8`, and `toByte` is `toU8`. A file
that declares its own type or constructor called `Real` is left for you to
rename. Standalone files have no manifest to update. Dependencies retain their
own editions and are resolved from local paths or the existing Git lock and
cache.

The candidate is resolved in memory. Tessera compares expanded public
interfaces, runs documentation examples on the selected public interface
and runs native tests. It uses the same type and graph checks as `tessera check`.
If there are supported proof obligations, it requires Lean 4.36.0 and checks
them without using the disk cache. A structural interface change, ambiguous
edit, failed check, or stale input prevents the command from emitting a patch.
The validation summary goes to stderr. This covers the cases and proof sites
Tessera can check; it does not establish equivalence for every input or backend.

The patch paths are relative to the package root or the standalone file's
directory. Review the hunks, and use `--verify` immediately before applying
from that directory. `--verify` checks the exact patch, including its inputs
and Tessera toolchain identity, and reruns validation. The command never
applies the patch. A preview with no changes has a header but no hunks to apply.

### Test public documentation examples

`tessera test --doc [PATH] [--json]` runs `tes` fences in `##` documentation
on the selected public interface. A package path selects its library. Each
defining fence runs once, even when several aliases expose it.

````tessera
## Add the numbers in a supplied batch.
## ```tes
## use package (total as addBatch)
## test "add a batch"
##   fixture ← [2, 4]
##   assert addBatch(fixture) = 6
## ```
pub total(xs) ← sum xs
````

Each fence runs as an isolated external consumer. Import `package` for the
selected module's public interface or `std` for standard modules. Include
one named native test with an assertion. Supply in-memory fixture values to
pure APIs. Host access is denied; simulated host providers are unavailable.

Mark fragments `tes illustration` to skip them. Use `tes compile-fail CLASS`
to require a diagnostic: `syntax` for parsing, `import` for a failed `use`,
`name` for an unknown binding, `private` for a private namespace member,
`capability` for a host operation or `compile` for a lowering error in the
example. A different class or an unexpected pass fails the suite. Use
`expectFailure` for checked runtime failures.

Reports give outcomes, diagnostic classes and original lines while withholding
labels, source text, runtime values and raw diagnostics. JSON includes a
snapshot of loaded sources, entry and runner environment. Rerun after edits;
`tessera reference` renders documentation without running examples.

## Traverse and update state in order

Use `fold(step, seed, xs)` for a final state and `scan(step, seed, xs)` for
the `Seq` of states after each item. A step takes `(state, item)`; on dense
arrays, each item is a cell along the leading axis.

```tessera
add(total, item) ← total + item

main(xs) : Seq Int → Seq Int ← xs → scan(add, 0)
```

Run with `printf '[[2,3]]' | tessera run prefixes.tes` to get `[2, 5]`.
On empty input a fold returns its seed and a scan returns `[]`.

The seed can be `None()`, `Ok(0)` or a tuple that contains one. Tessera takes
the rest of its type from what the step returns:

```tessera
larger(best, x) ← match best
  None → Some(x)
  Some(b) → if x > b then Some(x) else Some(b)

main(xs) : Seq Int → Int ← getOr(fold(larger, None(), xs), 0)
```

`getOr(value, fallback)` returns the value inside `Some` or `Ok`, and the
fallback for `None` or `Err`. Both arguments are always evaluated.

- `foldWhile(step, seed, xs)` takes a step returning `Continue(state)` to
  advance or `Stop(state)` to return immediately. A typed step can declare
  `Transition S` as its result for state type `S`. `Stop` needs the state's
  type here, because the state is also the result if no step stops.
- `iterate(step, count, seed)` takes a unary step and a nonnegative `Int`
  count; zero returns the seed. The step must preserve the state type in
  all four operations. Use a named helper, a scoped lambda, or a partial
  application with the required remaining arguments.
- `for item in xs` runs an indented `Unit` body for each item and returns
  `()`. The item is local to the body. A standalone `for` can precede
  another statement in a suite.

Pure repetitions also compile in standalone CPU builds. `tessera type` and
`tessera plan --explain` show the repeated region; `tessera inspect` shows
its executed steps. Both pure and provider-backed loops stop at the first
checked failure. Effects already committed by earlier steps remain visible.
A repetition's input collection or count must be public: the number of
steps or effects can reveal its value. Wrapping a `Secret` state in
`Continue` or `Stop` preserves its classification; `foldWhile` cannot
branch on a classified transition.

### Write ranges and build lists

`a..<b` is the `Seq Int` from `a` up to but not including `b`, and `a..=b`
includes `b`. If an end is an `I64`, the result is a `Seq I64`. Both are empty
if the end lies before the start. The ends can be any `Int` or `I64`
expressions: `1..=n + 1` ends at `n + 1`, and
`0..<n → map(i ↦ i × 2)` maps the whole range. Plain `a..b` is an error in an
expression, because languages disagree on whether it includes `b`.

`tessera run` keeps a range as its first number and its length. Loops such as
`fold` and `foldWhile`, `length`, indexing, `slice` and `contains` use it
directly, so `0..<9000000000000000000` costs nothing until a loop walks it.
`map`, `scan`, `sort`, printing and joining lists make a list. If that list
would have more than 67,108,864 items (3 GB), the program stops first with a
`resource_limit` failure that names the range.

In a list, `..xs` inserts the items of a sequence, any number of times and at
any place:

```tessera
main(xs: Seq Int) → Seq Int ← [0, ..xs, ..1..=3, 9]
```

For `[5]` this gives `[0, 5, 1, 2, 3, 9]`. Neither form needs an import. They
have the same results, cost and failures as `range` and `append` in `std.seq`,
which also work as function values.

### Transform sequences and ordered collections

`reverse(xs)` and `sort(xs)` are built in and accept a `Seq` or a `Vec`. A list
literal becomes a `Seq` where the other branch of an `if` or `match` is one, so
`seq.append(xs, [1])` and `[..xs, 1]` work.

Import `std.seq` for strict sequence transforms. Indexes start at zero.
Callbacks run in the documented order and stop at the first checked
failure.

| Helper | Result |
|---|---|
| `mapIndexed(mapper, xs)` | Calls `mapper(index, item)` once per item, in input order. |
| `get(index, xs)` / `set(index, value, xs)` | Returns `Some(item)` or `Some(updatedSequence)` for a valid index; negative and out-of-range indexes return `None`. |
| `partition(test, xs)` | Returns `(matching, other)` in original order on both sides. Calls `test` once per item. |
| `zip(left, right)` | Returns `Ok(pairs)` for equal lengths or `Err((leftLength, rightLength))`. |
| `zipShortest(left, right)` | Pairs corresponding items up to the shorter length. |
| `interleave(left, right)` | Alternates left then right, then appends the longer input's unpaired tail. The inputs have the same element type. |
| `windows(width, xs)` | Returns `Ok` with each full window, advancing one item at a time. A width greater than the input length produces `Ok([])`. |
| `chunks(width, xs)` | Returns `Ok` with disjoint chunks, keeping any final short chunk. |
| `scanAfter(step, seed, xs)` / `scanWithSeed(step, seed, xs)` | Emits successive fold states. `scanAfter` excludes the seed; `scanWithSeed` includes it first. |
| `any(test, xs)` / `all(test, xs)` | Whether some or every item passes. Stops as soon as the answer is known. On empty input `any` is false and `all` is true. |
| `contains(value, xs)` | Whether an item equals `value`. For many lookups, build a set. |
| `find(test, xs)` | `Some` of the first item that passes, or `None`. |
| `min(xs)` / `max(xs)` | `Some` of the smallest or largest item, or `None` for empty input. For two numbers, use `std.math`. |
| `first(xs)` / `last(xs)` | `Some(item)`, or `None` for empty input. |
| `take(count, xs)` / `drop(count, xs)` | The first `count` items, or the others. A count beyond either end is moved to that end. |
| `flatMap(mapper, xs)` | Maps each item to a sequence and joins the results. |
| `findMap(mapper, xs)` | The first `Some` that `mapper` returns, or `None`. |
| `chunkBy(key, xs)` | Neighboring items with the same key, as `(key, items)`. Splits text into runs: `seq.chunkBy(kindOf, toRunes(text))`. |
| `takeWhile(test, xs)` / `dropWhile(test, xs)` | The items before, or from, the first that does not pass. `countWhile` returns how many there are. |
| `distinctBy(key, xs)` | The items with a key that no earlier item has. |
| `minBy(key, xs)` / `maxBy(key, xs)` | The first item with the smallest or largest key, or `None`. |
| `count(test, xs)` | How many items pass. |
| `indexOf(value, xs)` / `findIndex(test, xs)` | The offset of the first equal or passing item, or `None`. |
| `dropLast(count, xs)` / `takeLast(count, xs)` | All but the last items, or only those. |
| `dropLastWhile(test, xs)` | The items without those at the end that pass. |
| `sortWith(compare, xs)` | Sorts with a comparison: `compare(a, b)` is negative if `a` comes first and zero for a tie, which keeps its order. For descending text: `seq.sortWith((a, b) ↦ math.compare(b, a), names)`. The interpreter takes seconds for 10,000 items; `sortBy(key, xs)` is much faster if the items have a key. |
| `update(index, mapper, xs)` / `removeAt(index, xs)` | A new sequence with one item changed or left out, or `None` for an invalid offset. |
| `enumerate(xs)` / `unzip(pairs)` | Pairs of offset and item; a pair of sequences from pairs. |
| `repeat(count, item)` | `count` copies of an item. |
| `range(start, end)` | The Ints from `start` up to but not including `end`, like `start..<end`. |
| `concat(parts)` | Joins `Seq (Seq T)` or `Seq Bytes` in outer then inner order, dropping empty parts. |
| `append(left, right)` | Joins two sequences, left before right, like `[..left, ..right]`. |

Both width helpers return `Err(width)` for zero or negative widths,
including on empty input. With a valid width both give `Ok([])` on empty
input. Empty scans emit `[]` or `[seed]`, respectively. Two empty inputs
zip to `Ok([])`; one empty input makes strict zip fail unless the other is
empty too. Shortest zip always returns `[]` when either input is empty.
Interleaving with an empty input returns the other input's items.

`std.collections` extends the [ordered map operations](TYPES.md#maps-sets-and-text-frequencies):

| Helper | Result |
|---|---|
| `mapLookup(key, table)` | Returns `Some(value)` or `None` for an absent key. |
| `mapUpdate(key, update, table)` | Calls `update` once with the current `Option`. `Some(value)` inserts or replaces; `None` removes. Replacement keeps its position; a new key appends. |
| `mapValues(mapper, table)` | Applies `mapper` to every value and keeps the keys in order. |
| `mapKeys(mapper, table)` | Applies `mapper` to every key. If two keys become equal, the later value wins. |
| `keysOf(table)` / `valuesOf(table)` | The keys, or the values, in the order of the map. |
| `mapFilter(test, table)` | The entries for which `test(key, value)` is true. |
| `setUnion(left, right)` / `setIntersection(left, right)` / `setDifference(left, right)` | Combine two sets, in the order of the left. |
| `mapMerge(left, right)` | A shared key takes the right value at the left position. New right keys append in right order. An empty map on either side preserves the other map's entries. |
| `multimapFromEntries(entries)` | Returns `Map K (Seq V)`. Keys follow first appearance and each group keeps every value in input order, including duplicates. |
| `groupBy(keyOf, xs)` | Computes one key per item in input order, then groups the items as a multimap. |
| `aggregateBy(keyOf, step, seed, xs)` | Groups first, then folds each group from `seed` in first-key order. `step(state, item)` visits that group's items in input order. |

Empty grouping and aggregation return empty maps and invoke no callbacks.
Grouping keys must be [hashable](TYPES.md#equality-masks-ordering-and-keys).
Map changes return new maps.

```sh
echo '[[1,-2,3],[4,5],["a","b"],2,1]' | tessera run tests/fixtures/seq-transforms.tes
echo '[[["b",1],["a",2]],[["a",8],["c",3]],[["b",5],["b",5]],["ba","ab","bc"]]' \
  | tessera run tests/fixtures/ordered-collections.tes
```

These examples run on the CPU interpreter; see the
[target matrix](notes/language/capability-matrix.md#sequence-and-collection-transforms).

### Store ragged sequences with `std.segmented`

`Segments[T]` stores one immutable offset sequence and one immutable flat
value sequence. Offsets start at zero, never decrease and end at the
number of values. `[0,3,3,5]` describes three segments: three items, an
empty segment and two items. `[0]` describes zero segments.

| Helper | Result |
|---|---|
| `fromFlat(offsets, values)` | Returns `Ok(segments)` using the existing buffers. Returns `Err(MissingOffsets())` for no offsets, `Err(InvalidOffset(index, value))` for the first nonzero start, decreasing or out-of-range offset, or `Err(WrongEnd(expected, actual))` if a valid final offset is short. |
| `fromNested(parts)` | Packs a `Seq (Seq T)` in outer then inner order, preserving every empty segment. |
| `offsets(segments)` / `values(segments)` | Return the corresponding buffer. |
| `count(segments)` / `get(index, segments)` | Count every segment, or copy the values in one zero-based segment. `get` returns `None()` for an invalid index and `Some([])` for an empty segment. |
| `mapValues(mapper, segments)` | Maps each item once, preserving offsets. The mapper may change the element type. |
| `reduce(step, seed, segments)` | Ordered left fold from the seed in each segment. Returns one item per segment, including the seed for each empty segment. |
| `scanAfter(step, seed, segments)` | Starts each segment with the seed and emits the state after each item. Retains offsets and emits nothing for empty segments. |

Callbacks run in segment order, then item order, and stop at the first
checked failure. One level is packed; storing text preserves each string
as a value. Scan and reduction traverse the flat buffer directly without
materializing a sequence per segment.

For an unrefined `Int` state and item, the CPU interpreter can fuse a
callback consisting only of `state + item` or `state - item` into the
segment traversal. The plan displays the checked arithmetic operation
and its typed slot. Each segment still resets the seed, and each
addition or subtraction is checked before moving on. The kernel uses
one accumulator; scan materializes one output per value, while reduce
materializes one per segment. Other callbacks use the ordered
interpreter. Separate `mapValues` and `reduce`/`scanAfter` calls remain
separate: a checked mapper must finish before the next stage can fail.

Pass `--no-data-opt` to typed scalar `run` or `plan --explain` to compare
with the unfused interpreter and its ordinary table indexes. `inspect`,
source recording and providers that meter source steps or schedule
virtual task turns retain the source schedule. Standalone CPU builds
compile supported callbacks directly into ordered loops over the flat
buffer. They preserve offset validation and stage order, including
mapper failures before later scans or reductions. CUDA lowering does
not support these operations.

```sh
echo '[[[2,3],[],[7],[]],[["é",""],[],["🎉"]]]' | tessera run tests/fixtures/segmented.tes
tessera plan tests/fixtures/segmented.tes --explain
echo '[[0,2,1,4],[4,5,6]]' | tessera run tests/fixtures/segmented-offsets.tes
echo '[[[-2,9223372036854775807]]]' | tessera run tests/fixtures/segmented-failures.tes --json
```

See the [target matrix](notes/language/capability-matrix.md#segmented-sequences)
for build and deployment probes.

### Model state machines with `std.machine`

Define state, event, command and rejection variants. A transition takes
`(state, event)` and returns `Result (Option Change) Rejection`, where
`Change` is a record `⟨state: State ∥ commands: Seq Command⟩`. Use an empty
`effects` bound on the concrete transition to check its purity.

| Transition result | Meaning | Snapshot outcome |
|---|---|---|
| `Ok(Some(change))` | Accept and adopt `change.state`, even if the command list is empty. | `Ok(Some(commands))` |
| `Ok(None())` | Explicitly ignore; keep the state and emit nothing. | `Ok(None())` |
| `Err(reason)` | Reject with a typed reason; keep the state and emit nothing. | `Err(reason)` |

Import `applyEvent`, `foldMachine` and `scanMachine` from `std.machine`.
`applyEvent(step, state, event)` returns the post-event `⟨state, outcome⟩`
snapshot. `foldMachine(step, initial, events)` returns only the final state.
`scanMachine(step, initial, events)` records one snapshot for every event,
with commands in their original order. For a pure transition, the last
snapshot has the same state as the fold over that history. Empty input
returns `initial` for the fold and `[]` for the scan. A rejection does not
end either traversal; an interpreter failure such as checked overflow does.

The model supplies its initial state and defines what each terminal state
does with later events. Drivers interpret command values and report the
actual outcomes as new events. The library has no automatic terminal
short-circuit or command execution. The generic helpers inherit the
effects of their callbacks, so declare purity on the transition or on a
concrete caller that must remain pure.

```sh
tessera run examples/order-machine.tes
tessera run examples/order-machine.tes --only cancelledHistory
tessera run examples/packages/http-service/src/workload.tes --only machineHistory
```

The order example emits `Dispatch(7)` once and needs a `Dispatched` event
before reaching `Shipped`. Cancellation rejects late authorization and
ignores repeated cancellation. The HTTP queue starts empty, rejects stale
or over-capacity arrivals and ignores stale worker notifications. Shutdown
refuses new arrivals, drains or closes the remaining connections, and
reaches `Stopped`. A subsequent arrival is rejected; other late events
are ignored. When releasing a worker promotes the FIFO head, the command
list closes the old connection before starting the new read.

These runs use the CPU interpreter. See the
[target capability matrix](notes/language/capability-matrix.md#state-machine-probes).

#### Check loop progress and termination

`loopDecreasing(step, initial)` uses a nonnegative `Int` as the loop state
and ranking measure. `Continue(next)` must satisfy `0 ≤ next < current`;
the interpreter rejects violations before calling the step again. The step
also runs at zero so that it can return `Stop(result)`. `Stop` returns
its value, of any type, without making another iteration. Checked failures
in the step propagate normally.

`loopFuel(step, fuel, seed)` accepts any supported invariant state type and
calls its step at most `fuel` times. `Stop(result)` returns `Ok(result)`,
including on the last permitted call. If all calls return `Continue`, it
returns `Err(lastState)`; zero fuel returns `Err(seed)` without calling
the step. The fuel counts calls, not work within a call. Negative fuel
is a checked failure. Fuel exhaustion is inconclusive about what would
happen with more fuel.

In both loops `Stop` may hold another type than the state. A typed step then
declares `Transition S R`: `S` for the state and `R` for the result. Put a type
with arguments in parentheses, as in `Transition (Seq Int) (Option Int)`.

```text
step(limit: Int, n: Int) → Transition Int String ←
  if n × n > limit then Stop(f"{n} is the first") else Continue(n + 1)

first(limit: Int) → Result String Int ← loopFuel(step(limit), 100, 0)
```

All backends run `loopFuel`. [Native builds](#what-native-builds-refuse) have no
`loopDecreasing`.

To wait for input, return a tagged state such as `Stop(Await(offset, "more input"))`.
This is a productive handoff: the driver receives the request and resume state,
and the loop does not poll. In the parser below, `Ok(Await(...))` asks the
caller for new input, `Ok(Finish(...))` completes the parse, and
`Err(Advance(...))` means fuel ran out. The driver decides when to supply
new input and restart at the saved offset. A wait does not imply that input
will arrive or that the resumed loop will finish.

```sh
echo 3 | tessera run examples/loop-progress.tes --only retries
tessera obligations examples/loop-progress.tes --only retries
echo '2 3 0' | tessera run examples/loop-progress.tes  # Ok(Await(2, "more input"))
echo '3 2 2' | tessera run examples/loop-progress.tes  # Ok(Finish(3))
echo '2 2 0' | tessera run examples/loop-progress.tes  # Err(Advance(2))
echo 2 | tessera run tests/fixtures/machine/zero-progress.tes  # checked failure
```

`obligations` proves termination for the pure `if n > 0 then Continue(n - 1)
else Stop(n)` countdown when it also establishes initial nonnegativity,
for example from a refined input type. It reports initial nonnegativity
separately. Unproved initial bounds and wider callback bodies retain runtime
decrease checks and an unresolved termination obligation. Fuelled loops
report unresolved termination. The proof is about evaluation in the scalar
interpreter; it gives no wall-clock bound or guarantee against host
cancellation or other external limits.

#### Batch machines and reuse history prefixes

`scanMachineBatch(step, initials, histories)` takes event histories packed
with `std.segmented.fromNested` or validated with `std.segmented.fromFlat`.
Supply one initial state per segment, including empty segments. The result
is `Ok` with packed snapshots at the same offsets as the events, or
`Err(⟨expected, actual⟩)` with the segment count and initial-state count.

`scanMachineEdits(step, initial, original, edits)` runs the original once.
Each edit is `(keep, replacement)`: retain the first `keep` original events
and replace everything after them with `replacement`. Every edit branches
from the original. The first output segment is the original scan, followed by
one segment per edit. A branch reuses the retained snapshots, including their
commands and rejections. It starts the replacement at the state after the
last retained event, or at `initial` when `keep` is zero. Use an empty
replacement to truncate the history. A `keep` outside `0..length(original)`
returns `Err(⟨index, keep, originalLength⟩)` for the first bad edit. Both
helpers check their input metadata before running any transitions.

Both helpers require a pure transition. Independent batch segments and edit
branches can run in parallel on the CPU interpreter. Each history still
scans events in order, and a checked execution failure is reported from the
earliest failing segment and event. For edits, the original must complete
successfully before any branch runs. A typed transition rejection remains
part of the snapshots. Command lists remain data, including commands in
reused snapshots. Prefix reuse lasts within one call; packed outputs still
materialize every snapshot. Parallel prefix composition *within* a history
would require checked associative summaries that preserve states, commands,
and the first failure; the library uses ordered scans there.

```sh
tessera run examples/machine-batch.tes
```

#### Bound scalar interpreter execution

Set `--max-work=N` and `--max-memory=N` on `run` or `inspect` to limit the
CPU scalar interpreter. Zero is allowed. Both limits are per invocation and
shared by the owner and all its children. `--json` reports `resource_limit`,
the requested and permitted counts, and a source location when available.
An exact charge up to the limit succeeds; the first charge that would exceed
it is rejected before executing that step or reserving that payload.

```sh
echo '[[7,8,9]]' | tessera run examples/execution-limits.tes --max-work=19 --max-memory=18
echo '[[7,8,9]]' | tessera run examples/execution-limits.tes --max-work=18 --json
echo '[[7,8,9]]' | tessera run examples/execution-limits.tes --max-memory=17 --json
echo 3 | tessera run examples/loop-progress.tes --only retries --require-termination
echo 2 | tessera run tests/fixtures/machine/zero-progress.tes --require-termination --json
```

- **Work steps** count scalar interpreter dispatches and ordered iteration
  entries, including an empty callback or segment. An untaken branch or a
  child cancelled before dispatch spends no work on its body. Source-order
  execution disables constant folding, buffer reuse, and data fusion under
  these flags. A paused callback continues after its completed steps and
  does not charge its enclosing operation or current iteration again.
  A step is an abstract unit; its internal work can depend on input size.
- **Memory units** count cumulative logical payload allocation and reservations:
  one per backing plus one per resident slot, field, element or byte.
  The three prefixes in the example share the input sequence; only the
  outer prefix buffer is allocated. Each spawn reserves capture and frame
  slots before queuing a child, even if it is never dispatched. A child
  uses the same reservation when it parks or resumes. Existing
  captured backings are shared. Cancellation discards pending work through
  the usual task cleanup and does not refund cumulative reservations.
  These units bound the covered live payload conservatively; they are not
  allocator bytes, process RSS, or a quota on parsing, diagnostics, output
  formatting, plan constants, or scheduler metadata.
- **Static termination** with `--require-termination` checks all potential
  explicit loops before reading launcher input. The guarded countdown
  proof above is accepted. An unresolved `loopDecreasing`, a `loopFuel`
  invocation, or task scheduling fails admission. Finite traversals over
  admitted data remain allowed. The flag does not prove a successful
  whole-program result or a numeric work or memory bound. A runtime meter
  can still run out, and `loopFuel` returning `Err(lastState)` without
  this flag is a language value, distinct from runtime `resource_limit`.

Scalar values, structural operations, ordered sequence callbacks and basic
task scopes, spawn, join, yield and cancel are covered. Host effects,
channels, streams, streaming parser primitives, opaque kernels, parallel maps, ranked arrays and
operations without a resource model are refused before execution. These
flags do not control native binaries, replay, simulation, or CUDA.

#### Refuse unverified scalar optimizations

Use `--strict-opt` to run the CPU scalar interpreter without optional
transforms. `plan --explain --strict-opt` explains the refusal. The normal
plan shows eligible transforms; it does not establish that they preserve
authority, information flow, effects, resource contracts and failure order
together. Strict policy keeps source execution until that evidence exists.

```sh
tessera plan tests/fixtures/strict-optimization.tes --explain --strict-opt
echo '[[1,2]]' | tessera run tests/fixtures/strict-optimization.tes --strict-opt --stdout
echo '[[1,9223372036854775807,-1,4]]' \
  | tessera run tests/fixtures/strict-optimization.tes --strict-opt --stdout
```

The failing run prints `before` once, then fails at the addition for the
second item. It reaches neither the third item's division by zero nor
the `after` effect. Strict execution keeps the same typing, provider
grant checks, disclosure checks and checked failures. It runs `parMap`
and `parSum` serially, with the same source restrictions on callbacks.
It also disables speculative scalar folding, map-buffer reuse, segmented
and table fusion, dense join indexes, and optional fast paths inside
ranked helpers called by scalar code.

An active execution contract, embedded `FlowPolicy`, classified types,
inspection or recording, or a provider requiring source steps or controlling
task scheduling also selects source execution. A Rust host can opt in with
`OrderedPlan::require_verified_optimizations()` and query the applicable
reason with `OrderedPlan::optimization_refusal(...)`. The reason contains
no input, provider outcome, or classified value. `--no-data-opt` remains
the narrower switch for comparing data rewrites.

`--strict-opt` applies to `run`, `inspect` and `plan --explain` for scalar
entries. It does not cover standalone ranked or integer-graph execution,
native builds, CUDA, or trace capture. The policy governs optional
interpreter transforms, not the implementation of each source primitive.
It establishes no allocator, timing, or side-channel guarantee and does
not expand the fragment supported by execution contracts or flow policies.
See the [support matrix](notes/language/capability-matrix.md#optimization-assurance).

#### Generate, shrink and replay histories with `std.test`

`generateHistory(draw, root, count)` draws one event from each of `count`
ordered child keys of a `std.random` key. `draw` is your pure `Key → Event`
function, including any choices about event kinds and payloads. It does not
receive the state or earlier events. Use a new root key or derive child roots
for a campaign. Keep explicit histories for important sequences that a
bounded campaign might miss. `count` follows the `std.random.split` bounds
(0 through 1,000,000).

`replayHistory(reference, step, initial, events)` applies both transitions
from the same initial state. It stops at the first disagreement and
returns `Some(witness)` with the zero-based `index`, the `expected` and
`actual` snapshots, and an `invariant` record identifying the mismatch kind
and triggering event. Matching histories, including `[]`, return `None()`.
Kinds distinguish `"state"`, `"disposition"` (accept, ignore, or reject),
`"commands"` (including order), and `"rejection"` (the reason). State
differences take precedence at a step. The compared values must support
equality. Checked execution failures propagate to the caller.

`shrinkHistory(check, events)` accepts a pure checker returning `None()` or
`Some(witness)` with a comparable `invariant` field. Pass a replay wrapper
or supply your own invariant identity. It greedily deletes one event at a
time, restarting from the beginning after a successful deletion. Each
accepted candidate must still report the original invariant. The result
contains `events` and a freshly checked `mismatch`; a passing input is
returned unchanged. The reduction is minimal under single deletions that
preserve that invariant. Save the returned events to replay the witness
without drawing from a key.

```sh
tessera run examples/parcel-history.tes
tessera run examples/parcel-history.tes --only counterexample
tessera run examples/parcel-history.tes --only replayCounterexample
```

The parcel fixture compares retries, cancellation with a late acknowledgement,
and duplicate deliveries. Its defective transition emits a second send
command on duplicate `Start`. An unrelated defect on late `Ack` yields the
same mismatch kind; reduction preserves the duplicate-`Start` witness.
These pure library calls use the CPU interpreter and its ordinary work
limits. Run the fixture with `tessera run`; the `tessera test` runner does
not support nominal constructors. A passing campaign is bounded test evidence.

#### Inspect transition coverage

```sh
tessera machine inspect examples/order-machine.tes
tessera machine inspect examples/packages/http-service/src/service.tes \
  --initial open --event-field event
```

`machine inspect` links and type-checks three pure local functions: `step`,
`initial : () → State`, and `terminal : State → Bool`. Select other names
with `--step`, `--initial`, or `--terminal`. The step uses the decision
type above and nominal state and event variants. For an event wrapped in
a record, `--event-field` selects its nominal event field; the remaining
fields are treated as unknown inputs.

The JSON report lists state and event constructors, then one cell for
each state/event pair. Each alternative shows acceptance and its next
state tag, ignore, rejection, or an unknown outcome. Locations identify
the source decision, the contributing match arms, and the destination
constructor when known. `uncertain` points to guards or payload tests
that may change the result. Locations use one-based lines and zero-based,
half-open UTF-8 byte columns.

The ordinary match checker rejects missing patterns (with an example of
the missing event or payload) and fully shadowed arms before a report is
produced. Overlapping patterns that can both be candidates are reported
with both source locations; an unguarded broader fallback is normal.
Explicit ignores and rejections—including a catch-all rejection—count
as coverage. The report flags a constructor as unreachable when the
abstract graph has no path from any possible initial constructor, and
flags a proven nonterminal constructor with no possibly accepted event
as a dead end. An accepted same-tag change counts as acceptance.
Findings are returned in `diagnostics`; producing a report is a successful
command even when it contains findings.

This is a static over-approximation of returned decisions. It follows
typed matches, conditionals, constructors, record projections and
expanded helper calls. It does not solve arbitrary guards or track
payload correlations across events. An unknown destination may be any
state tag, and a possibly reachable tag is not a concrete witness.
The analysis is bounded (at most 1,024 state/event pairs); unsupported
value computations or exhausted per-cell analysis yield unknowns.
Inspection neither executes commands nor establishes runtime safety
against failures such as overflow or contract violations.

#### Find and replay a shortest event history

```sh
tessera machine inspect tests/fixtures/machine/duplicate-shipment.tes \
  --to DuplicateShipment --max-depth 6 --max-steps 100
tessera machine inspect tests/fixtures/machine/duplicate-shipment.tes \
  --step stepFixed --to DuplicateShipment --max-depth 6 --max-steps 100
tessera run tests/fixtures/machine/duplicate-shipment.tes --only main
tessera run tests/fixtures/machine/duplicate-shipment.tes --only fixedReplay
```

Supply a target constructor with `--to`. Search starts at the concrete value
returned by `initial()` (or the function named with `--initial`). Use
`--from CASE` to start at a specific nullary state constructor instead.
The target matches any payload of its constructor. Search explores concrete
states breadth-first, including payload changes that keep the same constructor.
Ignores and rejections leave state unchanged and cannot shorten a witness.
The `terminal` declaration is reported by static inspection; the search follows
`step`, including any events the model accepts in a terminal state.

By default, the event alphabet consists of every nullary event constructor in
declaration order. Use `--events NAME` to provide concrete samples through a
pure local `() → Seq Event` function. With `--event-field`, the sample function
is required and supplies the full records consumed by `step`. Sample order
breaks ties between equally short histories. Concrete queries currently require
non-opaque state and event variants.

The JSON `reachability` object gives the source value, target, alphabet,
bounds, attempted steps and one of three results:

| Status | Meaning |
|---|---|
| `reachable` | The CPU interpreter replayed a shortest history over the reported alphabet. Each step includes its concrete input, before/after state, ordered command intents, and source locations for the event constructor, step, and selected match arms. |
| `unreachable` | Search closed the full reachable state space from this source within budget. This requires the automatically complete alphabet of nullary event constructors. |
| `bounded_unknown` | A depth or step limit, incomplete alphabet, or checked execution failure prevented a negative conclusion. Payload-bearing events omitted by default and all user-supplied samples make the alphabet incomplete. |

Both bounds are required: `--max-depth` is the longest permitted witness
(0–256 events), and `--max-steps` caps search calls to `step` (0–10,000).
Search may probe outgoing transitions at the depth boundary to determine
whether the state space is closed. Witness replay is separate from the search
call count. An explicit alphabet is limited to 1,024 values. Only supported
structural state values are merged; other payloads (such as floats) can
consume the budget on repeated visits.

The first query replays six events with two `Dispatch()` intents and two
modeled `Dispatched()` replies. The fixed step ignores a repeated shipment
request after the first reply. The interpreter records command intents and
evaluates supplied replies; it never dispatches a command to a provider.

#### Monitor a history and check an inductive invariant

```sh
tessera machine monitor tests/fixtures/machine/duplicate-shipment.tes \
  --monitor atMostOneDispatch --history monitorEvents --max-steps 8
tessera machine monitor tests/fixtures/machine/duplicate-shipment.tes \
  --step stepFixed --monitor atMostOneDispatch --history monitorEvents --max-steps 8
tessera machine check tests/fixtures/machine/duplicate-shipment.tes \
  --step stepFixed --invariant safeState --max-depth 6 --max-steps 100
tessera machine check tests/fixtures/machine/duplicate-shipment.tes \
  --step stepFixed --invariant noDuplicate --max-depth 6 --max-steps 100
```

`machine monitor` replays a history provided by a pure local
`history() : () → Seq EventInput` function. It evaluates a pure local
`monitor(initial, events, decisions) : State × Seq EventInput × Seq Decision → Bool`
after each prefix, starting with the empty prefix. `EventInput` is the full
second argument to `step` (including any record wrapper); `Decision` is its
actual `Result (Option Change) Rejection` output. The monitor receives the
original decisions in order, including ignores and rejections. A `runtime_pass`
covers only the supplied history. A `counterexample` replays the first failing
prefix with concrete before/after states, dispositions, ordered commands and
source locations. A checked execution failure or hitting the replay limit
(0–256 transitions) gives `runtime_unknown`.

`machine check` takes a pure local `invariant(state) : State → Bool` and reports
two independent checks:

| Evidence | Meaning |
|---|---|
| `initial_obligation` | Evaluate the invariant at `initial()`. A false result is a reachable counterexample with an empty prefix. |
| `preservation_obligation` | For every enumerated state satisfying the invariant, run `step` for every event and check the successor. An ignore or rejection preserves the state. A violating pair may start at an unreachable state. |
| `induction: proved` | Both obligations held, using complete typed domains for preservation. This proves the specified state predicate for the model. |
| `reachable.status: exhaustive` | Concrete breadth-first exploration closed the reachable space over a complete alphabet without a violation. This can hold even when the proposed invariant is not inductive. |
| `reachable.status: counterexample` | Replay of a shortest failing prefix over the reported alphabet. |
| `reachable.status: bounded_unknown` | The search could not establish absence of a violation. The report gives the limit, incomplete alphabet, or checked execution failure. |

Induction currently enumerates non-opaque nominal variants with nullary or
Boolean-only constructor payloads, up to 1,024 values each for states and
events. Other domains, including wrapped event records, leave preservation
unknown. Reachable search can still run with `--events NAME`, which supplies
concrete event samples; every user-supplied alphabet is incomplete for that
search. Without samples `check` uses a complete finite event domain where it
can enumerate one, otherwise just the nullary constructors. Wrapped events
require samples. `--max-steps` independently caps transition calls in the
preservation check and reachable search (0–10,000 each), excluding witness
replay. The reachable search also uses `--max-depth` (0–256).

In the fixture, the defective step emits a second `Dispatch()` intent before
the second `Dispatched()` reply. The runtime monitor catches it at the intent.
With `stepFixed`, `safeState` proves both obligations, while `noDuplicate`
still admits unreachable `Shipping(true)` as a preservation counterexample.
These checks concern the pure transition and supplied observations; command
intents do not establish external outcomes or eventual delivery.

#### Check a temporal trigger and publish history evidence

For a proposed “whenever `trigger` holds, eventually `goal` holds” claim,
select two pure local `State → Bool` predicates:

```sh
tessera machine check tests/fixtures/machine/temporal-adequacy.tes \
  --trigger waiting --goal delivered --max-depth 2 --max-steps 30 \
  --fairness "An enabled reply is eventually selected" \
  --availability "The provider eventually replies" \
  --retry "The host retries transient loss"
tessera machine check tests/fixtures/machine/temporal-adequacy.tes \
  --trigger waitingAfterRetry --goal delivered --max-depth 2 --max-steps 30
tessera machine check tests/fixtures/machine/temporal-adequacy.tes \
  --trigger waiting --goal delivered --max-depth 2 --max-steps 30 --events sampleRequests
```

The first check replays `Request()` to reach `Waiting(false)`, then
`Reply()` to reach `Delivered()`. It demonstrates one possible response to
the first shortest trigger witness. It does not establish eventual response
on all histories, including those that take `GiveUp()`. The goal may also
hold at the trigger itself, giving an empty response witness.

The second check finds `unreachable_trigger` only after closing the reachable
space over a complete alphabet: `Waiting(true)` never occurs even though the
`Waiting` constructor is reachable. It also reports `missing_fairness`.
Selecting `stranded` as the trigger instead demonstrates a reachable trigger
with no possible response. In the third check the sampled inputs suffice to
exercise `waiting`, but absence of `delivered` is inconclusive.

The trigger and response searches each have the same independent depth and
transition-call limits and use the `machine check` alphabet rules above.
Witness replay does not consume search calls. A call or depth limit, an
incomplete alphabet, or a checked execution failure leaves a negative result
`bounded_unknown`. Fairness, availability and retry declarations are optional
caller-supplied text. An empty declaration is rejected. The checker flags
missing fairness; it records availability and retry as unspecified when
omitted. It neither verifies those declarations nor applies them to the event
search. `eventuality` remains `unverified`.

Use `assurance manifest PATH --machine check` with the same check options to
publish the result, or use `--machine monitor` with the original monitor
options for runtime history evidence:

```sh
tessera assurance manifest tests/fixtures/machine/duplicate-shipment.tes \
  --machine monitor --monitor atMostOneDispatch --history monitorEvents --max-steps 8
tessera assurance assumptions tests/fixtures/machine/temporal-adequacy.tes \
  --machine check --trigger waitingAfterRetry --goal delivered --max-depth 2 --max-steps 30
```

The JSON binds evidence to the resolved source and package snapshot, selected
machine definitions, query, declared assumptions, checked limits and Tessera
version. `context_id` identifies those inputs; it is not a signed receipt.
Manifest evidence includes the concrete witness and source sites.
The assumptions view reports the same context and outstanding obligations
without including the witness. Re-run the query after a source or query
change. Neither command contacts an external provider.

#### Check liveness under fairness assumptions

```sh
model=tests/fixtures/machine/conditional-shipment.tes
tessera machine liveness "$model" --fairness providerAnswers --fairness retryScheduled \
  --max-depth 3 --max-steps 30
tessera machine liveness "$model" --step stepFixed --fairness providerAnswers \
  --max-depth 3 --max-steps 30
tessera machine liveness "$model" --step stepLoss --fairness providerAnswers \
  --max-depth 3 --max-steps 30
```

`machine liveness` checks whether every modeled execution from `initial()`
eventually reaches a state where `terminal(state)` is true, assuming the
declared fairness conditions. The check stops each execution at its first
terminal state. Each `--fairness NAME` names a pure local function
`State × EventInput → Bool`. The temporal `machine check --trigger … --goal …`
command instead records `--fairness TEXT` as an unverified declaration.
For a continuing execution to be fair, each
function must return true infinitely often on the state and event **before**
a transition. These are recurrence assumptions on event delivery or scheduling;
they do not require that the program accept an event or that a real provider
honor the assumption. A rejected or ignored event leaves the state unchanged
and can participate in a cycle.

| `liveness.status` | Meaning |
|---|---|
| `exhaustive` | The finite reachable graph closed and every modeled execution reached a terminal state, even without the fairness assumptions. |
| `counterexample` | A reachable nonterminal cycle can repeat while meeting every fairness assumption. Its prefix and closed cycle replay concrete events, decisions, command intents and source locations; each cycle step lists which assumptions it meets. |
| `assumption_unmet` | The finite graph closed and has non-progress cycles, but every such execution violates at least one declared assumption. The report replays one excluded cycle and lists the assumptions it fails to meet. |
| `bounded_unknown` | Incomplete events, unsupported state equality, a checked execution failure, or a search bound prevented a conclusion. |

The first command finds a cycle across both `Waiting` values: the provider
answers and a retry is scheduled, but the workflow never finishes.
`stepFixed` reaches `Shipped` or `Refunded`. `stepLoss` can also model permanent
provider loss; its excluded cycle stays in `ProviderLost` and never witnesses
`providerAnswers`. Emitting a dispatch intent is not an answer.

Supply one to sixteen distinct fairness declarations. The CPU interpreter
enumerates nullary and Boolean-payload event variants where supported, up to
1,024 event values. All `--events` samples are incomplete; wrapped events
require samples of the full event record. States are merged only with supported
structural equality. `--max-depth` (0–256) bounds discovery of new states from
`initial()`; `--max-steps` (0–10,000) counts search calls to `step`. The replayed
cycle can revisit states to meet multiple assumptions. Replay does not count
against the search limits, and no external commands are executed.

Use `tessera assurance manifest "$model" --machine liveness` with the same
options to publish the witness, or `assurance assumptions` to see the context
and conclusion without the witness. Both share the machine query's `context_id`,
which includes the resolved machine snapshot, selected definitions, every
fairness predicate name and both bounds. The `conclusion` distinguishes
termination on all modeled executions, termination conditional on the named
fairness predicates, refutation under those predicates, and an inconclusive
search. Fairness in deployment remains unverified.

## Run pure callbacks in parallel

Use `parMap` for independent calls on the CPU interpreter:

```tessera
f(xs) : Seq Int → Seq Int ← xs → parMap(x ↦ x × x)
```

`parMap(mapper, items)` returns a result for each item in input order.
If several calls fail, it reports the callback failure for the earliest
item. A callback with a possible effect such as `fs.read` is rejected,
even when a captured flag would skip the read. Values captured before
the call are evaluated once in the usual source order. Use `map` if
the callback itself has effects. Parallel callbacks cannot capture or
operate on a stream. Use `takeUpTo` first to obtain a strict sequence
for parallel processing.

`parSum(items)` and `items → parSum` accept `Seq Int` or a scalar
interpreter vector such as `Vec Int _`. The empty sum is `0`. Each
original left-to-right prefix is checked, so `[9223372036854775807, 1, -1]`
fails at zero-based index `1`. `parSum` does not accept floating-point
inputs; existing floating-point reductions keep their original order.

`tessera plan` shows the parallel operation. Ordinary interpreter runs
can use up to 32 CPU workers, limited by available CPUs and input
length. Inspection, recorded runs and source-step metering use ordered
execution. [Native builds](#what-native-builds-refuse) do not support these operations.

## Restrict information flow in an embedded application

Typed [`Secret`](TYPES.md#secret-types) values keep their classification
through collections and helper calls. Classified values cannot drive ordinary
conditionals or sum matching, be formatted as results or errors, or be used
in provider requests. Inspection and run recording are blocked even when
the entry result itself is public.

For ordered scalar execution in a Rust host, install `FlowPolicy` with
`EffectBindings::with_flow_policy`. In this mode entry arguments and provider
outcomes are untrusted. The interpreter follows those dependencies through
helpers, control flow and collections. It rejects untrusted selection of
provider effects or their authority operands (such as a filesystem path).
An exact path grant still has to authorize the request. A fixed authorized
path may receive untrusted content as data.

`FlowPolicy::protect(Capability::ReadText)` classifies the entire outcome of
the supported `tryReadText` and `tryReadBytes` operations, including the
success/error tag. `Capability::Stdin` covers the result-bearing stdin
reads. A protected outcome may be discarded or carried opaquely inside a
collection, but cannot govern execution, reach a public result, or reach a
provider. A provider abort during the protected read is represented as
`Unavailable` rather than echoing provider-supplied diagnostics.

A host can explicitly publish a protected read outcome by requesting
`FlowPolicy::release(capability)`. Operator, package and delegated grants,
including any additional package ceilings, must separately allow release
(`EffectGrants::allow_release`, or `releases = ["fs.read"]` in the relevant
manifest grants). The host also attaches a `ReleaseAudit`. The sink must
accept a receipt with the capability and lowered step before dispatch;
ordinary I/O grants still apply. Releasing confidentiality never endorses
integrity. Inspection, effect tracing, coverage and replay stay disabled
for the entire protected run, including when a release is allowed.

The [runnable fixtures](tests/information_flow.rs) use a virtual provider
and a test audit sink. The binding policy is opt-in for CPU interpreter
hosts. Its analysis joins all fields of policy-classified aggregates and
conservatively tracks effects gated by checked operations. Task, stream and
scoped file execution are refused under this policy. There is no generic
`Secret` unwrap, user-defined endorsement, side-channel guarantee, or
native/CUDA information-flow analysis.

## Inspect possible effects

`tessera effects PATH [--json]` lists effects of definitions in the entry
module, including private helpers and public re-exports. `tessera exports`
includes the same information for exported definitions; hover shows it for
resolved names.

An `effects` block before `spec` bounds the possible operations of the
definition. Leave its suite empty to require purity. An annotation can
permit effects the body never uses. The inferred set includes possible
effects of callees and branches. Checked failures such as arithmetic
overflow are reported separately and can occur in pure definitions.
Contract predicates must be pure.

Creating a callback evaluates its captured arguments once. The callback's
body contributes effects only where it is invoked. For example, given a
`loadIf(enabled, path)` that can read a file, `loadIf(false)` creates a
callback without reading; `map(loadIf(false), paths)` has possible
effect `fs.read`, even though it never reads on that run. An empty
`effects` bound rejects the invocation.

Generic helpers infer effect parameters from how they use their arguments:

```tessera
pub batch(callback, items) ← map(callback, items)
pub total(step, items) ← fold(step, 0, items)
```

`tessera effects` shows `invoke callback/1` and `invoke step/2`,
respectively. With JSON, `effect_parameters.invoke` maps parameter names to
invocation arities, and `effect_parameters.pull` lists parameters whose
streams may be pulled. These names identify the parameter from which the
callable or stream originates, including when it comes from the result of
invoking that parameter. The existing `callback_variables` list gives the
names together. When a caller supplies known functions and streams,
including through an imported helper, their uses contribute the instantiated
effects and checked failures. An unresolved use cannot satisfy a declared
effect bound. A bound describes possible operations; the provider still
checks the effective grants before each operation dispatches.

In the scalar interpreter, `map(callback, items)` (or
`items → map(callback)`) accepts a sequence or vector and returns a `Seq`
in input order. It invokes the callback once per element and stops at the
first checked failure. `tessera plan PATH --explain` shows the ordered
callback region and its possible host operations. An empty input still
evaluates the callback expression, but invokes no callback. Mapping runs
on the interpreter, with no automatic parallel lifting. `fold(step, seed,
items)` invokes its two-argument callback from left to right with the current
state and item. A checked failure prevents later invocations; returning a
`Result` as data does not itself short-circuit `map` or `fold`.

For [single-use streams](TYPES.md#single-use-streams), `effects` reports
known producer effects and checked failures separately as latent. For a
returned stream, `latent_stream_parameters` reports symbolic callback and
upstream uses when the result is pulled. A producer can have an empty
`effects` bound even when pulling it reads files; the bound covers
construction. The `takeUpTo` consumer includes the producer's possible
effects in its inferred set, even when a particular run requests zero
items. `cancelStream` releases the continuation without invoking it.

### Require a definition to run without suspension

Put `noSuspend` on its own indented line after the signature and before
`spec` or `←`. It can appear alongside an `effects` block. Calls use the
ordinary syntax, and a generic helper can be used with both suspending and
non-suspending callbacks.

```tessera
batch(f, items) ← map(f, items)

pub main() : () → Seq Int
  noSuspend
  ← batch(n ↦ n + 1, [2,3])
```

Resolution rejects a `noSuspend` definition if its execution may wait,
including through an imported helper, a callback, or a stream pull. A
definition invoking an unconstrained callback cannot establish `noSuspend`;
put the constraint at the caller that supplies the concrete callback.
Constructing and discarding a lazy stream can satisfy `noSuspend` even
when pulling that stream would suspend. Checked failures can still occur.
Some operations still have effects in a `noSuspend` definition: allocating
a task channel, for example, does not wait for another task.
`noSuspend` makes no promise about runtime, isolation, or transactions.

Provider-backed calls are treated as potential suspension points across all
bindings, including when the provider selected for a particular run returns
immediately. Changing an imported adapter to invoke a provider rechecks its
callers. The CLI diagnostics and editor diagnostics show the call chain to
the first rejection. `effects` and hover show suspension witnesses;
`exports` summarizes the reasons without exposing implementation sites.
In `effects --json`, `suspension.witnesses` maps each known cause to source
sites in call order; `parameter` and
`unresolved` record sites whose suspension could not be determined.
`latent_stream_suspension` describes the additional work at pull time.

Run `tessera run tests/fixtures/no-suspend/app.tes` for the working example
and `tessera effects tests/fixtures/no-suspend/reject.tes` to see the
rejected callback's witness.

### Declare permitted effects

```tessera
use std.fs (readText)

pub load(path)
  effects
    fs.read
  ← readText(path)
```

Write one effect per indented line. In this example, `tessera effects`
reports `fs.read` for both the inferred set and declared bound. Removing
`fs.read` while keeping the `effects` header makes the bound empty and
produces an error pointing to the call.

For an entry with a scalar signature that calls `std.fs.readText`,
`std.fs.writeText`, `std.fs.rename`, or `std.io.print`, `tessera plan PATH --explain` shows
typed slots and execution dependencies. A step waits for its predecessor
to succeed. A lazy branch runs only its selected region and rejoins that
region before continuing. Repeated calls run separately even with the same
arguments; a checked failure stops execution before the next step.

Rust embedders can compile with `Linked::ordered_plan` and pass
`EffectBindings::new(&mut provider, &operator, &package, &delegated)` to
`OrderedPlan::run`. Each `EffectGrants::default()` denies everything. Add
exact provider keys with `.read("name")` and `.write("name")`, and enable
streams separately with `.stdin()`, `.stdout()`, and `.stderr()`.
Each operation requires permission from
all three grant sets. The provider is trusted to honor each request; the
bundled `VirtualProvider` stores files and output in memory and never
opens OS paths. Use `OrderedPlan::reference` with a separate, identically
initialized provider to compare results and committed effects.

A package can further restrict the run in `tessera.toml`:

```toml
[grants]
reads = ["settings"]
writes = ["output"]
stdin = true
stdout = true
stderr = true
args = true
env = ["LANG"]
```

When present, omitted entries in `[grants]` deny that right. The entry
package and every reachable dependency package with a `[grants]` table
restrict the whole run. This is a run-wide policy, including dependencies
used only in a possible branch. A package cannot grant rights the
launcher did not provide.

Preflight checks the bound provider's typed operation signatures before
reading launcher input or running a step, including operations in callbacks
and skipped branches. A missing implementation is reported as
`missing_provider`; an incompatible declaration reports a provider
signature mismatch. For example, bounded file reads require the bounded
read method family even when `fs.read` already supports legacy text reads.

By default, a supported operation checks its grant when the program
requests it. `tryReadText(path)` returns `Result String IOError`;
`tryWriteText(path, String)`, `tryRename(source, destination)`, and `tryPrint(String)` return
`Result Unit IOError`. A denied operation returns `Err(Denied)` without
calling the provider. A virtual read of an authorized but absent key
returns `Err(NotFound)`. `isOk` tests these results and `ioTextOk` constructs
an `Ok` text result. These operations can return `Err` as a normal value;
a provider abort still stops execution. `readText`, `writeText`, `rename`,
and `printOrFail` return bare values and report modeled errors as
`host_operation` failures with source locations.

### Bind provider requirements

Rust hosts can set a run's requirements before calling `OrderedPlan::run`
or `OrderedPlan::preflight`:

```rust
let mut bindings = EffectBindings::new(&mut provider, &operator, &package, &delegated)
    .with_requirements(ProviderRequirements {
        recovery: None,
        preflight_grants: true,
    });
```

With `preflight_grants`, every possible provider operation must have
authority in the intersection of the supplied grants and linked package
and dependency restrictions. Resource grants must have a common key;
literal file and environment keys are checked when visible directly in
the lowered operation. An effectful spawned task must declare the
necessary capabilities in statically visible delegations, including all
enclosing tasks. Dynamic resource keys are checked before dispatch.
Without this option, applications can handle a denied request as a
modeled outcome.

Set `recovery` to require a minimum promise from every bound operation.
Live launcher providers advertise `NonRecoverable`. A simulation
`World` advertises `ModelReplay`, which describes rerunning the isolated
model from its initial state; use `World::run_with_requirements` to set
requirements on this host. Scalar transcript replay selects the modeled
provider and requires `CheckedReplay`, which checks each request before
model mutation and compares its outcome afterward. A recovery mismatch
aborts preflight. These promises do not describe recovery of an external
service or a durable application continuation.

Run the [provider contract fixtures](tests/fixtures/provider-contracts)
with `cargo test --offline --locked --test provider_contracts`.

### Native paths, process inputs, and standard streams

`std.path.fromText` converts a `String` to a `Path`, and `fromNative`
preserves a `NativeString` from an argument or environment value. Each
`std.fs` operation accepts `Path` or the existing `String` form for its
path arguments. The Rust grant builders `.read_native()` and
`.write_native()` accept exact native names; manifest allowlists contain
Unicode text. `std.path.join(base, child)` rejects a rooted child or a
platform prefix with `Err(RootedChild)`. A join is lexical and confers no
authority to access the result. `std.path.display` may replace invalid
text and is only for display.

`std.cli.args()` returns `Result (Seq NativeString) IOError`, excluding
the executable. `std.cli.decode` explicitly converts native text to
`String` or returns `Err(InvalidText)`. `std.env.get("LANG")` returns
`Result (Option NativeString) IOError`: `Ok(None)` means an authorized
name is absent, and `Err(Denied)` means the name was not granted.

On `tessera run` and `inspect`, use `--args` and put application arguments
after `--`. Grant each environment name with `--env=NAME`. These options
combine with `--stdout` and `--stderr`; put all launcher options before
`--`. For example:

```sh
tessera run main.tes input.json --args --env=LANG --stdout --stderr -- 'one argument'
```

A program from `tessera build` takes the same flags. The Rust backend refuses
`std.env.get`.

`std.io.print` and `std.io.printError` write a line to stdout and stderr,
respectively, and return `Result Unit IOError`. Closed readers produce
`Err(BrokenPipe)` on write or flush. `tryPrint` is also available as a
compatibility spelling of `print`. Use `printOrFail` when the operation
should stop execution on failure.

### Read through a scoped cursor

Use `fs.withFile` for a sequence of reads from one cursor:

```tessera
use std.fs as fs
main(path) : String → Result Bytes IOError ←
  fs.withFile(path, ReadOnly, file ↦ fs.readUpTo(80, file))
```

Each `readUpTo` returns at most the requested number of bytes and advances
the cursor. The callback may borrow the file in local helpers; it cannot
place the loan in a tuple, record, or `Result`, serialize it, or return
a closure that captures it. The virtual and directory providers use the
same exact-key read grants for scoped file operations as for `readText`.
On callback exit, each file scope joins pending work and then releases its
cursor. Nested scopes finish from the innermost out. If cleanup fails
after a body failure, `run --json` keeps the primary failure and reports
the additional failures in the ordered `cleanup` array. A release error
after an otherwise successful callback becomes the result error.

Use `fs.streamFile(chunkSize, path)` when the stream should own the cursor
instead. The chunk size must be positive, and `path` can be an exact native
`Path` or a `String`. The stream opens the file on its first pull and yields
byte chunks until EOF. For example, `path → fs.streamFile(80) → takeUpTo(2)`
reads at most two chunks, then joins pending work and releases before
returning. A zero bound or `cancelStream` before collection does not open
the file. A stream callback cannot capture a cursor borrowed from `withFile`.

### Bind read access on the CLI

On `run` or `inspect`, choose a root with `--fs-root=DIR` and grant each
file separately with `--read=NAME`. Names are exact native paths relative
to the root. The root alone allows no reads. Without a root there is no
filesystem provider. A read grant allows whole-file, scoped and stream
reads, but never a write; [writes have their own grant](#bind-write-access-on-the-cli).
The file-to-text example reads at most 64 KiB.

```sh
tessera run examples/std-file-to-text.tes --args --stdout \
  --fs-root=examples --read=day1.txt -- day1.txt </dev/null
```

Omit `--read=day1.txt` to see `Read(Denied)`, or omit both filesystem
options to see `missing_provider` for `fs.read`. The directory provider
uses the same confinement described below and fails to bind if the host
does not support it.

[`std-word-count-cli.tes`](examples/std-word-count-cli.tes) uses the same
grants to print a sorted JSON table. It reads up to 8 MiB, lowercases
the complete text with Unicode context, and splits on whitespace.
Punctuation stays in the words. It rejects words longer than 64 Unicode
scalars after lowercasing and rejects a 129th distinct word.

```sh
tessera run examples/std-word-count-cli.tes --args --stdout \
  --fs-root=examples --read=day1.txt -- day1.txt </dev/null
```

[`std-word-count-stream.tes`](examples/std-word-count-stream.tes) produces
the same table with the same limits. It deliberately pulls one byte at a
time to exercise boundaries inside Unicode scalars and words.
`std.text.countUtf8Words` retains only the unfinished scalar, one
bounded word, and the bounded frequency table. It lowercases each
complete word with Unicode context; whitespace terminates that context.
It reports malformed UTF-8 at the original byte offset and prints
only after the input and limits have been checked.
Its `count` helper uses `?` twice to flatten the nested results into a
single `Result`: a read or decoding failure carries `Read(IOError)`, and
`WordTooLong` and `TooManyKeys` retain their original constructors from
`std.text`. The CLI adds argument and write errors through the same
checked propagation.

```sh
tessera run examples/std-word-count-stream.tes --args --stdout \
  --fs-root=examples --read=day1.txt -- day1.txt </dev/null
```

### Read bounded binary data with `std.bytes`

The [length-prefixed payload fixture](tests/fixtures/bytes-cursor.tes)
reads a big-endian `u16`, takes exactly that many bytes and searches
only that payload. The same program returns a recoverable truncation error
when the frame ends early:

```sh
tessera run tests/fixtures/bytes-cursor.tes - <<<'[[0,3,65,66,67],[66]]'
tessera run tests/fixtures/bytes-cursor.tes - <<<'[[0,3,65,66],[66]]'
```

- `view(bytes)` retains immutable input storage. `subview(view, start, end)`
  uses zero-based, half-open byte offsets relative to that view.
  `span(view)` instead gives offsets in the original input. A span is just
  two offsets; a view owns a reference to its source and remains usable
  after the original value or cursor goes out of scope. A small view can
  therefore keep a large input alive. Use `copy(view)` to materialize only
  its bytes when retaining the backing is undesirable.
- `find(view, needle)` returns the first view-relative offset of a complete
  match, or `None`. An empty needle matches at zero. `cursor(view)` starts
  at zero; `position` and `remaining` count bytes relative to that view.
  `readView(cursor, count)` returns a view and the next cursor. Negative counts
  return `InvalidRange`; insufficient bytes return
  `Truncated(requested, remaining)`. Zero bytes are valid at EOF.
- `readU8` returns `U8`. `readI8` and the `LE` and `BE` readers for
  `U16`, `I16`, `U32`, `I32` and `I64` return `Int`. Each returns the value
  and next cursor in a record. Reads do not mutate the original cursor.
  There is no unsigned 64-bit reader yet.
- `builder(capacity)` takes a nonnegative byte limit and does not allocate
  the full limit. `append(builder, bytes)` returns a snapshot sharing the
  original chunks. Older snapshots remain usable and can branch; branching
  may copy chunk references, not their contents. `finish(builder)` returns
  the concatenated bytes. An append beyond capacity returns
  `CapacityExceeded` before storing the chunk.
- `utf8Decoder(capacity)` bounds total source bytes. `utf8Feed(decoder, bytes)`
  returns complete text from this feed and the next decoder. It retains
  at most three unfinished bytes between calls. Empty chunks are allowed;
  call `utf8Finish` explicitly at EOF. A malformed scalar reports
  `InvalidUtf8(offset)` and an unfinished scalar at EOF reports
  `TruncatedUtf8(offset)`, both at the scalar's first byte from the start
  of the stream. A chunk above the remaining capacity is rejected before
  validation. Text from previous successful feeds stays available.

Both constructors return `InvalidCapacity` for a negative limit.
Byte offsets are independent of Unicode scalar and grapheme indices.
These APIs run on the CPU interpreter and require no provider grants or CUDA.

```sh
tessera run tests/fixtures/bytes-utf8.tes - <<<'[4,[240,159],[153,130]]'
```

### Search, edit and build Unicode text with `std.text`

Import `use std.text as text`. These pure operations run on the CPU
interpreter and in native builds, with the same data. With `--backend rust`, `upper`,
`normalize`, `graphemes`, `graphemeOffsets`, `isLetter`, `isUpper`, `isLower` and
`isSpace` are refused.
They use Unicode 18.0.0 casing, whitespace, extended grapheme and
normalization data.

| Operation | Semantics |
|---|---|
| `lower(text)` | Apply full default Unicode lowercase mapping in context, without locale tailoring or normalization. |
| `upper(text)` | The same for uppercase. `"ß"` becomes `"SS"`. |
| `trimStart(text)` / `trimEnd(text)` / `isBlank(text)` | Trim one side only; whether nothing but white space is left. |
| `trimWhere(test, text)` | Remove the runes that pass from both ends. |
| `trim(text)` | Remove leading and trailing Unicode `White_Space`. Interior whitespace, the BOM and zero-width space are preserved. |
| `find(text, needle)` | Return the first exact match as `Some` with a source-relative, half-open `ByteSpan`, or `None`. The empty needle matches at `0..0`. |
| `startsWith(text, prefix)` / `endsWith(text, suffix)` / `contains(text, needle)` | Whether the text begins with, ends with or contains the other exactly. |
| `removePrefix(text, prefix)` / `removeSuffix(text, suffix)` | The text without it, or unchanged if it is not there. |
| `stripPrefix(text, prefix)` / `stripSuffix(text, suffix)` | `Some` of the text without it, or `None` if it is not there. |
| `lines(text)` | The lines without `\n` or `\r\n`. |
| `repeat(text, count)` | `count` copies of the text. |
| `cut(text, separator)` / `cutLast(text, separator)` | `Some((before, after))` around the first or last match, or `None`. |
| `span(test, text)` | The longest start whose runes all pass, and the rest. |
| `splitOn(text, separator)` | The `Seq String` of pieces between exact matches, including empty ones. An empty separator matches at both ends and between runes. |
| `joinWith(separator, pieces)` | All pieces in order, with the separator between them. |
| `replaceFirst(text, needle, replacement)` | Replaces the first match only. |
| `replaceAll(text, needle, replacement)` | Replaces every match, found as in `splitOn`. |
| `split(text, separator)` | As `splitOn`, for a separator that may be empty. Split at left-to-right, nonoverlapping exact matches. Keep leading, adjacent and trailing empty pieces. No match yields a single piece, even for empty input. An empty separator returns `Err(EmptyNeedle)`. |
| `replace(capacity, text, needle, replacement)` | As `replaceAll`, but returns an error if the result would exceed `capacity` UTF-8 bytes. Replace all matches using the same rules as `split`. Do not search inserted text. Empty replacement deletes matches. The empty needle is rejected before checking capacity. |
| `normalize(text, form)` | `NFC`/`NFD` use canonical mappings; `NFKC`/`NFKD` also apply compatibility mappings. The `C` forms compose, and the `D` forms decompose. Import these constructors from `std.text` or qualify them. |
| `formatFixed(value, places)` | Write an F64 with 0 to 15 decimals, like Python's `{:.2f}`. Rounds the exact value, ties to even. |
| `padStart(text, width, fill)` / `padEnd(text, width, fill)` | Repeat a rune before or after the text until it has `width` scalars. |
| `isDigit(rune)` / `isLetter(rune)` / `isUpper(rune)` / `isLower(rune)` / `isSpace(rune)` | `isDigit` means 0 to 9. The others include all scripts. |
| `toUtf16(text)` | The UTF-16 units, as in Java and JavaScript. |
| `parseIntBase(text, base)` / `formatIntBase(value, base)` | Read and write a whole number in a base from 2 to 36. |
| `codePoint(rune)`, `fromCodePoint(code)` | Convert between a rune and its Unicode number. `fromCodePoint` returns `None` for surrogates and numbers outside Unicode. |

When exact text is not enough, `std.regex` searches with a regular expression.
The text comes first, then the pattern:

| Function | Result |
|---|---|
| `matches(text, pattern)` | Whether the pattern matches anywhere. Put it between `^` and `$` to test the whole text. |
| `find(text, pattern)` | The first `Match`, or `None`. |
| `findAll(text, pattern)` | Every `Match` from left to right, without overlaps. |
| `replace(text, pattern, new)` | Puts `new` in place of every match, exactly as written: `$1` has no meaning in it. |
| `replaceWith(text, pattern, function)` | Puts the result of `function` in place of every `Match`. |
| `split(text, pattern)` | The pieces between the matches, including empty ones. |
| `escape(text)` | A pattern that matches the text exactly, to put inside another one. |
| `group(found, number)` | The text of a group in parentheses, counted from 1; empty if it did not take part. |

A `Match` has its `text`, its `start` and `end` in bytes, and its `groups` as
`Seq (Option String)`.

```tessera
use std.regex as regex

titled(line: String) → String ←
  regex.replaceWith(line, "^ *([^ (]+): (.*)", m ↦ f"- __{regex.group(m, 1)}__: {regex.group(m, 2)}")

main(line: String) → (String, Seq String) ←
  (titled(line), regex.split(line, "[ ,]+"))
```

Write a pattern with a backslash as a raw string, `r"\d+"`, or write the
backslash twice, `"\\d+"`. The syntax is that of Rust's
[`regex`](https://docs.rs/regex/latest/regex/#syntax): there are no
backreferences and no lookahead, so finding one match, as `matches` and `find`
do, always takes time linear in the text. Finding every match can take
quadratic time with a pattern such as `.*[^A-Z]|[A-Z]`, which looks ahead to the
end of the text for each match. `\d`, `\w` and `\s` include characters of all
scripts; `(?-u:\d)` keeps to ASCII. An invalid pattern fails when it is used,
with the class `Precondition`. A native program that uses `std.regex` is about
1.8 MB larger, because it contains the search and the tables of all scripts.

Whole-number arithmetic on `F64` is in `std.math`: `floor`, `ceiling`,
`truncate` and `round` return an Int, and `round` sends ties to the even
number. `remainder(a, b)` has the sign of `a`, like `%` in Rust, C and Java;
`modulo(a, b)` has the sign of `b`, like `%` in Python. `abs`, `sign`, `min`,
`max` and `clamp(x, low, high)` work on single numbers. `gcd(a, b)` and
`powerInt(base, exponent)` work on whole numbers. `abs`, `sign` and
`seq.take` share a name with a built-in array operation, so write `math.abs(x)`
after `use std.math as math`.

`std.math` also has `exp`, `ln`, `log2`, `log10`, `power`, `sin`, `cos`, `tan`,
`asin`, `acos`, `atan`, `atan2`, `tanh` and `pi()` on a single `F64`. An `F64` is always
finite, so `ln(0.0)` and `power(-1.0, 0.5)` fail. `remainderF64(a, b)` and
`moduloF64(a, b)` are the remainders for `F64`; `moduloF64(-90.0, 360.0)` is 270.
`toRadians` and `toDegrees` convert angles. The results are the same in native
programs. They do not depend on the system's C library or on the model of an x86-64
processor; ARM is not tested. The built-in `exp` for arrays does use the C library, so
its last digit can differ from that of `math.exp(x)`. `compare(a, b)` is -1, 0 or 1.

`std.url` splits an address with `parse(text)` into `scheme`, `user`, `host`,
`port`, `path`, `query` and `fragment`, and `build` writes it again. `encode` and
`decode` handle `%20` and the like. `parseQuery("a=1&b=x+y")` gives
`[("a", "1"), ("b", "x y")]`, and `buildQuery` is its inverse. `parse` accepts every
text; `parseValid` returns `None` if RFC 3986 does not allow the address.
`encodePath` is `encode` for a whole path: it keeps `/` and the like.

`std.date` has calendar dates. `date.make(2024, 2, 30)` is `None`, because there is no
such day. `addDays`, `addMonths`, `weekday` and `dayOfYear` take a date, and `toDays`
counts from 1970-01-01, so subtract two of them for the days between. `parseDate` and
`formatDate` use `2026-12-23`. A `DateTime` adds the time and the minutes ahead of
UTC: `parseDateTime` reads `2026-12-23T10:05:00+01:00`, `withOffset(0, moment)` gives
the same moment in UTC, and `toUnixSeconds` and `fromUnixSeconds` convert. There are
no named time zones.

`json.field(name, value)` and `json.element(index, value)` look into a decoded value.

`std.bits` has `bitAnd`, `bitOr`, `bitXor`, `bitNot`, `shiftLeft`, `shiftRight`
and `countOnes` for whole numbers of any size in two's complement, where a negative
number has endless ones in front, as in Python. `shiftLeft` loses no bit; mask with
`bitAnd` to drop high bits. `shiftRight` keeps the sign, and `countOnes` fails for a
negative number. `std.bytes` writes whole numbers with
`writeU16BE(n)` and the like, one for each function that reads them, and fails
if the number does not fit. `bytes.toHex` and `bytes.fromHex` convert to and from
hexadecimal text, and `toBase64`, `fromBase64`, `toBase64Url` and `fromBase64Url` to
and from Base64. `bytes.decodeUtf8Parts` splits bytes into `Ok(text)` and
`Err(malformedBytes)`, so a program can keep or escape what is not UTF-8.

`std.path` also handles paths that are plain text, the same on every system and
without looking at files: `joinText(["/a/b", "../c"])` is `"/a/c"`. See also
`normalizeText`, `baseName`, `directoryName` and `extension`. `net.isIPv4`,
`net.isIPv6` and `net.isAddress` test the form of an address.

Exact matches compare scalars without case folding or normalization, and
can start or end inside an extended grapheme cluster. `length` and the
built-in `slice` on strings use scalar positions. `scalarOffsets(text)`
and `graphemeOffsets(text)` map zero-based scalar and extended grapheme
positions to UTF-8 byte offsets. Both include the terminal offset, so empty
input yields `[0]`. Look up two grapheme offsets to slice an intact cluster
range with `sliceBytes(text, start, end)`. This function accepts half-open
byte ranges only when both endpoints are scalar boundaries; it returns
`Err(InvalidRange)` for an out-of-range, negative, reversed, or mid-scalar
range, even if that range is empty.

```sh
tessera run tests/fixtures/text-search.tes - <<<'["e\u0301👩‍💻","\u0301",3,14]'
tessera run tests/fixtures/text-search.tes - <<<'["é","",1,1]'
tessera run tests/fixtures/text-edit.tes - <<<'["🙂a🙂","🙂","-",3]'
tessera run tests/fixtures/text-edit.tes - <<<'["abc","","-",3]'
```

`builder(capacity)` starts an immutable text snapshot. `append(builder,
text)` accepts complete `String` fragments and returns a new snapshot; keep
the old one to retry or branch. `finish(builder)` concatenates those
fragments verbatim. `join(capacity, separator, pieces)` inserts the separator
between pieces, returns empty text for no pieces, and preserves empty
pieces in a nonempty sequence. `formatInt(value)` prints a signed `Int`
in ASCII decimal; `formatSignedInt(value)` also writes `+` for zero and
positive values. Use these fragments or ordinary `f"…"` interpolation with
the builder. These APIs don't apply locale-specific formatting or escaping.

`parseInt(text)` and `parseF64(text)` read a number and return
`Err(⟨offset, code⟩)` if the text isn't one. The whole text must match: trim
it first if it may have spaces.

| Function | Accepts | Result |
|---|---|---|
| `parseInt` | `[+-]?[0-9]+` | `Int`. Values outside 64 bits return `OutOfRange`. |
| `parseF64` | `[+-]?([0-9]+(.[0-9]*)?\|.[0-9]+)([eE][+-]?[0-9]+)?` | The nearest `F64`, ties to even. Values that round past the largest `F64` return `OutOfRange`. Very small ones round to zero. |

`.5` and `5.` are numbers. `inf`, `nan`, digit separators and non-ASCII digits are errors.
`offset` counts UTF-8 bytes. `ExpectedDigit` and `ExpectedEnd` point at the
first character that doesn't fit, and `OutOfRange` at the start of the number.
`parseF64(f"{x}")` returns exactly `x`. For JSON numbers, use
`json.decimalInt(token)` and `json.decimalF64(token)`, which follow the same
rules. Use `getOr(text.parseInt(word), 0)` when a default is enough.

The capacity for a builder, join or replace counts **output UTF-8 bytes**.
A negative capacity returns `ByteError(InvalidCapacity)`, and the first
append that would go over capacity returns `ByteError(CapacityExceeded)`.
The limit bounds the materialized output; `replace` first materializes the
split pieces, and the builder encodes each fragment before appending.
For incoming bytes, use `std.bytes.utf8Feed` and `utf8Finish` with a separate
input byte limit. A successful feed can emit only part of an extended
grapheme cluster; normalize after joining if the input may contain combining
sequences across chunks.

```sh
tessera run tests/fixtures/text-builder.tes - <<<'[8,"é","🙂","ß",42]'
tessera run tests/fixtures/text-utf8-builder.tes - <<<'[7,[[101],[204],[129],[240],[159],[153],[130]]]'
tessera run tests/fixtures/text-utf8-builder.tes - <<<'[7,[[101],[204],[129],[240],[159],[255]]]'
```

Tessera composes search and builders from `std.bytes`, and implements
replacement, joining, and formatting as ordinary library functions.
Private CPU kernels traverse native UTF-8 for exact splitting, byte-range
validation and offset enumeration, avoiding repeated suffix copies and
scalar rescans. Trimming, grapheme segmentation and normalization use
the toolchain's pinned Unicode tables.

### Compose streaming grammars with `std.parse`

Import `use std.parse as parse`. Grammars operate on bytes, retain their
current position and grammar state between chunks, and produce typed values.
For a complete document, sequence your grammar with `end(())`. Without
`end`, a successful prefix parse reports where it stopped, even when the
last chunk contains more bytes.

| Combinator | Result |
|---|---|
| `literal(bytes, label)` | The exact matched `Bytes`. |
| `satisfy(predicate, label)` / `peek(predicate, label)` | One `U8` accepted by `predicate`. `peek` leaves that byte unconsumed. |
| `pure(value)` / `end(value)` | `value`, consuming no bytes. `end` succeeds only at EOF. |
| `sequence(left, right)` | The tuple `(leftValue, rightValue)`, in that order. |
| `alternative(left, right)` | The left match if possible; the right branch is tried only if the left fails before consuming any bytes. Both branches must produce the same type. Factor a common prefix before choosing a branch. |
| `repeat(grammar, minimum, maximum)` | A `Seq` in source order. A mismatch before the next item ends the repetition if the minimum is met. Failure after an item starts is an error. Bounds must satisfy `0 ≤ minimum ≤ maximum`. An item that succeeds without advancing fails with `noProgress`. |
| `mapValue(mapper, grammar)` / `spanned(grammar)` | A mapped value or a record with `value` and `span`. |

Use `start(grammar)` to open a session, `feed(grammar, session, chunk)` to
return a new snapshot, and `finish(grammar, session)` to signal EOF.
Use the same grammar for all calls on a session. `status(session)` returns
`None` while more input is needed and `Some(Ok(match))` or `Some(Err(error))`
once terminal. Empty chunks do not signal EOF, and feeds after a terminal
status leave it unchanged. A match holds `value` and a half-open `span`;
all offsets are absolute byte positions starting at zero. `spanned` also
records the span of a subgrammar, including empty spans for lookahead.

An error reports `span`, `code`, `expected` labels and `committed`. An
unexpected byte occupies one byte in the error span. An unfinished match
at EOF reports `unexpectedEnd` with an empty span. If both alternatives
reject their first byte, their expected labels appear in branch order.
`committed` means the failure cannot fall back to another branch.

The [fixture](tests/fixtures/backends/parse-stream.tes) matches `yes` or
`no` followed by one to eight UTF-8 spellings of `é`. In this run the
first spelling straddles a chunk boundary:

```sh
tessera run tests/fixtures/backends/parse-stream.tes - <<<'[[[121,101,115,195],[],[169,195,169]]]'
tessera run tests/fixtures/backends/parse-no-progress.tes - <<<'[[],0,3]'
```

These combinators run on the CPU interpreter and support standalone CPU
builds. Lookahead is one byte; the driver does not retain or replay input
chunks. Repetition collects a strict sequence with repeated copies, so
choose a bound appropriate to the grammar. The combinators compose finite
grammar definitions, including bounded repetition.

For recursive JSON documents, `std.json.decodeChunks(chunks, limits)`
accepts a `Seq Bytes` and treats its end as EOF. It keeps the JSON parser's
frames and completed values across chunks and reports the same byte
offsets, decoded paths and limits as `decode`. It retains up to the byte
limit plus one byte, reassembles that input as new chunks arrive, and may
retry an unfinished token or whitespace run. It uses the same JSON
lexical primitives as the one-shot decoder. `decodeChunks` currently
requires the interpreter's byte builder. The
[conformance tests](tests/json_conformance.rs) compare both paths across
chunk boundaries and against the malformed JSON corpus.

### Print and round-trip fixed binary frames with `std.parse`

A `parse.Frame` describes a literal `prefix: Bytes`, a `payloadWidth: Int`
in bytes, and a literal `suffix: Bytes`. Empty literals and zero-width
payloads are allowed. The payload can contain any bytes, including
the framing literals.

* `printFrame(format, limit, payload)` emits the three segments in order.
* `parseFrame(format, limit, source)` reads one complete frame. It checks
  both literals in one loop, skips over the opaque payload, and returns
  the payload and the half-open span of the whole frame.
* `parseFrameReference(format, limit, source)` reads the same format
  with the streaming combinators and a fixed-width payload grammar. It
  visits each byte; both readers copy the payload only after a match.
* `frameRoundTrip(format, limit)` generates a callable obligation for
  that description and byte limit. Given a payload, it checks both
  readers against `Ok(payload)` and the whole-frame span after printing.
  It returns `Ok(true)` if both agree, `Ok(false)` on a disagreement,
  or the print error if the payload cannot be represented. This is an
  executable check for the supplied value.

The `limit` bounds total wire bytes, including framing. Both readers and
the printer first reject a negative limit (`invalidCapacity`), a negative
width (`invalidBounds`), or a description too large for the limit
(`capacityExceeded`), at `[0, 0)`. A reader then rejects input over the
limit at `[limit, limit + 1)` before checking syntax. The printer rejects
a wrong payload width (`invalidPayloadLength`) at `[0, 0)` before
allocating output. These checks bound wire size; callers still provide
the input as an already materialized byte sequence.

Within the limit, the first wrong literal byte or trailing byte gives
`mismatch`; missing bytes give `unexpectedEnd` at EOF. The expected label
identifies `prefix`, `payload byte`, `suffix`, or `end of input`. Syntax
errors are committed once any byte has matched. The frame API takes a
single complete `Bytes` value. Both readers keep constant-size scan state
apart from the input and returned payload. On a successful read the fused
loop takes one step per literal byte; the reference takes one step per
wire byte plus EOF.

```sh
tessera run tests/fixtures/backends/parse-frame.tes - <<<'[{"prefix":[60,91],"payloadWidth":2,"suffix":[93,62]},6,[0,255],[60,91,0,255,93,62]]'
tessera run tests/fixtures/backends/parse-frame-invalid.tes - <<<'[[60,91,0,255,93,33],[255],6]'
```

The second fixture reports a suffix mismatch at byte five and a
print-side payload-width error from the obligation.

### Round-trip text with ordinary Tessera functions

[`textFormats.tes`](examples/textFormats.tes) reads and writes the
word-count report as JSON `[word, count]` pairs. The reader uses the
`std.json` default limits and accepts any pair order. It rejects duplicate
decoded keys and counts that are not signed 64-bit decimal integers.
JSON syntax errors report a byte offset and path; a report schema error
identifies the row and, when applicable, the key or count field.

The same module reads and writes sentences such as `B is +17,-161 from A`.
The coordinates require an ASCII sign. A name is a nonempty Unicode
token with no ASCII space, tab, carriage return, or newline. The writer
preserves the exact name spelling and writes the shortest signed decimal
form (`-0` becomes `+0`). Parse errors name a field and give a zero-based
Unicode scalar offset in the line.

[`text-format-roundtrips.tes`](examples/text-format-roundtrips.tes)
takes report byte arrays, sentence strings, and position records in that
order. It returns the parsed values and canonical text for the first two
inputs, and the result of printing and reading each position record:

```sh
tessera run examples/text-format-roundtrips.tes <<'EOF'
[[[91,93]], ["B is +17,-161 from A"], [{"name":"β","dx":0,"dy":-1,"base":"A"}]]
EOF
```

### Bind an OS directory in a Rust host

Construct `DirectoryProvider::new(root)` with a `std::fs::File` handle
the launcher has already authorized as the root directory, then use it
with `EffectBindings::new`. Check the constructor result before launch:
the provider requires Linux 5.6 with `openat2`. Before Linux 7.2, which
can refuse special files itself, it also requires procfs at `/proc`. The
constructor chooses the way once and refuses if neither works. The handle
continues to refer to the same directory if the launcher path is renamed or
replaced.

File operations accept exact relative names such as `settings/theme`,
with no empty, `.` or `..` components. Resolution through the final open
rejects symlinks (including ones that point inside the root) and mount
crossings. Reads and writes reject special files and files with more than
one hard link at the time of the handle check. Use a trusted filesystem
where users outside the launcher's trust boundary cannot create hard
links to the files while they are in use. Reads use the byte limits below.
`writeText` may create a file or truncate one and may leave
partial contents on an I/O failure. In a sticky directory that others can
write to, such as `/tmp`, Linux refuses `writeText` on the file of another
user (`fs.protected_regular`). Before Linux 7.2 the provider applies the
strictest form of that rule itself, also where the setting is off.

`rename` and `tryRename` have the `fs.write` effect. Both names need
separate exact write grants from every policy. The directory provider
only renames direct children of the root: Linux cannot atomically
verify containment of separately resolved parent directories during a
rename. It renames directory entries, which can move a directory and
its subtree or replace a symlink itself; it never follows a symlink at
either endpoint. Grant rename endpoints only when those entry changes
are intended.

### Bind write access on the CLI

`--write=NAME` on `run` or `inspect` means that the program may write
`NAME`, by any operation: `replaceFileAtomic`, `writeText` or
`tryWriteText`. `rename` and `tryRename` need a write grant for both names.
Like `--read=NAME`, it is one exact name under `--fs-root=DIR`. The root
alone allows no writes, a write grant does not allow reading, and `inspect`
writes just as `run` does.

```sh
mkdir demo-store
printf '%s\n' '{"x":"1"}' > demo-store/store.json
printf '%s\n' '["put","store.json","x","2"]' |
  tessera run examples/persistent-store.tes \
  --fs-root=demo-store --read=store.json --write=store.json
# ⟨result: Ok(Saved())⟩
```

Without `--write=store.json` this returns `Replace(Denied)` and leaves the
file alone. Without `--fs-root` it stops with `missing_provider` before it
does anything. `replaceFileAtomic` needs one of the file systems named below;
on others it returns `Unavailable`. Native builds take the same flag.
The Rust backend refuses `writeText` and `rename` at build time.

### Write all bytes or replace a file durably

The `writeAll` operation is available to Rust hosts as
`tessera::modules::write_all(&mut writer, bytes)`. It loops on short
writes, retries interruptions and returns `WriteAllError` on zero
progress or any other write failure. `WriteAllError.written` counts the
prefix accepted by the writer and `source` contains the I/O error.
Flushing, syncing and closing are separate operations. Tessera's
`withFile` currently lends read-only handles; use `replaceFileAtomic`
for a durable write from Tessera.

`std.fs.replaceFileAtomic(path, bytes)` takes a `String` or native `Path`
and a `Bytes` value, returns `Result Unit IOError`, and has the
`fs.write` effect. It needs an exact write grant for its
destination in every policy. Bind an opted-in
`DirectoryProvider::new(root)?.with_atomic_replacement()?` in Rust.
Only direct children of the authorized root are accepted. This setup
requires an fsync-capable directory handle on local Linux ext, XFS or
Btrfs. Use a case-sensitive directory on trusted storage and keep other
directory writers from changing reserved `.7317-` entries. The ordinary
directory provider, `VirtualProvider`, and the current `World` text
model fail preflight for this operation.

Replacement writes an exclusive temporary file in the same directory,
flushes, syncs and closes it, then renames it over the destination and
syncs the directory. The result is a new file with mode `0600` less the
umask, even if the old one was readable by others. Its owner, group, ACLs
and extended attributes are not carried over either. A destination
symlink is replaced as an entry. A failure before rename leaves the
destination unchanged and attempts to remove any temporary. Running out
of space or quota before rename returns `DiskFull`. An error
`CommitDurabilityUnknown` means a post-rename directory sync failed or
the rename reported an ambiguous I/O error. Reopen the destination to
learn what is visible now; this does not establish what would survive
power loss. A process killed before the rename leaves its temporary file
behind, and nothing removes it later. Its name is `.7317-` and 32 hex
digits; you can delete such files when no writer is running. The trusted Rust API `DirectoryProvider::replace_file` reports
the primary phase and any secondary close or cleanup error.
An open `withFile` cursor still reads its original file after replacement;
a new open sees the replacement. When a callback propagates
`CommitDurabilityUnknown`, any enclosing scope's cleanup error is secondary
to that failure.

### Run the single-writer store

[`persistent-store.tes`](examples/persistent-store.tes) stores string keys
and values in one UTF-8 JSON object. `get` returns `Found(value)` or
`Missing`. `put` validates the whole existing object, updates one key,
encodes the complete next map, and returns `Saved` only after
`replaceFileAtomic` succeeds. Invalid JSON, duplicate keys, non-string
values and documents outside the standard JSON limits are rejected.
Use an existing store file; initialize a new one with `{}`.

Use [`tessera run --write=NAME`](#bind-write-access-on-the-cli) or the
example launcher to bind a supported directory and exact file grants. With
the launcher, in a fresh directory on a supported local Linux filesystem:

```sh
mkdir -p demo-store
printf '%s\n' '{"x":"1"}' > demo-store/store.json
cargo run --example persistent_store -- demo-store store.json put x 2
cargo run --example persistent_store -- demo-store store.json get x
```

Keep writers serialized outside the application: concurrent puts can
read the same old map and overwrite each other's changes. If `put`
returns `Replace(CommitDurabilityUnknown)`, it did not acknowledge the
write. A subsequent `get` reports the visible version at the time it
opens the file.

Run the same Tessera entry against the virtual `files/2` provider:

```sh
tessera sim examples/persistent-store.tes --json
cargo test --offline --test persistent_store --test replay --test replay_regression
```

The store scenarios update synthetic `x` from `"1"` to `"2"`. They check
that a short temporary write followed by disk full preserves `"1"` across
restart and removes the temporary, that a directory-sync failure can
recover either complete version according to the chosen model, and that
an acknowledged update recovers `"2"` after power loss. The tests also
replay the store entry's interrupted replacement and run the
[F17 strict replay and reviewed regression](notes/observability/replay.md#propose-and-review-a-synthetic-regression).

To observe ordered effects from a Rust host, create an authorized
[`observe::effects::EffectTrace`](notes/observability/collection.md#ordered-effects-and-simulation)
and attach it with `EffectBindings::with_trace`. Read the pending metadata
after the call. The view shows provider attempts, modeled results and
reported commits without including file paths or contents. A simulated
world can also record timer handoffs with its virtual clock.

### Bounded reads

| Call | Returns | Effect |
| --- | --- | --- |
| `std.fs.readBytes(path, limit)` | `Bytes` | `fs.read` |
| `std.fs.tryReadBytes(path, limit)` | `Result Bytes IOError` | `fs.read` |
| `std.fs.readText(path[, limit])` | `String` | `fs.read` |
| `std.fs.tryReadText(path[, limit])` | `Result String IOError` | `fs.read` |
| `std.io.readBytes(limit)` | `Result Bytes IOError` | `io.stdin` |
| `std.io.readText(limit)` | `Result String IOError` | `io.stdin` |

File paths are exact `Path` or `String` provider keys; native names are
never converted to display text for lookup. Limits are nonnegative `Int` byte
counts. Omitting the file text limit uses **8 MiB (8,388,608 bytes)**.
A read succeeds only at EOF. A byte beyond the limit gives `LimitExceeded`
and no partial value; zero permits only empty input. For streams the
overflow probe consumes that extra byte. A negative or non-representable
limit gives `InvalidLimit` without reading. The non-`try` file calls stop
the run on a modeled error.

Text is strict UTF-8. It preserves CRLF, lone CR, and non-normalized text.
An invalid or truncated sequence gives `InvalidUtf8` with the zero-based
byte offset of the start of the malformed sequence. Positive short reads
are progress; `WouldBlock` gives `NoProgress`. The built-in collectors
retry interrupted reads and give `Interrupted` on the sixteenth
consecutive interruption. A denied request is never attempted.

The ordered CPU interpreter supports these operations with explicit
providers. Rust embedders can use `DirectoryProvider` (supported Linux
kernels) or `VirtualProvider` for files, `StreamProvider::with_stdin` for
an input reader, and `VirtualProvider::with_stdin` for in-memory input.
The simulation world models bounded files with `TextFilesV1` and standard
input with `ProcessV1`. Native builds support these operations too. The Rust
backend refuses those on standard input.

### Bind CLI input and output

Use `tessera run PATH INPUT --stdin` (or `inspect`) to give `std.io` access
to process stdin. The program must be a path. Its arguments come from the
file `INPUT`, because stdin is no longer free for them. A program without
parameters needs no `INPUT`: `tessera run tool.tes --stdin < data`. If the
package declares `[grants]`, it must also set `stdin = true`.

Use `tessera run PATH INPUT --stdout` (or `inspect`) to bind language
output to the process stdout. Each `print` writes a line before the CLI
prints the final result. The launcher reads arguments from `INPUT`
(or stdin for `-`). The argument file itself is not accessible through
`std.io`. A top-level I/O `Err` gives a nonzero exit without
rolling back earlier effects. A program from `tessera build` takes the same
flags: `./tool --stdin --stdout < data`.

For ordinary numerical randomness, `tessera random system-seed` explicitly
requests an OS seed and prints a reusable JSON key. Save the key to replay
subsequent draws. Edition 1 also ships [`std.random`](notes/language/systems.md#numerical-sampling-v1)
for pure, reproducible numerical draws from Tessera. To obtain a key from
the OS inside a program, call `std.random.systemSeed()` through an import
and pass `--random-system` to `tessera run` or `inspect`. This opts into
`random.system`; a package with a `[grants]` table also needs
`random_system = true`. The operation returns `Result Key RandomError`.
A program from `tessera build` takes the same flag. The Rust backend refuses
`systemSeed`.
Rust applications and simulation worlds can use the
[typed seed provider and separate stream roots](notes/language/systems.md#system-seeds-and-simulation-streams-v1).

### Bind secure entropy

Use `tessera run PATH INPUT --crypto-entropy` with
[`std.crypto`](notes/language/systems.md#secure-provider-v1). A package
with a `[grants]` table also needs `crypto_entropy = true`. The
[signing fixture](tests/fixtures/std-crypto.tes) generates an opaque Ed25519
key, signs a message, and verifies the detached signature:

```sh
printf '["example"]\n' | tessera run tests/fixtures/std-crypto.tes - --crypto-entropy
# ⟨result: Ok(true)⟩
```

Use `entropyStatus(secureBytes(n))` to handle the typed outcome of a secure
bytes request without disclosing the bytes. `publicKey` and `signMessage`
return public data or propagate the generation error. Execution that holds
secrets cannot be inspected or recorded, and simulation cannot bind
production entropy.

### Simulate an entry from Rust

Use `tessera::simulation::compile(&linked)` with a linked typed scalar
entry, and create a fresh `simulation::World::new(config)` for each
independent run. `Config::new(seed, budgets)` starts with no provider
models, files, arguments or environment. Select `ProviderVersion::TextFilesV1`
and/or `ProviderVersion::StdoutV1` in `config.providers` as needed and
populate `config.files` with exact virtual keys. Call
`world.run(&plan, input, inspect, &operator, &package, &delegated)`;
`input` uses the interpreter's usual argument format (JSON for text and
collection entries). Provider preflight and the existing grant checks
still apply.
Inspect committed effects with `world.file(key)` and `world.stdout()`.

To inject a fault, finish setup and call `world.arm_faults` with
`simulation::FaultRule` values. Each rule names an operation and its exact
resource (for example `Operation::WriteText("config".into())`), the task
(`TaskId::ROOT` for a synchronous entry), a one-based occurrence since arming,
and the modeled `modules::IoError`. A write fault returns `Unavailable`
without replacing or creating the file. A read fault can return `NotFound`
even for an existing file. A `try*` operation returns the injected error as
an ordinary `Result`; the corresponding bare operation fails execution.
`world.transitions()` shows dispatched operations in order, including their
modeled outcomes and whether a fault fired. `world.register_invariant`
takes a named read-only check of the world and most recent transition.
A failed check stops the world at that boundary; the logged transition
and its effects remain visible.

For deterministic numerical system seeds from Rust, select
`ProviderVersion::RandomSystemV1` and call
`world.system_seed(&operator, &package, &delegated)`. All three must grant
`random_system`; no OS seed is requested. Use `world.diagnostic_choice`
for sampling that must not spend simulation fuel or events.

`Stop::Failed` carries the execution failure. `Stop::Inconclusive` identifies
which simulation budget prevented completion: scalar instruction fuel,
modeled events, or the inclusive virtual-time horizon. Limit exhaustion
stops the world; earlier effects stay committed.

The Rust harness supplies arguments, environment, wall time and virtual
timers through the world API. These are separate from entry arguments.
Calling `advance_to_next_timer` jumps time and returns the due
timers in stable order. Select `ProviderVersion::VirtualMonotonicV1` for
`std.time` clock effects and grant the required clock or timer rights.
Preflight rejects missing models even in branches that would not run.
See [deterministic simulation](notes/language/systems.md#deterministic-simulation)
for the execution model.

### Inspect resumable task calls

In a spawned scalar task, ordinary calls through nested helpers, selected
branches, `Result` boundaries, origin scopes, and ordered `map`, `tryFold`,
`loopFuel`, `loopDecreasing`, and segmented callbacks can suspend. A
`sleep` or `yield` resumes after the operation; a
blocked channel send or receive retries that operation after readiness.
Completed arguments, earlier effects and completed iterations are not
replayed. Ordered callbacks still visit items in input order and stop on
the first checked failure. Segments reset the seed at each boundary;
origin scopes retain their witnesses across resume and still reject
callbacks that schedule tasks.

Set `inspect` to `true` in `World::run` to see each parked task frame beside
the scalar steps. A `task frame` line identifies the resume operation and
lists the live slot numbers and types. The slot numbers are local to that
lowered plan. A suspended loop also carries its progress and any partial
result. Cancelling a child discards its continuation, removes its timer or
channel wait and runs the task's existing resource cleanup.

Run `cargo test --locked --offline --test resumable_frames` for
[examples](tests/fixtures/tasks) of nested sleep and receive, an ordered
map compared with a direct sequential run, cancellation with an owned
file, and arithmetic failure after resume.

Scope owners still drive their children directly. Scoped file callbacks and
latent stream pulls do not park their callback stacks, so a `sleep` inside
one holds up the other tasks. Frames are in-memory interpreter state;
these slot numbers and resume positions are not a checkpoint format.

### Run a task pair or bounded concurrent map

```tessera
use std.task as task

double(x) : Int → Int ← x * 2

main(items) : Seq Int → (String, Seq Int) ←
  task.both(unit ↦ "doubled", unit ↦ task.mapConcurrent(2, double, items, []), [])
```

`task.both(left, right, rights)` starts two deferred `Unit` callbacks in
a fresh child scope and returns `(leftResult, rightResult)`.
`task.mapConcurrent(limit, body, items, rights)` takes a sequence or vector and starts
at most `limit` children at once (`1` to `256`). Finished children free a
slot for the next item, and results are returned in input order. An empty
sequence starts no children. A child waiting for a nested group suspends
while eligible sibling tasks continue.

Rights are capability names shared by the group's callbacks. Each
delegation intersects the caller's rights with operator, package and
dependency grants. Task resources, streams and scoped origins cannot
cross into group callbacks or escape in their results. Callbacks can
acquire resources in their own scopes.

Pass an absolute monotonic `Instant` as the final argument to
`task.bothUntil` or `task.mapConcurrentUntil`. They require
`time.monotonic` and `time.timer`; callback rights are delegated separately.
They return `Some(results)` on completion before the deadline and `None`
on expiry (including a tie with pending work). No partial result is
returned. The first checked failure observed by the scheduler is the
primary failure and cancels unfinished siblings; a callback's `Err` is
ordinary result data. The same simulation schedule/replay selects the
same failure. Cancellation drops suspended descendants, cancels their
timers and releases their resources before returning.

A task can be cancelled before it starts and
[while it waits](notes/language/expansion.md#cancellation-points), such as
in `sleep`, `yield` or a blocked `receive`, and at no other time. In this
callback, a failure or a deadline can stop the order during the sleep, but
never between the last two lines:

```tessera
ship(order) ←
  _ ← clock.sleep(clock.milliseconds(30))
  _ ← reserve(order)
  confirm(order)
```

If there has to be a wait between two such effects, put it in a bracket.
`task.bracket(resource, body, release)` calls `body(resource)` and returns its
result. Once `body` has started, `release` runs exactly once, however `body`
ended:

```tessera
use std.task (Failed, Cancelled)

settle(order, outcome) ← match outcome
  Ok(_) → confirm(order)
  Err(Failed) → undo(order)
  Err(Cancelled) → undo(order)

ship(order) ←
  _ ← reserve(order)
  task.bracket(order, order ↦ pack(order), settle)
```

`release` cannot be cancelled, so it can retry with pauses, send, join and
start tasks. The [rules for release](notes/language/expansion.md#release)
say who waits for it and when it does not run. It also runs when Ctrl-C or
SIGTERM [stops the program](notes/language/expansion.md#signals).

Write a program that runs until it is stopped, such as a poller, with
`task.serve` or `clock.every`:

```tessera
use std.task as task
use std.time as clock
use std.io (printOrFail as print)

poll(unit) : Unit → Unit ← print("poll")

main() : () → Unit ←
  clock.every(clock.milliseconds(10000), poll, reason ↦ print("stopped"))
```

`task.serve(next, work, shutdown)` calls `next`, gives the result to `work`,
and repeats. On Ctrl-C, SIGTERM or SIGHUP, or after `task.requestStop()`, the
loop ends the wait in `next` but lets `work` finish. It then returns
`shutdown(reason)`, and the program ends normally. Write `reason ↦ ()` if
nothing is left to do. `clock.every` is the same loop for work at fixed times.
A second Ctrl-C does not wait for `work` or `shutdown`.
[Its rules](notes/language/expansion.md#loops-that-run-until-the-program-stops)
say which waits end and what a second signal does.

Native builds run brackets and these loops too.

`tessera run`, simulations and native builds cancel a program at the same
points. The one exception is a wait of a task inside its own `withFile`: it cannot be
cancelled, and [native builds refuse it](#what-native-builds-refuse).

These groups run cooperatively in the CPU interpreter and in
[standalone CPU builds](#deploy-the-http-worker). A deadline does not
interrupt long pure work, a file call or a `connect` in progress. Task groups
are rejected before launch under `--max-work`, `--max-memory`, or
`--require-termination`. In simulation, use a `World` to
control timers and replay scheduler choices. See the [task fixtures](tests/fixtures/tasks) and run
`cargo test --locked --offline --test tasks --test resumable_frames`.

### Validate an order service against a machine

The [order service](examples/order_service.tes) uses `task.mapConcurrent`
to admit at most two orders at a time and `task.both` to fetch the item and
delivery label before shipment. Each order receives payment, cancel and
ship signals in a FIFO. In `World`, delayed tasks deliver these signals on
virtual time. The scheduler can choose either equal-time producer first.
A three-tick deadline closes an order still waiting for payment; a later
payment is refunded. A second shipment request after dispatch changes
neither the order nor the provider.

Run the seeded campaign and replay:

```sh
mkdir -p target/tmp
TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 \
  cargo test --offline --locked -j2 --test order_service
```

The [harness](tests/order_service.rs) checks each handled signal against
an independent pure machine. It compares intermediate decisions with
provider operations and checks delivery counts and times, return order,
and reservation release. The campaign observes both winners of the
cancel/payment race and exercises timeout followed by late payment.
A separate fault rejects the refund write and verifies that the scope
releases its reservation and cancels pending work on failure.

The [negative entry](examples/order_service_duplicate.tes) writes a
second shipment for an already shipped order. The oracle catches the
second write even though the final text file and order state agree with
the correct service. The test deletes unrelated orders and signals,
checks that removing any one of the three remaining signals makes the
failure disappear, then replays the
[saved input and scheduler choices](tests/fixtures/simulation/order-service-duplicate-replay.json)
under a different seed against both entries.

This is bounded evidence from the CPU interpreter and its virtual file
and clock providers. Intake overlaps across orders, and sibling tasks
race within an order. The current interpreter drives each nested
`task.scope` directly, so the separate order handlers do not interleave
while those scopes are running. The fixture assumes unique order IDs and
one payment identity per order. A successful virtual shipment write is
the modeled outcome; this does not establish external delivery,
durable deduplication or eventual refund.

### Run native simulation scenarios

Place `sim "name"` declarations in the selected application source, next to
its typed scalar `main`. Declarations are omitted from production builds.
For example, when `main(path, replacement)` returns an I/O `Result`:

```tessera
sim "failed write preserves the prior contents"
  seed 42
  setup
    sim.model("text-files/1")
    sim.writeFile("config", "prior")
    sim.grantWrite("config")
  fault
    next writeText("config") fails Unavailable
  run
    outcome ← main("config", "replacement")
  expect
    after writeText("config") sim.file("config") = "prior"
    outcome = Err(Unavailable)
    sim.file("config") = "prior"
```

```sh
tessera sim app.tes --list
tessera sim app.tes --only 'failed write preserves the prior contents' --json
tessera test --sim app.tes --seeds 4 --faults 2 --schedules 2 --json
```

`setup` selects models with `sim.model(...)`. `files/1` provides durable,
exact-key virtual files and writable handles; `process/1` provides virtual
stdin, stdout, stderr and restart. The narrower `text-files/1`, `stdout/1`,
`stderr/1`, `arguments/1`, `environment/1` and `random-system/1` models are
also available. Grant each capability separately with `grantRead(path)`,
`grantWrite(path)`, `grantStdin()`, `grantStdout()`, `grantStderr()`,
`grantArgs()`, `grantEnv(name)` or `grantRandomSystem()`. Denied requests
consume neither stream input nor fault occurrences. `writeFile`, `writeBytes`,
`stdin`, `args`, `env` and `epoch` supply initial state. `limits(fuel, events, horizon)`
overrides the defaults of 100,000 scalar instructions, 1,024 events and
60 seconds of virtual time (the horizon is expressed in nanoseconds).
The app never receives host providers or harness bindings. Call arguments
are JSON-shaped literals with Tessera text escapes; the typed interpreter
checks them against `main`.

An ordered `run` can invoke `main` more than once and use
`sim.timer(source, delay)`, `sim.advance()` and `sim.correctWall(timestamp)`.
Use a quoted name on each additional `run` to declare another schedule.
In `fault`, `at N` matches the Nth admitted occurrence. Prefix a rule with
`optional` to make it selectable by a fault mask; required rules always arm.
Add `task N` before `next` or `at N` to match a specific process epoch
(the default is zero).
In `expect`, use `always` for a state check after every application effect,
or `after OPERATION` for one specific operation and resource.
End-of-run checks also support `outcome is Ok`, `outcome is Err`,
`sim.output(outcome)` for the rendered entry result, `sim.stdout()`,
`sim.stderr()`, `sim.now()`, and `sim.wallNow()`. A missing file compares equal to `None`.

`files/1` lets the harness bind the result of `sim.openTruncate(path)` and
pass the binding's name as text to `sim.writeHandle(name, data)` and
`sim.closeHandle(name)`. Opening commits truncation immediately; a failed
write commits zero bytes. `sim.acknowledge(name)` stores a prior call or
handle operation's I/O outcome in the harness. `sim.restart()` closes
handles, discards pending timers and starts a new epoch at the next
`main` call. Files, stream state and acknowledgments survive. With
`process/1`, final assertions log check boundaries and each spends one event.
See the [native F17 fixture](tests/fixtures/simulation/f17-read.tes) for
the seven transition records of a failed preservation check.

Select `files/2` to test visible and durable state independently.
Enable atomic replacement with `sim.atomicRename("persists_on_directory_sync")`
or `"persists_on_rename"`. A replacement fault uses the same task and
occurrence selector as other faults, with a `with({...})` script:

```tessera
  fault
    next replaceFileAtomic("checkpoint") with({"writes":[{"limit":1}],"crash":{"crash":"power_loss","point":"after_rename"}})
```

Write steps accept `{"limit":N}`, `"interrupted"` or `"disk_full"`.
`"fail_directory_sync": true` models uncertain durability after rename.
`outcome is Crashed` permits the harness to continue after an injected
crash without manufacturing a returned result. `sim.powerLoss()` runs
recovery explicitly; `sim.durableFile(path)` inspects durable text.
Use `sim.writePrefix(handle, bytes, limit)` or
`sim.bufferWrite(handle, bytes, limit)` to get the accepted byte count.
`sim.flushHandle(handle)` publishes buffered bytes, `sim.syncFile(handle)`
persists visible bytes, and `sim.syncDirectory()` persists name mappings.
Replacement coverage reports which scripts reached dispatch, crashed at
their configured checkpoint, recovered and subsequently retried successfully.
See the [files/2 scenarios](tests/fixtures/simulation/files-v2.tes).

Exploration takes a Cartesian product of consecutive seeds, ascending
optional-fault masks and declared schedules, up to 256 trials per case.
The default runs the declared seed (or zero), mask zero and the first
schedule. Exact coordinates can be selected with `--seed`, `--fault-mask`
and `--schedule`. Schedules are explicit harness actions in this
synchronous interpreter; they do not explore concurrent task interleavings.
Reports include the source identity, model versions, budgets and exact
coordinates. JSON also includes completed effect and process transitions.
Fault coverage reports how often each declared fault was armed and how often
it actually fired. A denied or unreached request gives no activation credit.
After a fault, the report records any later successful dispatch of the same
operation on the same resource, and separately any later process restart,
with their event and task identifiers. These observations do not establish
state preservation; use scenario assertions for that.

Add `--suggest-faults` to explore review-only I/O error proposals. It tries
unselected optional I/O errors and generates supported fault rules for operations reached in
the baseline. Each proposal identifies its seed, schedule and fault mask,
any new selector to add, the observed fault and any recovery hits, and the
scenario verdict. It re-executes reduced fault masks to remove optional
faults where the verdict and new hits survive. The search is bounded to 256
extra executions per case and writes no fixtures. Review the proposed rule
and verdict before changing scenario source. These trials do not affect the
command's exit status.

Add `--interrupt` to test what happens when a task is cancelled. Name a
function that must hold for every outcome with a `check` line in `expect`:

```tessera
wholeEffect(output) : String → Bool ←
  (text.find(output, "reserve") ≠ None()) = (text.find(output, "confirm") ≠ None())

sim "a reservation is confirmed"
  ...
  run
    outcome ← main()
  expect
    check wholeEffect(sim.stdout())
```

```sh
tessera sim app.tes --interrupt
tessera sim app.tes --interrupt --seeds 20 --limit 10000
```

Each passing run is repeated with one thing going wrong. Either the clock
moves past a deadline or timer that a task could still wait for, as on a slow
host, or one file or stream effect of `main` fails with `Unavailable`. Tessera then
cancels tasks by its usual rules, so every reported outcome is one that a real
run can have. Time is virtual, so nothing waits. The report gives the event,
the tasks that were cancelled and the lines where they waited, and the options
that repeat that run: `--delay EVENT:TICK` or `--fail EVENT` with its scenario
name, seed, fault mask and schedule.

A `check` function takes `sim.stdout()`, `sim.stderr()`, `sim.now()`,
`sim.file(path)` and `sim.output(binding)`, and returns `Bool`. The last two
are `Option String`: `None` means that the file does not exist or that the
injected effect failure ended `main`. Any other failure of `main`, such as an
overflow in an error handler or a failure after a delay, fails the run whatever
the check says. The check runs in ordinary trials too. The other assertions in `expect` describe the undisturbed run, so
interrupted runs skip them, except for `always` and `after`.

`--interrupt` makes at most 1,000 extra runs per case, or `--limit COUNT`. If
it stops at the limit, the report says how many it tried, and the result is
inconclusive. A delay beyond the horizon is inconclusive too, so set a horizon
later than the longest deadline with `sim.limits`.

It tries one interruption per run. Add `--pairs` to also interrupt a cleanup:
each passing run in which a task was cancelled is repeated with every second
interruption after the first. To replay a pair, give both options, as in
`--delay 9:101 --fail 14`.

It does not cover:

- failures of network effects or inside a calculation
- a deadline that the program only compares by hand, for example with
  `clock.reached`. Try those with `--delay EVENT:TICK`.

Exit status is 0 for passing trials, 1 for a failure, and 2 if there were
only passing and budget-limited trials with at least one inconclusive result.

### Run the bounded HTTP service workload

The [example service](examples/packages/http-service/src/service.tes) uses a
pure handler that accepts up to 64 UTF-8 bytes. It returns 200 and the document's
top-level JSON kind, or 400 for invalid JSON. Its event loop admits four active
connections and 16 waiting connections. A transport must pause accept at
capacity and report read, handler, write and timer events. The service emits
worker assignments and close commands, leaving byte buffers with the transport.

```sh
echo '[[123,125]]' | tessera run examples/packages/http-service -
echo '20' | tessera run examples/packages/http-service/src/workload.tes -
cargo test --offline --test http_service
```

The first command handles `{}`. The second runs a deterministic workload in
memory, with the first request body withheld for 20 ticks. It reports queue
time, body wait and handler time separately without recording request bodies.
It schedules two ticks for each handler. See the
[workload measurements](notes/investigations/bn-2og1/report.md) for the baseline
and two body withholding schedules.

The [single-connection worker](examples/packages/http-service/src/worker.tes)
uses `std.net` and `std.http` with a task deadline. The embedding supplies a
transport, an exact listen grant, and the monotonic clock and timer grants.
The [standalone worker](#deploy-the-http-worker) binds these through launcher
flags.
The worker owns its listener and reply throughout the exchange. The tests
bind an in-memory transport, exercise the real HTTP framing and verify
cleanup before the task joins. Four-worker saturation and FIFO wait are
exercised by the event driver because the transport is synchronous and
task-owned handles cannot cross task boundaries.

### Simulate billing recovery

The [billing recovery example](examples/packages/billing-recovery/src/scenarios.tes)
runs fixed crash and restart histories for a single charge. Its
[pure transition function](examples/packages/billing-recovery/src/workflow.tes)
uses `std.machine.applyEvent` to distinguish accepted changes from ignored
replies and rejected requests. Ignored and rejected events leave a pending
dispatch intact. The driver commits the new state before handing
the command to the [fake provider](examples/packages/billing-recovery/src/fake_billing.tes),
whose ledger survives independently of the workflow. No real billing, host
effects, or process restarts are involved.

```sh
tessera run examples/packages/billing-recovery/src/scenarios.tes - </dev/null
tessera run examples/packages/billing-recovery/src/scenarios.tes - --only blockUnsafeRetry </dev/null
cargo test --locked --offline --test billing_recovery
```

The commands return or assert `true`. An untouched intent can be dispatched
after restart. An outstanding attempt becomes `Unknown(operation)` whether
the crash happened just before sending the request or after the provider
charged the customer. An unkeyed charge stays blocked while lookup is
unavailable. A receipt resolves it as paid; authoritative absence permits a
new attempt. The fake lookup can confirm absence because it has no delayed
requests. A keyed charge can retry with the same operation ID and a fresh
attempt ordinal. The ledger counts one charge even if two requests were sent.
The `blindRetryCounterexample` fixture bypasses the workflow and observes two
charges for an unkeyed resend.

This is a CPU interpreter simulation with in-memory commit boundaries and a
single synchronous fake provider. Real persistence, provider fencing, retry
scheduling, and crash recovery for deployed binaries are outside the model.

### Check durable continuations

```sh
tessera durable tests/fixtures/durable/timers.tes fulfillment 1
tessera durable tests/fixtures/durable/reject-socket.tes fulfillment 1
cargo test --locked --offline -j2 --test durable_continuations
```

`durable` checks the typed entry and emits a JSON schema without running it.
Give each workflow a stable, application-unique name and a positive schema
version. Bind each `std.time.sleep` in the entry's direct statement sequence
to a distinct name, such as `waitForStock ← sleep(nanoseconds(5))`. The
binding name identifies the suspension. Only values read afterwards are
persisted: entry arguments use `arg:<position>` and locals use
`local:<binding>` with a member path for flattened products. Bind live
intermediate values before the timer. Source
positions and instruction indices are excluded from the schema and state.

The relative timer is the first classified durable effect. A recovery
driver must check its duration using the usual `sleep` contract, commit the
timer intent and state together, and supply Unit to the suspended call upon
completion. Other provider and scheduler operations are rejected, including
providers that only support simulation or transcript replay. The checker
refuses borrowed and owned files, sockets and process-local identities
across a suspension. It also refuses typed secrets without a persistence
policy, including when they are absent from the live slots. Refusals show
the acquisition, suspension and next-use sites when those exist.

From Rust, call [`OrderedPlan::durable_plan`](src/modules/link.rs) and use
its [`durable::Schema`](src/durable.rs) to encode and decode named `State` fields.
Codecs validate exact field names and types. They support public structural
values (for example records, tuples, sequences and sums) with supported
leaves; nominal values, dense arrays, and runtime extent witnesses are
outside this version. In the Rust JSON representation, Unit is `null`,
duration and timestamp are integer nanoseconds, bytes are an array of byte
integers, Option is `[]` or `[value]`, and Result is `["ok", value]` or
`["err", value]`. The wire encodes record fields in declaration order and
finite F64 values by their binary64 bits.

Use `schema_identity()` as the journal's state codec identity and pin the
executable's program identity separately. An executable can embed
`serde_json::to_vec(plan.schema())` and load it with
`Schema::from_compiled_manifest` and the pinned codec identity.
`Plan::lowering(suspension)` gives code generation the current compilation's
slot linkage. Renaming a suspension or changing the live schema makes
existing state incompatible.

#### Drive native frames from Rust

`OrderedPlan::durable_cpu_artifact(workflow, version)` emits a Rust crate
root. The unified native Cargo manifest selects `durable_frames` for its
`serde` (derive), `serde_json` and `blake3` dependencies. Calling
`CpuArtifact::include_sqlite_journal()` also selects `sqlite_journal` and
includes the bundled SQLite journal for the caller's driver. The resulting
application needs neither the Tessera toolchain nor the source at runtime.
The generated functions are:

- `start(raw: &str)` with the ordinary native entry's input format.
- `resume(state: &[u8])` to complete the saved timer with Unit and run only
  the following segment.
- `validate_state(state: &[u8])` to validate a saved frame and recover its
  operation ID without running a segment.

`start` and `resume` return `Result<FrameStep, NativeFailure>`. `Park`
contains `state`, the checked relative `delay_ns`, and an `operation_id`
unique within the workflow instance. `Complete` contains the formatted
`output`. Both carry warnings produced in that segment. Use the generated
`PROGRAM_IDENTITY` and `SCHEMA_IDENTITY` to pin recovery. The frame includes
the program identity and a corruption checksum; invalid frames are refused
before code runs. Keep frame bytes in trusted storage. Scope operation IDs
by the workflow instance when dispatching or deduplicating intents.

The caller owns timer authority, scheduling, persistence and
acknowledgement. Commit the frame and timer intent together, and call
`resume` only after accepting that timer's completion. The generated code
does not wait or store state itself. Package grants can deny timer emission.
Run the cross-process fixture with
`cargo test --locked --offline -j2 --test native_durable_frames`. Run
`cargo test --locked --offline -j2 --bin tessera native_cargo::` to test
reopening bundled SQLite and passing the recovered frames to `resume`.

### Deploy a durable timer workflow

On x86-64 GNU/Linux, select the durable profile and pin a workflow name
and schema revision. The build uses the offline Cargo cache and a C
compiler for bundled SQLite. Give the executable its own private, writable
directory on local storage.

```sh
tessera build tests/fixtures/durable/timers.tes -o orders \
  --profile durable --workflow orders --schema-version 1 \
  --dependency-inventory > orders-deps.json
mkdir -m 700 orders-data
./orders --journal=orders-data/orders.db --create
printf '7' | ./orders --journal=orders-data/orders.db --start=order-1
./orders --journal=orders-data/orders.db
```

The example adds one to the request, waits, adds two, waits again and
adds the original request. The result is 17. To restart after interruption,
run the last command with the same binary and journal. `--create` is only
for initial provisioning. Preserve the database and its rollback journal
together. Reusing a start ID requires byte-identical input.

`--start` drives the addressed instance. Restart without `--start` validates
all heads and timer intents, then drives pending instances in deadline order.
The journal records absolute Unix deadlines. Downtime counts toward the wait;
a forward wall-clock adjustment can make a timer due, and a backward one
extends the wait. The worker rechecks the clock at least once per second
while waiting, subject to OS scheduling.

After all selected instances finish, the worker prints their stored results
in workflow ID order. This includes previously completed instances. A broken
output pipe can therefore lead to repeated output on restart. Use `--json`
for structured application failures; storage and launch errors use text.

The profile accepts the named relative timers described above. It
excludes simulation controls, training and GPU targets. Only one process
can hold the journal at a time. The executable checks both the compiled
program identity and the schema identity when opening existing storage.

### Upgrade and checkpoint a timer journal

An ordinary launch always requires an exact program and schema match. Keep
the old release and its migration descriptor; it can continue running the
journal until you explicitly migrate it. Stop the worker and use the target
executable for maintenance:

```sh
./orders --migration-descriptor > orders-v1.json
tessera build tests/fixtures/durable/timers.tes -o orders-v2 \
  --profile durable --workflow orders --schema-version 2
./orders-v2 --journal=orders-data/orders.db --migrate-from=orders-v1.json
./orders-v2 --journal=orders-data/orders.db --checkpoint
./orders-v2 --journal=orders-data/orders.db
```

Use a descriptor exported from the trusted source release. A migration
requires the same workflow name, a higher schema version, the same named
timers in the same order, and the same live field names and codecs. A live
field whose codec is a direct `Int` may widen its bounds. These checks
cover stored state compatibility; review the target program's behavior
before choosing it as the replacement. A compatible migration re-encodes
parked frames without running the workflow, leaves timer deadlines and
operation IDs intact, and preserves completed outputs and failures.

The SQLite transaction validates recovery against both versions and commits
all new heads with the new pin. If interrupted, retry normal startup with
the version whose pin matches; a failed source or target validation
leaves the old pin and heads intact. After a committed migration, the old
release cannot open that journal.

`--checkpoint` validates the heads and each timer's completion before
retiring the command payload copy for a settled timer. It validates recovery
again against the compacted records before committing. A pending timer keeps
its original payload and deadline. Exact deduplication and operation ID
reservations survive; consumed input and completion bytes are retained.
Compaction makes space available for SQLite to reuse. It does not truncate
the database file or erase its retained event history. The first retirement
uses journal format 2, which requires a checkpoint-aware executable.

### Store workflow transitions in SQLite

Enable the `durable-sqlite` Cargo feature to use the Rust
[`tessera::journal` API](src/journal.rs). It builds bundled SQLite with a C
compiler and does not require CUDA. The feature is off by default.

1. Provision a new path with `Journal::create(path, identity)`. Use
   `Journal::open(path, identity)` on startup thereafter. Both return with
   the SQLite writer lock held until the handle is dropped. `open` checks
   the journal format, schema integrity, and exact program and state codec
   identities and exercises a rollback-journal commit. Missing or unwritable
   storage, incompatible identities, corrupt files, and an existing writer
   are startup errors.
2. Use `consumed_revision(workflow_id, event_id, bytes)` to check for a
   committed input before evaluating the transition. Use `state(workflow_id)`
   to get the current state and revision. Submit the computed state,
   expected revision (`0` for a new workflow), stable
   input ID and bytes, and ordered commands in one `commit(Transition)`.
   Commands have stable operation IDs unique within the workflow. State,
   input and command encodings belong to the caller.
3. Acknowledge an input only when the lookup confirms it was already
   consumed or `commit` returns `Applied` or `AlreadyApplied`. A retry
   with the same workflow, event ID and encoded input returns the original
   committed revision without applying the transition again. Different input
   bytes for the same ID are an error. A new event calculated against an old
   revision must be recomputed against the latest head.
4. On restart, `recover()` returns heads and retained committed intents in
   workflow, revision and command order. Dispatch only committed intents.
   The caller needs provider attempt and result records to decide which
   intents can safely dispatch or retry. The journal does not track those
    records or resume native frames.

Rust hosts can open with the old pin and call
[`Journal::migrate`](src/journal/upgrade.rs) with a target identity,
source recovery validator, public head converter, and target recovery validator.
It consumes the writer; reopen after the outcome is known. The converter
can change head bytes only. If command, event or provider protocols need
incompatible changes, keep the old release and journal.
`Journal::compact` takes checkpoints at expected head revisions and explicit
settled operation IDs. The host validator runs before and after retirement and
must prove those operations are settled and that all evidence needed for
recovery survives. `RecoveryView` exposes retained intents, verbatim consumed
events, and retired operation metadata with a payload integrity digest.

Use a local filesystem that honors SQLite locks and syncs. Keep the
database and SQLite rollback journal together in a private writable
directory; do not move, replace, or access the files through hard links
while in use. Startup requires exclusive locking, `DELETE` rollback mode,
`synchronous=EXTRA`, and foreign-key enforcement. SQLite may retain and
invalidate the rollback journal while the lock is held. A SQLite error
during operation requires dropping and reopening the handle before
acknowledging or dispatching further work. A failed provision may leave a
file for inspection; neither open nor commit falls back to volatile state.
SQLite checks the storage structure and references. On open, both journal formats
require contiguous event revisions through each workflow head and
zero-based command ordinals without gaps per event. These checks cannot
detect deletion of a trailing command or altered payloads. The caller must check
that recovered state and command bytes are valid for the pinned codecs.
For classified transitions, use `commit_classified(transition, classification)`.
It refuses sensitive, secret and unknown classifications before accessing
SQLite. Join the classification of the values, identifiers, and dependencies
controlling whether and when the transition occurs. Plain `commit` is the
host's assertion that the complete transition is public.

Run the [Rust fixtures](src/journal/tests.rs) from the checkout:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --locked --offline --lib --features durable-sqlite -j2 journal::sqlite::tests
cargo test --locked --offline --bin tessera --features durable-sqlite -j2 native_cargo::upgrade_tests
```

The Linux fixtures kill a process after uncommitted pages have been written
and after commit, and reopen the same database in each case. They also
exercise duplicate writers, corruption, incompatible versions, and real
SQLite `SQLITE_FULL` through a database page limit.
The upgrade fixtures exercise process kills on both sides of the migration
and checkpoint commits, rollback on failed validation, refusal of incompatible
changes, and resumption of an actual generated timer after migration.

### Share a workflow journal in PostgreSQL

Enable `durable-postgres` for a Rust CPU host. It links the system `libpq`
(including its link-time library) without adding a Cargo dependency.
`durable-sqlite` is independent. Both providers implement
[`WorkflowJournal`](src/journal/common.rs) for head reads, input deduplication,
recovery, and classified or public transition commits.

1. Provision a dedicated schema with `PostgresJournal::create(conninfo, schema,
   identity)`, then use `PostgresJournal::open(conninfo, schema, identity)` from
   each worker. Use libpq connection info and a writable PostgreSQL 17+ primary
   with UTF-8 encoding, `fsync=on`, and `full_page_writes=on`. Schema names
   begin with a lowercase ASCII letter and contain only lowercase ASCII
   letters, digits and underscores (up to 63 bytes; system names are reserved).
   Creation needs permission to create a schema. Restrict independent writes
   to the journal's tables.
2. Import `WorkflowJournal` for `state`, `consumed_revision`, `recover`,
   `commit`, and `commit_classified`. Writers in a schema serialize on the
   identity row and use `READ COMMITTED`. Each transition consumes the event,
   checks the head, and writes its state and ordered intents atomically.
   Same-event retries return the original revision; another event against a
   changed head returns the current revision as stale. Reads, including both
   parts of recovery, use read-only `REPEATABLE READ` snapshots.
3. Acknowledge only after a successful commit or a confirmed prior
   consumption. After a storage error, reopen. If the commit response was
   lost, look up the original event and bytes before deciding whether to
   retry. Startup checks for logged journal tables, format and identities,
   and contiguous event revisions and command ordinals.

Use `PostgresJournal::write_transaction` to stage workflow transitions
alongside trusted host writes to logged extension tables. The callback
receives a `PostgresTransaction`, which exposes `stage(transition,
classification)` and `query(sql, &[SqlParam::…])`. A staged result is
provisional until commit. A callback error, failed stage, or failed statement
rolls the entire transaction back. `read_transaction` provides a consistent
read-only snapshot for host queries. Bind values as parameters; keep
transaction control, session changes, direct writes to journal tables, and
external effects out of these callbacks.

PostgreSQL limits one transition to 128 commands, 512 UTF-8 bytes per
identity/ID, and 4 MiB total event, state and command payload bytes. The
connection sets a 2-second lock timeout, a 5-second statement timeout, a
5-second idle-in-transaction timeout and a 15-second server transaction timeout.
These are server-side limits; they do not bound client code or network stalls.
Recovery reads the retained history into memory; there is no size cap,
compaction, or paging. `create` and `open` set `synchronous_commit=on` and
guarantee restart on the same synced primary and storage. The generated
durable CPU profile continues to use SQLite.

#### Lease a workflow and fence completions

Workers that can replace each other should use the PostgreSQL-specific lease
API:

1. Call `acquire_lease(workflow_id, worker_id, ttl)` before dispatch,
   using a worker ID for this process incarnation. It returns a committed
   `PostgresLease`, or `None` if there is already a live holder, even for the
   same worker ID. It also works before the first workflow event. The first
   grant has epoch 1; replacing an expired grant increments it. New journals
   already have the lease table and guards. First acquisition on a pre-lease
   journal installs them atomically and requires table-owner permissions.
   Move any legacy host extension named `workflow_lease` before opting in.
2. Call `renew_lease(&lease, ttl)` ahead of expiration. This keeps the epoch and
   extends the deadline to at least the primary's current time plus the TTL.
   The allowed TTL is 1 millisecond to 24 hours, rounded down to milliseconds.
   The primary's wall clock decides expiry after taking the journal writer
   lock. There is no early release. An expired or replaced grant yields
   `Error::LeaseLost`. Stop treating a lease as authority if renewal fails or
   its outcome is unknown. Reopen after a storage error; a successful renewal
   of the same grant reestablishes current authority. If acquisition's commit
   was ambiguous and returned no grant, wait for expiry before acquiring.
3. To record completion, call `write_fenced_transaction(&lease, |tx| …)`. Use
   `tx.stage(transition, classification)` for that workflow and `tx.query` for
   any host-owned receipt or status writes. The transaction verifies the grant
   on entry and immediately before attempting commit, while holding the same
   lock that serializes takeover. A stale grant cannot enter the callback; a
   grant that expires during the callback rolls back the receipt, workflow
   state, event and intents together. A successful check orders the commit
   before takeover; it is not a promise that the caller receives the response
   before the deadline. Once a workflow has acquired a lease, plain
   `WorkflowJournal::commit` and `tx.stage` outside a fenced transaction
   return `Error::LeaseRequired`, even after expiry. Database triggers guard
   row writes to the workflow, consumed-event and intent tables, including
   from older clients. Host extension tables are protected when their writes
   go through the fenced callback. Keep independent writes, trigger/DDL
   changes and privileged roles outside the journal's trust boundary.

For external effects, **require downstream fencing or reconciliation**. The
database cannot revoke a request already sent by an isolated worker. At a
fencing-aware provider, separately install and acknowledge the new epoch
before dispatching, then send the epoch and stable operation ID with each
request. The provider must check the installed epoch atomically with the
effect and deduplicate by operation ID across epochs. A request must not
install its own fence. A stale request that wins the race before the provider
installs the replacement epoch may already have taken effect. Recover that
operation's receipt or outcome across workers. If the provider cannot fence,
reconcile uncertain operations against provider state before retrying; if the
outcome cannot be established and replay is unsafe, stop for resolution.
Neither a lease nor a committed intent establishes exactly-once delivery.

Lease epochs belong to one workflow in one journal schema on a single
authoritative primary. Keep the primary's clock stable; forward and backward
clock steps change expiry behavior. Replicated handles also persist grants
on the named standby. After promotion, recheck authority before dispatch;
the clock and worker connections can change. Do not
reuse a downstream fence namespace after restoring or recreating a journal
without reconciling provider authority.

#### Require acknowledgment on a named PostgreSQL standby

Use `PostgresJournal::create_replicated` and `PostgresJournal::open_replicated`
with a `PostgresReplicationPolicy { standby_application_name: "orders_standby" }`
for workers whose acknowledgments must survive loss of the primary. Set
`synchronous_commit=remote_apply` for the journal sessions (for example,
`options='-c synchronous_commit=remote_apply'` in libpq connection info).
Configure a single physical standby with that replication `application_name`.
Set `synchronous_standby_names` to `orders_standby` or to `FIRST 1 (orders_standby)`
with the spelling and spacing shown. The journal requires a writable primary
with `fsync` and `full_page_writes` enabled and exactly one matching sender
reported as `streaming` and `sync`. The journal login must inherit
`pg_read_all_stats` privileges so it can inspect all senders.

The journal rechecks protection around transactions. Before returning success,
it confirms that the named standby flushed and replayed a WAL position sampled
after commit. This also covers successful deduplication reads. If confirmation
fails after commit, the change may exist on the primary: do not acknowledge it.
Reopen with the replication policy and resolve the original event ID and bytes.
The policy is selected by the caller on each handle; keep it on acknowledgment
paths rather than falling back to `open`.

The operator must ensure that only the intended standby can use the declared
name and that both servers use durable storage with `fsync` enabled. The API
checks primary settings and sender progress; it cannot verify the standby's
storage configuration. After fencing or stopping the old primary, promote
that same standby to recover acknowledged workflow state, event IDs and intents.
The ordinary journal API can inspect the promoted data. Protected acknowledgment
stays unavailable there until a qualifying synchronous standby is configured
and streaming. This is a single-primary-loss guarantee for logged journal and
extension data. Promotion, fencing, worker leases, external dispatch, and
simultaneous loss of both servers are outside it.

Run `TESSERA_PG_BIN=/absolute/path/to/postgres/bin just distributed-release`
on Linux with libpq, `pg_basebackup`, `psql` (set `TESSERA_PSQL` if outside
`/usr/bin`) and the offline CPU build dependencies. The gate runs the same
generated timer executable with both journals, restarts the server, tests
worker replacement and lost renewal replies, and promotes a standby after
a fenced checkout. This executable uses a test host to select the journal;
the CLI durable profile uses SQLite.

The single-primary fixtures provision private clusters under `TMPDIR` with a
short private socket directory under `$HOME`. They disable TCP listening and
use no existing PostgreSQL server. Unset `PGHOSTADDR` and `PGSERVICE` if set.
Supply the directory containing
`initdb`, `postgres`, and `pg_ctl`:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
export TESSERA_TEST_POSTGRES_BIN=/absolute/path/to/postgres/bin
cargo test --locked --offline --lib --features durable-sqlite,durable-postgres -j2 postgres_workflow_parity -- --ignored
cargo test --locked --offline --test postgres_journal --features durable-sqlite,durable-postgres -j2 -- --ignored
cargo test --locked --offline --test downstream_fencing --features durable-sqlite -j2
export TESSERA_PG_BIN="$TESSERA_TEST_POSTGRES_BIN"
cargo test --locked --offline --test postgres_replication --features durable-postgres -j2 -- --ignored
```

### Recover provider activities

`std.workflow` is the pure activity policy module. For example, this gives
`RetryAt(120)` for a confirmed unsuccessful second attempt:

```tessera
use std.workflow (Decision, ReconcileOnly, ConfirmedAbsent, afterFailure)

main() : () → Decision ←
  retry ← ⟨maxAttempts: 5 ∥ initialDelayMs: 10 ∥ maxDelayMs: 25⟩
  afterFailure(retry, ReconcileOnly(), 2, 100, ConfirmedAbsent())
```

Pair it with [`tessera::workflow_activities::Activities`](src/workflow_activities.rs)
in a CPU provider host built with `durable-sqlite`. This source can also be
embedded in a standalone Rust host with `crate::journal`, `serde`,
`serde_json`, and `blake3`. The host selects the provider and consumes
committed results in its continuation:

1. Provision a dedicated activity database with `Activities::create`, then
   use `open` with the same program identity on restart. Give `start` a
   stable workflow ID and a step name that identifies one logical action
   within it. It commits the intent and returns an operation ID. Repeating
   the same request returns its current head; a changed request is rejected.
2. Call `begin(id, now_ms)` before contacting the provider. Only a newly
   returned `Attempt` authorizes a send. Use `attempt.operation_id` as the
   provider key for `SameKey`; `attempt.number` identifies a dispatch within
   that operation. `record` commits the outcome before the continuation can
   use it. Repeated identical replies do not advance the operation.
3. Use `recover` at restart. `InFlight` means the attempt was committed and
   may have reached the provider. `Unknown` means the outcome is ambiguous.
   Look up the logical operation and call `reconcile` against the revision
   observed before lookup. `Applied` supplies the result; `NotApplied`
   requires proof that no outstanding delivery applied or can still apply.
   An inconclusive lookup leaves the operation unresolved. Never dispatch an
   attempt read from history.
4. `ReconcileOnly` blocks ambiguous retries. Use `SameKey` only when the
   provider deduplicates the original key for the entire retry horizon,
   including overlap with a previous delivery. Scope the program and
   workflow identities to avoid collisions with other provider clients.
   A retryable reply must prove absence for the logical operation, too.
5. Use `compensate` to commit a separate intent for a successful forward
   operation. A refund or release has its own request, key, attempts, and
   failure state; it does not change the original success record. Use
   `resolve` with a stable operator event ID and evidence for an unresolved
   attempt or for a failed compensation. For example, record a refund
   manually confirmed in the provider ledger. Resolution never resets the
   attempt budget.

Backoff doubles from `initialDelayMs` to `maxDelayMs`; `maxAttempts` includes
the first send. Persisted deadlines are Unix wall-clock milliseconds. Time
spent offline counts, a clock step backward can delay retry, and a step
forward can make a retry eligible on the next check. An unrepresentable
deadline cannot authorize dispatch. Exhaustion leaves an ambiguous outcome
unresolved. Use public data only, and stop dispatch on a storage error until
the database has been reopened. No local journal can guarantee exactly-once
effects at an arbitrary external provider.

Run the SQLite and Tessera policy fixtures:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --locked --offline --features durable-sqlite -j2 --test workflow_activities
```

### Query durable workflow operations and attempts

With `durable-sqlite`, a Rust workflow driver can use
[`tessera::workflow_audit`](src/workflow_audit.rs) with the same SQLite
journal it uses for recovery:

1. Store an `Operation::encode()` payload in the committed command. Use its
   stable `operation_id` on all retries. `SourceSite::new(logical_file,
   source, byte_range)` pins the authored UTF-8 source range; `resolve`
   accepts only the matching snapshot.
2. Record attempt starts, observed outcomes, and reconciliation as
   `AttemptEvent`s. Use `event_id()` and `encode()` as the event ID and
   bytes in the same commit that changes the workflow state. Use a new
   `attempt_id` for each physical retry. Keep recovery policy and outcome
   interpretation in the driver.
3. Pass newly committed transitions to `Trace::record` and, for explicitly
   approved fixtures, `ReplayRecorder::record`. A full trace counts drops
   and does not affect recovery or replay. Each recorder covers one
   workflow. Start replay capture before revision 1; `finish` compares
   it to the durable head before sealing.
4. Call `query` with a `Selector` for the workflow and operation, optionally
   narrowed to one attempt. The host issues an `Access` for one authorized
   workflow with separate journal, replay and trace grants. Denied journal
   access is rejected before lookup; a denied optional channel returns
   its own refusal. The result contains identities, source location, commit
   revisions and diagnostic loss, without request, outcome or state bytes.

Use public identifiers, source identities and control dependencies as
well as public payloads. The host authenticates the requester, sets the
grants, and protects the journal and raw replay files. Apply retention
separately to each channel. Diagnostic counts cover only the supplied
workflow's trace session; process loss may leave no trace to query.
The audit API neither reads source files nor exposes legacy intents whose
payload has no source mapping.

`Replay::reproduce` checks a sealed, bounded capture and program/codec
identity before provisioning a fresh SQLite journal. It reapplies recorded
inputs, resulting state bytes and ordered commands without running live
providers or re-executing application logic. A missing, truncated or
altered capture cannot substitute for a complete replay. The seal detects
accidental damage; keep captures on trusted storage. This API is also
embeddable in a standalone Rust driver with the journal and
`serde`, `serde_json` and `blake3`; ordinary generated timer workflows
do not emit audit records automatically.

Run the [operation and attempt fixtures](tests/workflow_audit.rs) with the
SQLite build environment above:

```sh
cargo test --locked --offline --features durable-sqlite -j2 --test workflow_audit
```

### Query provider activity history

For the SQLite journal written by `workflow_activities::Activities`, call
[`activity_audit::query`](src/activity_audit.rs) on the live or reopened
`Activities` handle. Pass the logical workflow ID from `start`, the stable
operation ID returned by `start` or `compensate`, and optionally the
decimal string of `Attempt::number`. The result includes the intent plus
committed starts, replies, and reconciliation revisions for the selected
operation or attempt. Provider and operator reconciliation relate to the
logical operation; the view associates each decision with the latest
attempt at that revision. No provider request, result, or operator evidence
is returned.

The host authenticates the requester and supplies workflow-scoped
`workflow_audit::Access` grants. Journal access is checked before lookup.
The host also supplies a trusted public source map keyed by `SiteKey`
(`program`, `step`, `compensation`), so a logical step can resolve to an
exact `SourceSite` after reopen without rewriting the activity journal.
An unmapped step returns `Unlinked`. Pin the source map to the deployed
program and use distinct step names for distinct call sites.

If diagnostics are enabled, call `ActivityTrace::observe` after successful
activity calls. Each trace is scoped to one operation and needs its own
grant. This bounded in-memory trace can lose observations; capacity drops,
discarded entries, and revisions skipped between observations are counted.
A new trace does not recover previous trace records. The journal lookup
does not depend on the trace and is not an exact replay transcript.
Standalone hosts can still link the activity protocol independently of
the audit reader. Run the real activity-journal fixtures with the SQLite
build environment above:

```sh
cargo test --locked --offline --features durable-sqlite -j2 --test activity_audit
```

### Save fulfillment waits, signals, and cancellation

A standalone CPU fulfillment driver can use
[`workflow_events::Store`](src/workflow_events.rs) over the SQLite journal.
Generated Rust can link it with `CpuArtifact::include_workflow_events()`.
For an embedded Rust host, enable `durable-sqlite` and import
`tessera::workflow_events`. Provide the generated program and application
codec identities to `Store::create` when provisioning and `Store::open` on
restart. Validate the recovered application frame and command codecs before
resuming or dispatching.

1. Checkpoint using a stable event ID, the expected workflow revision (`0`
   for a new workflow), a sample of wall time in signed Unix nanoseconds,
   the encoded public frame, and ordered command intents:

   ```rust
   let commit = store.checkpoint(
       Save {
           workflow_id: "order-42",
           expected_revision: 0,
           event_id: "await-approval",
           now_unix_ns,
           frame: &encoded_order,
           commands: &[],
       },
       Some(WaitSpec {
           signal: Some("approve".into()),
           deadline_unix_ns: Some(approval_deadline),
       }),
   )?;
   ```

   Use the revision from `Commit::Applied` or `Commit::AlreadyApplied` as
   the wait token. Use `None` for a checkpoint that stays runnable.
2. Call `deliver(workflow_id, delivery_id, now_unix_ns, input)` with a
   stable delivery ID. A signal must match both the wait token and the signal
   name. A cancellation needs a reason and can cancel a running or waiting
   workflow. Acknowledge only after `Ok(Receipt)`, and return the receipt's
   disposition: stale, unmatched, and late inputs are recorded as such.
   Exact retries return the original disposition and revision, even after
   restart. Reusing a delivery ID with different input is an error.
3. Call `advance(workflow_id, now_unix_ns)` on waiting instances, including
   after restart. Read the persisted `Phase::Ready` wake and frame, then
   checkpoint again or call `finish(Save { ... })` using the current head
   revision. If a new delivery advanced that revision, reload before
   saving. A wait's token remains fixed despite unrelated deliveries.
   Checkpoint and finish retries reuse the original revision, frame, event
   ID, wait, and commands; the retry's clock sample may differ.

The clock sample cannot move an instance earlier than its last **committed**
sample. Idle polls do not write (or advance that floor). Downtime counts
toward absolute deadlines; a forward jump can make a timer due and a
backward jump can extend an outstanding wait. At the exact deadline,
the timer wins over a signal or cancellation, even if the driver has not
polled yet. Before the deadline, the first committed resolution wins.
A cancellation cannot overwrite a committed wake and is terminal when it
wins. Acknowledged wakes remain available until the application
checkpoints or finishes. `recover()` returns all heads and committed ordered
intents; provider attempt reconciliation and any compensation are app logic.
The journal retains its history; this API does not migrate or compact it.

Tessera's `std.workflow.timer`, `signal`, and `signalUntil` construct wait
descriptors for app code; `deadlineReached` compares a host-supplied time
to a deadline. These helpers are pure. The standalone driver owns the
SQLite transitions and supplies clock samples and delivery IDs.

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --locked --offline --features durable-sqlite -j2 --test workflow_events
cargo test --locked --offline --features durable-sqlite -j2 --bin tessera standalone_workflow_events
```

### Verify fulfillment across crashes and upgrades

Run the fulfillment part of `just clean-cpu-release` independently on
x86-64 GNU/Linux with bubblewrap, `readelf` and the offline build dependencies:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --locked --offline --features durable-sqlite -j2 --bin tessera \
  fulfillment_clean_cpu_namespace -- --ignored
```

The [test host](tests/support/fulfillment.rs) builds two schema versions of
[one Tessera entry](tests/fixtures/durable/fulfill.tes). Its named timers
are suspension points. A [fixture driver](tests/fixtures/durable/fulfillment_driver.rs)
maps them to reservation, payment and shipping. The worker runs with its
declared libraries and a private data directory. An independent provider
keeps the receipt ledger outside that directory and answers over pipes.
Only this test driver accepts crash instructions.

The frame, activity and carrier journals each commit independently.
Recovery uses stable activity keys and saved replies to cross the gaps.
The test kills the worker before and after commits and at provider calls,
then checks the receipt ledger. A retry of the charge is safe only because
this provider remembers the original key. Without decisive evidence the
worker reports `unresolved charge` and withholds shipment. A rejected
refund stays failed until an operator supplies evidence. The carrier
fixture advances three virtual days, ties delivery to the deadline and
checks that a duplicate returns the original receipt.

The fixture upgrades only at the payment suspension, before creating the
carrier checkpoint. It keeps the activity protocol and provider keys fixed.
Killing the worker before the migration commits leaves the old version
in force; after commit only the new one can open the frame journal.
Removing any required database prevents restart. A separate SQLite
page-limit test forces `SQLITE_FULL` and checks that the previous commit
survives reopening. These are process-crash tests on local storage; power
loss and uncooperative external providers are outside their guarantees.

### Run untrusted scalar code

```sh
tessera run-restricted program.tes arguments.txt --json
```

Use a standalone edition 1 source with an explicit scalar `main` signature
and an argument file in the usual scalar input format: whitespace-separated
numeric and Boolean arguments (for example, `41`), a JSON argument array
for text and other structured inputs, or an empty file for a nullary entry.
The operator selects both regular files. Only the supplied bytes and embedded
`std` imports are available to the worker. Package discovery, sibling imports,
dependency fetch, native backends, and tracing are unavailable in this command.
The worker resolves and type-checks the source in isolation before the launcher
sends arguments for execution.

The interpreter receives no host capability grants. File and output operations
return the usual modeled denial; language `print` does not write to the
launcher. Clock reads and waits fail preflight because the worker has no
clock provider. The launcher emits only the final result on success. `--json` reports
failures on stderr with a stable class and, when available, the operation.

Restricted runs require x86-64 Linux with glibc and a kernel that supports
`close_range` and seccomp filters. Failure to establish isolation rejects the
run. Each worker has at most 1 CPU second (2 seconds hard limit), a 4-second
launcher wall deadline, 256 MiB of virtual address space and an 8 MiB stack
limit. Source and arguments are limited to 64 KiB each, and a reply to 256 KiB.
Byte, wall-time and reported CPU quota failures are `resource_limit`. An
abrupt exit without a report (including some allocation or stack failures)
is `host_abort`. No partial result is returned.

### Bounded JSON

Use `std.json` to decode one JSON document and work with its values in
Tessera. `decode(input, limits)` accepts `Bytes` and checks UTF-8;
`decodeText(input, limits)` accepts a `String`. Both return
`Result Json Error`. The `Json` cases are `Null`, `Boolean(Bool)`,
`Number(DecimalToken)`, `Text(String)`, `List(Seq Json)` and
`Object(Map String Json)`. Use a `match` to inspect a value.

```sh
echo '[" {\"z\":1.00e+7,\"a\":true} "]' | tessera run examples/std-json.tes
tessera plan examples/std-json.tes --primitives
```

`encode(value, limits)` returns `Result String Error`. It accepts public
`Json` values, writes compact JSON in object insertion order, and escapes
control characters in strings. `decimal("1.00e+7")` validates an exact
number spelling without converting it to machine arithmetic;
`decimalSpelling(token)` recovers that spelling. `encode` preserves the
spelling but may normalize whitespace and string escapes. It does not
produce canonical JSON.

`defaults()` returns `⟨bytes: 1048576 ∥ depth: 64 ∥ nodes: 100000 ∥
tokenBytes: 65536⟩`. Supply a record of nonnegative limits to change them;
depth cannot exceed 128. The root is at depth zero, and every JSON value,
including a list or object, counts as one node. Object keys count toward
the byte and token limits, but are not nodes. Token limits count the
encoded bytes of a string (including quotes), number or literal; brackets,
separators and whitespace count only toward the document byte limit.
Encoding measures these budgets against the compact output.

An `Error` contains `byteOffset` (zero-based), `path` (a sequence of
decoded `Field(String)` and zero-based `Element(Int)` steps), and `code`.
For encoding, the offset is measured in the would-be output. Errors inside
a member name report its containing object until the name has been
decoded; `duplicateKey` reports the decoded name and the opening quote
of its second occurrence. Other codes include `syntax`, `unexpectedEnd`,
`trailingData`, `invalidUtf8`, `invalidScalar`, `invalidLimits`,
`byteLimit`, `depthLimit`, `nodeLimit`, `tokenLimit` and `expectedNumber`.
These operations run on the CPU interpreter without a provider.

### Clocks, durations and deadlines

Edition 1 provides `std.time`. Its three types are distinct:

| Type | Construction and operations |
| --- | --- |
| `Duration` | `nanoseconds(Int)`, `milliseconds(Int)`, `seconds(Int)`, `asNanoseconds(Duration)`, `addDuration`, `subtractDuration` |
| `Instant` | `monotonicNow()`, `after(start, delay)`, `since(later, earlier)`, `reached(now, deadline)` |
| `Timestamp` | `wallNow()`, `fromUnixNanoseconds(Int)`, `unixNanoseconds(Timestamp)`, `formatTimestamp(timestamp, zone, rules)` |

Durations are signed 64-bit nanoseconds; `seconds(1)` equals
`milliseconds(1000)`. Conversions and arithmetic that exceed the signed
range fail. `sleep(delay)` rejects negative durations; zero is allowed.
`after` and `since` accept signed offsets and differences. `since`,
`reached`, and `sleepUntil(deadline)` reject instants from another clock
domain. An instant is opaque and cannot be supplied as external input.
JSON arguments of type `Duration` and `Timestamp` are signed integer
nanoseconds; timestamps count from the Unix epoch without leap seconds.

```tessera
use std.time as t

main() : () → Bool ←
  start ← t.monotonicNow()
  deadline ← t.after(start, t.milliseconds(10))
  _ ← t.sleepUntil(deadline)
  t.reached(t.monotonicNow(), deadline)
```

Run with `tessera run PATH --clock-monotonic --timer </dev/null`. `reached` tests
`now ≥ deadline` in the monotonic domain, so wall-clock corrections do
not affect expiry. `tessera plan PATH --primitives` shows signatures,
effects and simulation support for the time operations used by a plan.

| Effect | CLI grant (`run` or `inspect`) | `[grants]` key |
| --- | --- | --- |
| `time.monotonic` | `--clock-monotonic` | `monotonic_clock = true` |
| `time.wall` | `--clock-wall` | `wall_clock = true` |
| `time.timer` | `--timer` | `timer = true` |

Any clock flag binds the system clock provider; each flag grants only
its named effect. Clock flags can be combined with `--random-system`
and `--stdout`; none of these flags grants another provider's effects.
Without a clock provider, possible clock calls fail
preflight. With a provider but without a grant, a dispatched clock call
fails with `host_operation` (`Denied`). Package and delegated ceilings
apply to each grant independently. Rust embedders can use
`.monotonic_clock()`, `.wall_clock()`, and `.timer()` on `EffectGrants`
and bind either `StreamProvider::with_system_clock()` or
`VirtualProvider::with_clock(VirtualClock::new(epoch))`. The virtual
provider advances time synchronously instead of sleeping on the host.
The system timer blocks the interpreter thread.

`formatTimestamp` is pure and always takes a zone and a rule version:
`formatTimestamp(stamp, "UTC", "fixed-offset-v1")` prints an ISO-style
date with nine fractional digits. The pinned proleptic Gregorian rules
also accept fixed offsets such as `"+05:30"`; named IANA zones,
daylight-saving transitions and leap seconds are not supported. Pure
time operations need no clock grants. Integration
suites can use pure time operations, but their virtual file and output
provider does not bind clocks.

The interpreter runs every time operation. Stock Rust builds do too, in a
program that has effects, and native builds, with the same flags as
`tessera run`.

## Bind scoped TCP and HTTP

The ordered scalar interpreter exposes `std.net` and `std.http` to Rust
embedders. Bind a `NetworkTransport` with `EffectBindings::with_network`.
The stock CLI does not bind a network transport. `tessera effects PATH`
and `tessera plan PATH --explain` show possible network operations, and a
missing transport fails preflight.

Resolve, connect and listen use independent, exact allowlists. Every
operator, package and delegated grant set must allow an operation. For
example, the following optional package ceiling allows one named HTTP
destination and one numeric TCP listener:

```toml
[grants]
net_resolve = [{ host = "fixture.test", port = 8080 }]
net_connect = [{ scheme = "http", host = "fixture.test", endpoint = "127.0.0.1:8080" }]
net_listen = ["127.0.0.1:8081"]
```

Rust exposes corresponding `.net_resolve(ResolveTarget)`,
`.net_connect(ConnectTarget)` and `.net_listen(SocketAddr)` methods.
Resolve grants use canonical DNS names or numeric IPs. Connect grants
include scheme, host and numeric endpoint (including port). Direct TCP
uses `ConnectTarget::tcp`; IP-literal HTTP needs no resolution grant.
Every HTTP redirect is checked anew, and the adapter verifies the
actual peer before writing. A listener and every accepted connection
must have the granted local address. `LoopbackTransport` supports
loopback TCP and cleartext HTTP with an explicit static host map.
An embedding that supplies HTTPS must authenticate the URL host using
its TLS transport.

`std.net` provides `resolve`, `connect`, `listen`, `accept`, `read`,
`write` and `close`. `net.stream` operations use the originating connect
or listen grant. `NetHandle` is [affine](#move-owned-resources); `close`
consumes it, and all remaining resources close at the end of the run.
A successful positive-size read returns up to 8 KiB, or empty at
EOF. Failed writes close the connection because a prefix may already
have reached the peer.

Child tasks need the inherited capability as well as the endpoint grant:
`net.resolve`, `net.connect`, or `net.listen` as appropriate, and
`net.stream` together with the originating endpoint right for stream I/O.
HTTP checks these rights again for each redirect. Sockets opened inside a
task scope close on exit or cancellation; a child cannot capture a network
handle, pass it through a channel, or return one to its parent.

`std.http.get(url, maxBytes)` returns `⟨status, body⟩`. It sends only GET
and follows up to four redirects. For a server, use `std.net.listen`
and `std.net.accept`, then `std.http.receive(connection, maxBytes)` to
consume the connection and obtain `⟨method, target, body, reply⟩`.
`std.http.respond(reply, status, body)` consumes the reply handle even
if a write fails. It completes short writes in order and closes the
connection; there is no second response on that connection.

The HTTP adapter uses `ureq-proto` for HTTP/1.x framing. It supports one
exchange per connection, with no upgrades, decompression, or
`Expect: 100-continue`. It bounds headers to 8 KiB, bodies to the supplied
limit (at most 1 MiB), and wire framing overhead separately. Each socket
operation has two seconds, and a GET has them for the entire redirect chain.
Other tasks run [while one waits](notes/language/expansion.md#waiting-for-sockets),
and an earlier deadline around the task cancels it there. An embedder's
transport takes part in this if its sockets have a `descriptor`; otherwise
they block all tasks and must honor their timeout. Errors such as `Denied`, `LimitExceeded`, `Protocol` and
`TimedOut` are ordinary `IOError` results. An embedder using the Rust
`log` facade should leave wire-level `ureq_proto` trace logging disabled.

## Format source

```sh
tessera fmt examples/*.tes examples/specs/*.tes   # rewrite in place
tessera fmt --check src.tes                  # list files that differ, exit 1
tessera fmt - < src.tes                      # stdin to stdout
```

If a function or a test uses a name that it neither defines nor imports, and exactly one module of the standard library exports it, the formatter adds the name to a `use` line: to the line for that module if there is one, otherwise to a new line after the other imports. A name that several modules export, such as `append`, is left to you. `--check` lists such a file as different. `run`, `check` and `test` still refuse it.

Otherwise the formatter changes whitespace only. It puts single spaces around `←`, `→` and binary operators and after commas. Ranges, brackets, indexing, `einsum` subscripts, `∑i,j` index lists, `↑3`, `⊕⧻`, `²` and field access stay tight. Local bindings get two spaces of indentation, plus two more for each bracket still open from an earlier line. A record that spans lines is written `⟨ a: …` through `… ⟩`; a one-line record stays tight. Whether a name and its opening parenthesis are separated (`sum (x²)` or `abs(x)`) is kept as written. Trailing comments on consecutive lines align, and runs of blank lines collapse to one.

Contract clauses are only trimmed, with runs of blanks collapsed, because several contract readers compare words. The formatter checks that tokens stay on their original code lines, the syntax tree and documentation attachments are equivalent, and a second pass produces identical bytes. For older executable forms outside the shared tree's grammar, it checks the result with the legacy readers as well. If it cannot verify a rewrite, `tessera fmt` reports an error and leaves that file unchanged; editor formatting returns no edits.

Comments keep their text, including trailing spaces. Literals keep their
exact spelling, including escapes, spaces and line endings inside a
multiline text block. The formatter can move a block's opening delimiter
to the suite's indentation; its contents and closing indentation stay as
written.

## Rename a name

```sh
tessera rename examples/analyze.tes mean average   # a name declared once
tessera rename examples/analyze.tes 5:3 centre     # LINE:COLUMN, from 1
```

Rename works on definitions, parameters, local bindings and `∑` index variables. It follows the parser's scoping: a local hides a definition of the same name from its binding onward, and index variables end with their field or line. Record field keys, field access, `einsum` and `reshape` brackets, keyword arguments such as `keysByCount(desc)` and comments are left alone. Renaming a record field would change the program's output, so it is not offered. Signatures and scoped contract clauses such as `ensures pick.result …` follow a renamed definition.

In module files, rename also covers names bound by `use`, shape variables a signature introduces (`: Vec F64 n`, also visible in `spec` clauses), `type` names and constructors, `x ↦ …` lambda parameters, `match` arm bindings and `property` generators. Names inside strings and runes are left alone; names inside `f"{…}"` interpolations are renamed. Renaming a name imported without an alias adds one, so `use stats (mean)` becomes `use stats (mean as average)` and the other module is unchanged. The CLI does not rename a `pub` name, because other modules may import it.

The new name must be a valid name that is not a builtin or keyword, is not already declared anywhere in the file and is not a name the file uses from elsewhere. Rename then checks that every use still refers to the same declaration and that the program infers the same types and plan as before. If anything differs, it renames nothing and reports an error. `tessera lsp` offers the same rename, plus go to definition, references and highlighting of every use of the name under the cursor.

Incomplete declarations have syntax diagnostics on their original source
ranges. Local navigation, highlighting and rename can still work in
declarations the parser recovers after an error.

In an editor, `tessera lsp` also shows the inferred type of every parameter, local binding and helper as an inlay hint and in hover. Element bounds use `Int[lo..hi]` and leave out a side that is unbounded, and lengths name the values they depend on: `ys: Vec Int[1..] positive(xs)`. A helper called with different types shows each, separated by `|`.

## Work on packages in an editor

`tessera lsp` reads every module of the package that owns an open file, with unsaved buffers taking precedence over disk.

- **References and rename across modules.** On a `pub` definition, references list every importer: selective imports, re-exports, aliased imports and `s.name` through a namespace. Rename edits all of them in one change. Importers that use an alias keep it, so only `use m (mean as μ)` changes, not the uses of `μ`. An unaliased import is renamed together with its uses. Rename refuses if any importer already binds the new name. It then re-resolves the whole renamed package and requires every reference to reach the renamed definition. Files that are not open are edited too; the editor applies those edits.
- **Completion.** Inside a body: the parameters, shape variables and earlier bindings in scope, the file's definitions and imports, prelude names and keywords. After `s.` for `use stats as s`, and inside `use stats (`, it offers what the module exports, with signatures. Completion only resolves the file's imports, so it works while the body is still incomplete.
- **Fill a hole.** On a definition whose body is `← ?` and that has a `spec`, the *Synthesize implementation* code action makes the same checked edit as `tessera synth FILE --only NAME --write`, to the open buffer. Clients that resolve code actions lazily start the search only when you pick it. The action does not run Lean; run `tessera check` for proofs.
- **Where a calculation can fail.** Each check inference could not discharge appears at the end of the line of the operation it guards, as `can fail: finite division by xs → length on evaluated lanes`, and hover on that line lists them. Lines with nothing left to check stay clean. A check inside a helper defined in the same file appears at each call, marked `(in mean)`, because the caller's input decides whether it fails; in a module file the helper's own line also keeps the checks it needs on any input. When one kind of check repeats on a line, the hint names each operation, as `finite arithmetic: ys − μ, (ys − μ) × (ys − μ)`. In module files, checks from imported helpers stay in their own files.
- **Native tests.** Save new files once, then run a unit test, property, table or individual row from its code lens. The runner uses open buffers, including unsaved changes to imported helpers. Neovim shows results beside the selected cases. Properties use seed `0`.
- **Semantic highlighting.** Tokens come from the same scanner and resolver as the compiler: parameters, bindings, shape variables, imports, namespaces, types, constructors, prelude names, keywords, strings, numbers, comments and documentation, with `declaration` and `public` modifiers.
- **Standard library sources.** A file under a checkout's `stdlib/1` is checked as the `std` package, with its other modules read from the same checkout rather than the copy built into `tessera`. Imports and names resolve, and go to definition stays in the checkout. Its definitions are checked where programs call them, so the editor reports resolution errors only.
- **Hidden preconditions.** A public definition that fails on inputs its `spec` does not exclude is reported as in [`tessera check`](#hidden-preconditions-in-public-definitions): a warning with a quick fix that adds the `requires` clause (creating the `spec` block if needed) when callers still check afterwards, otherwise an information note.
- **Simulation scenarios.** In a `sim` block, hover explains each section, `sim.…` directive and inspector, fault keyword, selected operation, outcome and modeled error by where it appears. On `main(...)` it shows `main`'s hover, and on a run binding it shows `main`'s result type or the handle action that made it. References and highlighting cover `main(...)` calls and the scenario's own bindings. Rename refuses both, because the harness requires `main` by name and refers to bindings in text such as `sim.acknowledge("retry")`. Operation names after `next`, `at` and `after` select standard operations, so renaming an import alias leaves them unchanged.

## Two ways to write Day 1

```tessera
solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻
```

Read right to left. `⊕⧻` computes ordered frequencies once. Both branches of `⟨… ∥ …⟩` receive those counts. `⍖` ranks keys by descending count and `⍏` by ascending count. `↑3` takes three keys and `∏` multiplies them. Try `cargo run -- inspect examples/day1-glyph.tes examples/day1.txt` for the same trace as the named program.

The compact form supports a chain or a single fork with an optional shared chain. `⊕⧻` is currently one operation.

To compare the views of either file without running it, use
`:TesseraView graph`, `:TesseraView pipeline` or `:TesseraView glyph` in
[Neovim](editors/nvim/README.md), or call
[`tessera/view`](verification/session.md#source-linked-views) in a session.
The same count slot feeds both branches. Follow a `take 3` requirement
back through its ranking and frequency table to see why it needs three
distinct input keys.

To change a `take` count or ranking direction from the view, press `e` on
its operation row in Neovim. The review shows the source patch, graph
sharing and any differences found in results or first failures on bounded
inputs before you approve the edit. The same workflow is available through
[`prepareViewEdit` and `applyViewEdit`](verification/session.md#review-a-view-edit).

To compare source and derived views on unfamiliar packages, run the
[multi-package repair benchmark](performance/authoring/repairs/README.md).
It uses the real editor views for supported library buffers and reports
source fallback for imports and F32. Edits and package verification use
the same interface in every arm.
In the [CLI and editor follow-up](performance/authoring/repairs/interface-trials/README.md),
the editor arm used `tessera/viewDelta`; six of ten initial buffers fell
back to source, and no participant requested a warm refresh.

## Record an integer run

```sh
printf '1 1 2\n' | cargo run -q -- run examples/day1.tes - --trace-out failed.json
cargo run -q -- trace check failed.json
```

The first command reports the usual bounds error and fails. The second
reports a complete recording of an application failure, including the
attempts before the error. `run --trace-out` supports the checked integer
CPU interpreter on Unix. It opts in to recording operation kinds, plan
structure, outcomes and counts. It records no application values,
diagnostic text, source text, fingerprints or paths. Use the flag only
when that metadata is safe to disclose.

Choose a new path in a directory you trust. The file is published
atomically with owner-only permissions. Collection or publication
problems leave the application result and exit status intact. Use
`trace check FILE --salvage` to inspect a surviving prefix of an
unsealed file. A prefix cannot establish the application outcome or
how much evidence was lost. See the [trace format and limits](notes/observability/events.md#checking-a-local-json-trace).

Rust hosts can use the [bounded collection API](notes/observability/collection.md#checked-integer-collection-api)
to count, sample or select metadata across repeated checked integer runs,
and retain the most recent complete records when a run fails.

For CPU arrays, a separate [path recorder](notes/observability/collection.md#cpu-array-path-observations)
reports selected kernels, fallbacks, guard outcomes and elapsed CPU time.
Rust hosts can call `Program::run_array_observed` in the interpreter or
generate an opt-in `kernel_dims_observed` with
`tessera plan ARRAY.tes --rust-observed`. Use the regular `--rust` export
to leave timing and collection code out of the generated source.

Use `tessera trace query failed.json` for JSON with observed attempts,
static plan facts and a completeness summary. Use
`tessera trace query failed.json --tessera | tessera run examples/trace-query.tes -`
to query the typed snapshot with `std.observe`. Both read the saved trace
without running the original program again.

Use `tessera trace compare BASELINE.json CANDIDATE.json` to compare
release latency from private [timing harness manifests](notes/observability/collection.md#comparing-release-profiles).
The JSON reports matched quantiles and eligible, complete and missing
populations by configuration and clock. `run --trace-out` produces
untimed artifacts; it does not produce these manifests.

Use `tessera trace export failed.json --to handoff.json` to create a
metadata-only JSON export at an explicitly authorized, new local path.
Choose a trusted directory and use this command only if the observed
outcomes, counts and causal structure are safe to disclose. Add `--events`
for a private binary recording, or `--salvage` for an unsealed prefix.
The export preserves reported loss and lists omissions; it contains no
source identities, timestamps, proof status or replay data. See the
[export schema and OpenTelemetry mapping](notes/observability/collection.md#authorized-export).

For local history, opt in per run with `--trace-history` instead of
`--trace-out`. `tessera trace last` reads the most recently published
snapshot, including failed runs. Add `--tessera` for the typed view.
Ordinary runs and `--trace-out` do not populate history. The owner-only
store under `$XDG_STATE_HOME/tessera/trace-history` (default
`~/.local/state/tessera/trace-history`) retains up to 24 hours and 256 MiB.
See [local trace history](notes/observability/events.md#local-trace-history)
for expiry, quota and access rules.

To explain a new run, use `tessera explain --run examples/day1.tes -`
with integer input. Add `--json` for the structured view, or add `--source`
to authorize source locations and snapshot fingerprints for failures from
public sources. Add `--reconstruct` only to request a separate reference
execution and metadata view. The observed run's success or failure sets
the exit status.

Run `cargo run --offline --example coverage` to see cumulative counts for
integer graph operations and scalar branches. The Rust coverage API reports
raw and eligible inventories, checked errors, and why declared contracts
didn't run. See [Counting coverage](notes/observability/events.md#counting-coverage).

## Inspect an optimization

```sh
cargo run -- plan examples/day1.tes
cargo run -- plan examples/day1.tes --explain
cargo run -- plan examples/day1.tes --json
cargo run -- plan examples/day1.tes --costs
cargo run -- plan examples/day1.tes --lean
cargo run -- check examples/prefixes.tes --input examples/prefixes.txt --explain-reuse
```

For integer graphs, `--explain` and `--json` describe the same static decisions.
Follow each output back through numbered slots to input `%0`. The two rankings
in Day 1 share the count table. Each preserves first-seen ties: reversing one
ranking would change the product of the first three keys on `[2,3,5,7]`
from 30 to 105. Counterexamples illustrate rules independently of the
program's declared domain. Planner cutoffs never change that domain.
Work estimates describe traversals and buffers. Use `check` for proof evidence.

Ordinary integer planning examines at most 256 strict `take` sites in graph
order, charging rejected candidates too. Remaining sites keep their reference
producers. This bound covers prefix search; counting uses and direct rank
and distance dispatch still traverse the graph. No tuning runs automatically.
`planning.modeled` counts work on a successful path, including construction
and reuse of count tables and checks. Proof obligations count selected sites,
even when a theorem can be reused. `--costs` additionally times parsing and
lowering of the linked source, then use counting and prefix selection. These
single measurements exclude linking and report formatting. Native compilation,
proof checking and execution do not run here; their timings stay `null`.

The [prefix example](examples/prefixes.tes) exercises four rules in one graph. When the only use of an intermediate vector is `take k`, `run` can avoid building the rest:

| Stage before `take k` | Execution plan |
| --- | --- |
| `keysByCount(asc)` or `keysByCount(desc)` | Keep the best `k` keys, with first-seen ties |
| `sort` | Keep the smallest `k` integers, including duplicates |
| `reverse` | Read at most `k` elements from the end |
| `positive` | Stop after finding `k` positive elements |

The first two rules apply only for `k ≤ 16`, a provisional cost heuristic. `take` still fails when there are too few qualifying elements. A second consumer or output disables the rewrite for that vector. `inspect` always runs the reference graph to show every value.

`plan --lean` prints supported universal contract proofs and local optimization obligations. The [mixed-rule trial](verification/README.md#spike-4-mixed-prefix-rules) exercises the optimization rules. Ordinary runs require only Rust and do not invoke Lean. The theorems cover a list model; the Rust implementations and the translation from the graph are tested separately.

### Certify a graph transformation

```sh
cargo run -q -- certify examples/prefixes.tes
cargo run -q -- plan examples/prefixes.tes --certificate
```

`certify` asks Lean to check one theorem comparing the original and optimized graphs, including all four rewrites in this example. It checks that ordered output fields and success or failure agree for every input in the graph model. Lean checks each reader of a shortened vector, including both inputs of binary operators. A graph with no eligible rewrites gets an identity proof.

`plan --certificate` exports the theorem and its proof as Lean source without invoking Lean. `certify --fresh` uses a private worker and rebuilds the library. The default can reuse a warm worker, but checks the concrete graph theorem again each time. Use `check` for contracts and `--against` comparisons. [Scope and replay instructions](verification/README.md#spike-23-graph-certificates).
