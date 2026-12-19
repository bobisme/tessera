# Tessera language design

Tessera is an array language for humans and AI agents. The goal is to write
an entire application in the language that expresses its mathematics. A
reader should be able to follow a value from its source, through a typed
calculation, to an observable result, and ask what evidence supports each
step.

**Status: working design.** This document records where we want to go.
The [command guide](GUIDE.md), [type guide](TYPES.md), [array
reference](ARRAYS.md) and [GPU guide](GPU.md) describe what runs today.
Examples below illustrate the design and may use several future features
together.

- **Decisions** are constraints on future work, even where implementation
  is pending.
- **Proposals** are concrete ways to meet those constraints. Their spelling
  and behavior are open to revision.
- **Open questions** identify choices that matter to the next design pass.

## What a complete program should be able to do

Today [the batched decoder](examples/batched.tes) expresses a Transformer
and its gradients. [Its Python driver](examples/batched.py) reads text,
builds a vocabulary, samples windows, runs training, saves checkpoints and
generates dialogue. Moving that driver into Tessera is a useful test of
the language. It requires strings, files, iteration, randomness and
recoverable errors without giving up the mathematical clarity of the model.

A second test is much smaller: write a statistics library, use it from a
different package, discover a missing function, synthesize its body and
verify an edit. This should work on an ordinary CPU, offline, with the
same definitions the editor displays.

## Design commitments

1. **Keep the common case short.** A pure function can be one line.
   Names, pipelines and mathematical glyphs should compose. A package,
   explicit signature and proof are optional for a standalone calculation.
2. **Make abstraction inspectable.** Preserve source locations, names,
   inferred types, shapes, effects and failure conditions through lowering.
   Explain sharing, specialization, fusion and the decisions behind them.
3. **Preserve behavior as programs get faster.** Checked arithmetic,
   failure order and observable effects constrain optimization. Expose
   numerical approximations explicitly. Keep CPU builds independent of
   GPU libraries and hardware.
4. **Make specifications ordinary source.** A definition can begin as a
   promise. Readers must be able to tell what was assumed, tested, proved
   or left unresolved.
5. **Design system interfaces for deterministic simulation.** The same
   application code should work with real, restricted, simulated and
   replayed environments.

## Definitions and specifications

**Decision.** One source format, `.tes`. The order is documentation,
function header, optional indented `spec`, then `←` and the body.
Use plain indentation. The formatter keeps the structure visible without
decorative borders.

```tessera
square(x) ← x²

pub mean ← sum ÷ length

## Population standard deviation.
pub stddev(xs) : Vec Real n → Real
  spec
    requires n > 0
    ensures result ≥ 0
  ←
    μ ← mean xs
    mean ((xs - μ)²) → sqrt
```

`##` documents the following definition. `pub` makes it part of the
module's public interface. A signature can constrain an inferred type.
The contract belongs to the definition whose header encloses it. It can
refer to parameters and dimensions by name, and to the return value as
`result`, including fields such as `result.mean`.

`requires` states an obligation on callers. `ensures` describes successful
returns. For example, `ensures result ≥ 0` on an integer square leaves a
separate question: can multiplication overflow? The checker should report
both answers. A predicate outside a prover's supported fragment remains
visible as an outstanding obligation.

### Holes and synthesis

**Decision.** `← ?` marks a missing implementation. A file can contain
only such definitions, or mix them with implemented helpers and tests.
This also supports keeping a reference specification independent of a
candidate implementation.

```tessera
pub smallest(xs)
  spec
    requires length xs ≥ 3
    ensures length result = 3
    ensures nondecreasing result
    ensures smallestOf(result, xs)
  ← ?
```

The checker can reason about a caller **conditional on** this contract.
It must name the unresolved dependency. A reachable hole prevents
execution or an executable build. Unrelated completed definitions remain
usable. A typed hole without a sufficient contract may have many possible
implementations; report the missing information.

**Proposed workflow:**

```sh
tessera check selection.tes
tessera synth selection.tes --only smallest
tessera synth selection.tes --only smallest --write
```

The last command would validate a candidate and replace only the selected
hole. Preserve documentation, contracts, neighboring definitions and user
edits. Failed synthesis leaves the file unchanged. Report the evidence for
the candidate separately from the edit.

**Migration.** Convert the repository's 17 `.spec` files, existing contract
forms, examples, tests, documentation and editor routing together. Retain
independent evaluation fixtures, multi-output field order, repair and
synthesis coverage. We do not need a second parser for legacy source.

## Modules and packages

**Decision.** A file is a module. Definitions are private by default.
Put `pub` on the definition so an author can see its visibility at the
point of edit. Generate the public interface from resolved definitions,
including re-exports, documentation, types, contracts and effects.

Prefer selective imports. The following are alternatives:

| Source | Meaning |
|---|---|
| `use stats (mean, variance)` | Bring two public names into scope. |
| `use stats (mean as μ)` | Give one definition a local name. |
| `use stats (*)` | Explicitly import all public names. |
| `use stats` | Bind a namespace for `stats.mean`. |
| `use stats as s` | Bind a shorter namespace for `s.mean`. |
| `pub use stats (mean)` | Forward a public definition through this module. |

Import order must never silently select between conflicting definitions.
Report both origins and suggest an alias. Resolve a definition once and
retain its identity through aliases and re-exports. Keep local bindings,
dimensions and contracts scoped to their original definitions.

```tessera
use stats (mean as μ, stddev as σ)

pub zscore(xs) ← (xs - μ xs) ÷ σ xs
```

Moving `mean` across a file boundary should preserve its opportunities for
sharing and optimization. It should also preserve its failure behavior,
the caller's obligations and the ability to inspect its implementation.
An edit to a transitive dependency must invalidate affected plans,
diagnostics and verification results.

### Package layout and identity

**Decision.** Use `tessera.toml`, local paths and Git dependencies.
A registry can come later. An ordinary standalone file remains useful
without a manifest.

```toml
[package]
name = "analysis"
version = "0.1.0"

[dependencies]
stats = { path = "../stats" }
signal = { git = "https://github.com/example/signal" }
```

The dependency key gives the local import name. Resolve paths relative
to the owning manifest. Record exact Git revisions, including transitive
ones, in `tessera.lock`. A branch moving upstream must not change a
locked build. Separate fetching and updating from inspection. Never run
dependency installation scripts implicitly.

**Proposed layout:**

```text
analysis/
  tessera.toml
  tessera.lock
  src/
    lib.tes
    main.tes
    stats/
      mod.tes
      descriptive.tes
      regression.tes
  tests/
    analysis.tes
```

| Proposed root | Meaning |
|---|---|
| `self` | Current module |
| `super` | Parent in the module hierarchy; may repeat |
| `package` | Current package root |
| `std` | Standard library |
| Dependency key | Public interface of that dependency |

For example, `stats/regression.tes` could use
`use super.descriptive (mean)`. `src/lib.tes` could expose
`pub use self.stats (mean)` to consumers. CLI and editor must resolve
the same files from different working directories. Unsaved documents
take precedence in the editor.

**Open:** finalize directory interfaces, unqualified local lookup versus
dependency names, standalone entry selection, import cycles, unused
definitions and how `--use` and `--learn` interact with modules. Specify
Git selectors, conflicting revisions and offline cache misses before
shipping dependency resolution.

## Values and computation

### Arrays, functions and shapes

**Direction.** The same function should work in ordinary calls, pipelines
and higher-order operations. Preserve the distinction between applying a
function to a whole array and lifting it over elements or cells. A `mean`
over a matrix needs an unambiguous reduction domain.

```tessera
square(x) ← x²
smallestThree ← sort → take 3
scaleBy(k) ← x ↦ x × k
```

The closure syntax is a proposal. Settle capture, partial application,
rank, broadcasting and specialization together. Sharing requires compatible
arguments, instantiations and effects. Calling an imported helper twice
with different shapes must not accidentally equate its local dimensions.

Keep rectangular arrays efficient. Track equalities such as
`tokens = batch × context` so a single attention program can handle
different batch sizes. Infer common single-unknown cases, check exact
division, reject ambiguous zero extents and preserve allocation limits.
Show which constraints were proved statically and which survive as guards.

Named records should let a decoder group related parameters. A structured
gradient request should expose which leaves are trainable, how shared
weights accumulate gradients and where each leaf lives in optimizer state.
This is a design target; the rules for aliases and record identity are open.

### Text and collections

**Proposed vocabulary:**

| Type | Intended meaning |
|---|---|
| `Bool` | Truth value |
| `Byte` | Alias of `UInt8` |
| `Rune` | Unicode scalar value |
| `String` | Immutable Unicode text |
| `Bytes` | Arbitrary byte sequence |
| `Vec Rune n`, `Vec Byte n` | Arrays with a known or symbolic element count |

Use `'A'` for a rune and `"A"` for text. The proposed default unit for
text operations is the rune. For `"こんにちは"`, `length` would return 5
and the UTF-8 byte length would be 15. A user-perceived character may
contain several runes. Expose grapheme segmentation explicitly. Document
indexing cost and define how invalid byte sequences are handled.

`["Alice", "Bob"]` illustrates why variable-length sequences matter.
Choosing a representation for ragged values affects `words`, tokenization,
indexing and `map`. Preserve rectangular shape guarantees when every
element has the same shape. Decide how sequences, tuples, records, sets,
dictionaries and tagged variants compose before adding separate syntax
for each. String lexing must also account for `#` inside literals,
escaping, interpolation and multiline source locations.

### Control flow and failure

**Direction.** A scalar conditional evaluates only the selected branch.
Array selection may evaluate both operands; make that distinction explicit
where one operand can fail. Prefer transformations such as `map`, `fold`,
`scan` and bounded iteration that expose structure to the compiler. An
immutable state transition can reuse storage when earlier values are no
longer observable.

Use explicit recoverable results for expected errors such as a missing
file. Keep contract violations, numerical failures, resource exhaustion
and unresolved implementations distinguishable in diagnostics. Decide how
`Result`, `Option`, pattern matching and propagation work together. A
possible postfix `?` for propagation must remain distinct from `← ?`.

## Effects and the system boundary

**Decision.** Infer effects and expose them in the typed interface.
Provide a way to restrict capabilities at execution time. A pure caller
can depend only on pure operations. Effects propagate through imports,
closures and higher-order calls. An explicit effect declaration, if present,
should bound what the implementation may do.

```tessera
use std.fs (readText)
use std.io (print)

main() ←
  text ← readText("alice.txt")?
  text → words → frequencies → print
```

For this proposed program the interface would report `fs.read` and
`io.stdout`. When the path comes from input, report that the path is
dynamic. A static report describes possible effects. The runtime must
enforce actual permissions at the point of use.

Represent ordering dependencies explicitly in the graph. Reading the same
path twice may yield different contents. Printing the same value twice
is observable. A failing calculation before a write may prevent that
write. Sharing, elimination, speculation and parallel scheduling must
respect all three facts.

### Randomness and secrets

Keep three sources distinct:

1. **Pure random generation.** Explicit keys, seeds and splitting support
   reproducible training, property tests and simulations. Specify the
   generator version and stream assignment. Independent draws should not
   change because the optimizer reordered unrelated work.
2. **System randomness.** Obtaining a fresh ordinary seed is an effect.
   Simulation can supply a deterministic implementation.
3. **Cryptographic entropy.** Use maintained platform facilities and
   established libraries through a separate capability. Ordinary seeded
   generators cannot satisfy production requests. Any simulated substitute
   must be explicitly test-only and isolated from production use.

**Proposal:** opaque `Secret` values with redacted inspection, diagnostics
and traces. Decide which operations may reveal or serialize them. A replay
that needs unavailable sensitive input must identify that limitation.

Write as much of `std` in Tessera as practical. Start with arrays,
mathematics, text, bytes, collections, random generation and testing.
Expose narrowly scoped runtime primitives for files, paths, streams,
clocks and other host services. Native bindings must declare their effects
and whether the simulator can model them.

## Deterministic simulation testing

**Decision.** Every observable system interaction goes through a runtime
capability. Production code should require no mock-specific branches to
run under deterministic simulation testing (DST).

| Capability | Simulation model |
|---|---|
| Files and streams | Virtual files, buffering, partial writes, flushes and crash persistence |
| Wall and monotonic clocks | Independently controlled time and timers |
| Environment and processes | Explicit variables, arguments, lifecycle and restart |
| Randomness | Versioned deterministic streams for ordinary randomness |
| Scheduling | Recorded choices among runnable tasks |
| Network | Modeled delivery, delays, loss and partitions |

Start with files, time and seeded choices. Concurrency and distributed
models can follow. A simulation must report an unsupported effect instead
of silently calling the host. Each model must state its assumptions:
for example, whether an acknowledged write survives a crash before flush.

**Proposed test:**

```tessera
sim "failed replacement preserves the saved configuration"
  seed 42
  setup
    fs.write("config.txt", "version=1")
  fault
    next fs.write fails diskFull
  run
    result ← updateConfig("version=2")
    restart()
  expect
    result is Err
    readConfig() = "version=1"
```

Here the test harness retains the outcome while the application restarts.
Explore inputs, schedules and faults independently. Check invariants at
meaningful transitions. Minimize a failure across all three dimensions
while preserving the failure being investigated.

**Replay contract.** Save the seed, program and dependency identities,
runtime and model versions, initial environment, relevant inputs, virtual
time, fault events and scheduling decisions. Detect divergence at the
first incompatible event. A seed alone may be insufficient. Replaying a
system schedule makes no promise of bitwise equality across GPU targets
or floating-point policies.

## Tests, coverage and evidence

**Decision.** Make unit and property tests native to Tessera. Support
tests beside definitions and in separate test modules. Keep test-only
code out of ordinary executables. The forms below are proposals:

```tessera
test "variance of a constant"
  assert variance [7, 7, 7] = 0

test mean
  [1]          ⇒ 1
  [1, 2, 3]    ⇒ 2
  [2, 4, 6, 8] ⇒ 5

property "sorting is idempotent"
  for xs : Vec Int n
    sort (sort xs) = sort xs
```

`⇒` pairs example inputs with expected outputs. Compare this shorthand
with ordinary iteration over rows before committing to table syntax.
Give failing rows stable identities and show expected and actual values.

Use a common case format for generation, shrinking, replay and regression
tests. Each strategy answers a different question:

| Strategy | Question |
|---|---|
| Unit and table tests | Do these examples produce the expected outcomes? |
| Property testing | Can generated values falsify a claim? |
| Coverage-guided fuzzing | Can mutation reach unexplored behavior, including malformed input? |
| Differential testing | Do implementations agree under their declared semantics? |
| DST | Can an allowed schedule, fault or time change break an invariant? |
| Mutation testing | Would the tests catch a small change in behavior? |
| Formal verification | Which precise claim was established, under which assumptions? |

Use contracts to generate valid inputs and boundary cases. For
`0 ≤ k ≤ length xs`, generate `xs` and `k` together and preserve their
relationship during shrinking. Test intentional violations separately.
Report discarded cases and vacuous successes. A surviving mutant may be
equivalent; record inconclusive cases separately.

### Coverage worth measuring

**Proposal.** Start with source and graph coverage in the reference
interpreter. Give each definition, expression, branch and obligation a
source identity. Retain provenance through inlining, fusion, specialization
and elimination. Keep instrumentation optional and omit it from normal
production builds.

```tessera
solve(xs) ← xs → frequencies → keysByCount(desc) → take 3 → product
```

One covered line can hide a failure at `take 3` that prevented `product`
from running. Count attempts, successes and failures per operation. Report
which implementation ran; exercising the interpreter says nothing about
whether a generated kernel executed.

| Dimension | Useful observations |
|---|---|
| Source | Executable lines, functions, expressions, branch outcomes, conditions and errors |
| Contracts | Satisfied and rejected preconditions, boundaries, evaluated postconditions and vacuity |
| Arrays | Empty, singleton, ragged, incompatible and unaligned shapes; numeric limits and overflow |
| System | Modeled success and failure outcomes, injected faults and recovery paths |
| Execution | Reference, optimized, fallback and device paths actually taken |
| Simulation | Seeds, distinct traces, schedule choices and fault combinations explored |

Publish a percentage only with a defined denominator. State which shape
categories and modeled faults were eligible. Report unobserved, proven
unreachable and unavailable paths separately. For unbounded schedules
report exploration counts. Do not infer source execution from an optimized
node when the mapping is ambiguous.

Feed gaps back into input generation and fault injection. Suggest small
permanent regression cases for review. Start with human-readable summaries
and versioned JSON, including changed-code coverage. HTML, LCOV and CI
thresholds can follow. Keep project-specific obligations visible when an
interchange format cannot express them.

**Evidence stays separate.** For each claim, identify the tested program,
target, bounds, assumptions, numerical policy and proof boundary. A proof
about reference semantics, successful tests on a GPU and a proof of
equivalence to generated code are three different results. Never merge
them into a confidence score. See [existing verification
boundaries](verification/README.md).

## Tools and sequencing

Keep `tessera fmt` canonical. The CLI and language server should share
resolution, diagnostics and inferred interfaces. A person reading a
hover and an agent querying structured output should see the same facts.
Useful proposed queries include:

```sh
tessera exports stats --json
tessera effects src/main.tes
tessera test --coverage
tessera coverage --diff main --json
tessera replay failures/config.trace
```

**First milestone: modules, packages and unified source** (`bn-mop6`).
Demonstrate a checked library and consumer, transitive edit invalidation,
an offline locked build and a synthesis edit that preserves surrounding
source. Settle the remaining resolution rules before implementing them.

**Next design pass:** work through the value model, function application,
error propagation and effects together. Use a text-processing application
and a simulated filesystem failure to test the interfaces before expanding
the standard library. Preserve source and event identities from the start
so testing and coverage can share them.

The deferred language goals track [the existing examples](examples/):

| Goal | Acceptance example |
|---|---|
| `bn-q067` · Composition | Extract reusable heads and blocks; compare outputs, gradients and failures. |
| `bn-2hry` · Abstraction | Replace repeated signatures and positional weights with inspectable groups. |
| `bn-1grt` · Shapes | Run one attention source at several batch sizes and context lengths. |
| `bn-78uy` · Consistency | Compare acceptance, diagnostics and execution across tools and targets. |
| `bn-sim5` · Ergonomics | Measure the steps to write, inspect, break and repair real programs. |

Further GPU scaling (`bn-17u6`) is deferred. Keep the [performance
protocol](performance/README.md) intact: use strong baselines, distinguish
single-core and parallel results, include unseen workloads and report
regressions alongside wins.
