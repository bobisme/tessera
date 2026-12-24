# Tessera language design

Tessera is an array language for AI agents. The goal is to write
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

The [language design index](notes/language/README.md) maps each design
task to worked examples, rejected alternatives and acceptance checks.
The [seven application reviews](notes/language/programs.md) show where
these choices interact. New choices in those notes are proposals for
review; completing a design task does not imply compiler support.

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
6. **Make execution observable by construction.** A reader should be able
   to connect a run to the source, plan, costs and failures that explain
   it without adding logging calls. Make capture optional, bounded and
   subject to explicit permissions. Say when the evidence runs out.

7. **Optimize for total tokens to a verified correct program.** Default
   to ordinary source edits. Supply targeted semantic context on demand.
8. **Keep ordinary calls composable.** Infer suspension through effects.
   Make concurrency explicit and allow a caller to forbid suspension.
9. **Ship standalone native applications.** Every production feature must
   have a native path. Required durability travels with the executable.
   Never silently substitute volatile execution or an interpreter.

The [application design](notes/language/next.md) develops these decisions
through a typed data pipeline, an order machine and a recoverable service.
It records proposed interfaces, execution guarantees and release gates.

## One program, several views

The [original language sketch](notes/brainstorm.md#one-program-three-views)
asks whether a person editing a pipeline, someone reading glyphs and an
agent inspecting a graph can reason about the same program. The
[frequency pipeline](examples/day1.tes), its [glyph form](examples/day1-glyph.tes) and
the [session API](verification/session.md) give us a first test.

**Proposal.** Keep the author's `.tes` file authoritative. Generate
alternate views from the same resolved graph, with links back to source.
Viewing a glyph expansion and dismissing it must leave every byte alone.
Applying an edit must preserve unaffected comments, bindings and contracts.
Reparse the proposed diff and show any change to sharing, failure order or
public results before acceptance. Refuse stale or ambiguous source edits.
Opening a file must never run application effects.

Give each primitive one reference entry for its argument order, type,
shape, tie and empty-input rules, checked failures and applicable laws.
Use it for glyph hover, documentation and agent queries. For `take 3`,
show the required length and follow it back through ranking to **three
distinct input keys**. Compare edits by first-pass correctness, repair
steps and total tokens including context and tool replies. The
[token experiment](notes/brainstorm.md#what-a-glyph-costs) gives us a
reason to retain readable names even when a glyph is shorter on screen.

## Definitions and specifications

**Decision.** One source format, `.tes`. The order is documentation,
function header, optional indented `spec`, then `←` and the body.
Use plain indentation. The formatter keeps the structure visible without
decorative borders.

```tessera
square(x) ← x²

pub mean ← sum ÷ length

## Population standard deviation.
pub stddev(xs) : Vec F64 n → F64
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

### What does the contract determine?

Extend the [existing completeness checks](verification/README.md#spike-9-specification-completeness)
to let a reader select a field or calculation of interest. For a pure
function, report these [four questions](notes/brainstorm.md#let-the-language-check-the-question)
independently:

1. **Domain:** can we exhibit an input satisfying the requirements?
2. **Existence:** does every admitted input have at least one legal result?
3. **Determination:** do all legal results for the same input agree on
   the selected value?
4. **Implementation:** does the body meet the promises? Report successful
   return, failure and termination obligations separately.

For example, suppose a specification ranks keys by frequency but leaves
ties open. On `[5,5,2,2,3,3,1,7]` the three most frequent keys are
`5,2,3` in some order. Their product is always `30`. For the least
frequent keys, both `[1,7,2]` and `[1,7,5]` are legal, giving `14` and
`35`. Show the two witnesses and ask which behavior the author wants.
The existing `keysByCount` primitive already breaks ties by first
appearance; the ambiguity belongs to the hypothetical contract.

Agreement on this input says nothing about all inputs. An empty set of
legal results is a contradiction, never evidence of a determined answer.
Samples can refute determination; agreement within a candidate pool
must state the pool and bounds. Keep `inconclusive` when search runs out.
An editor selection narrows the question being asked. It cannot weaken
the public contract or grant an optimizer permission to change other
outputs, checked failures or effects.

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

**Preserve the identity of a missing definition.** Reuse one candidate
implementation at all its call sites. Independent holes remain distinct
even when their signatures match. In the [shared tie-order example](notes/brainstorm.md#run-a-program-with-a-hole-in-it),
all four keys `[2,3,5,7]` tie. With one shared tie order, the two products
agree and their difference is zero. Choosing orders independently permits
`105 − 30 = 75`. Check this distinction through formatting, inlining and
graph edits. This is analysis of possible completions; ordinary execution
still rejects reachable holes.

The current [`completions` command](GUIDE.md#compare-possible-completions-of-a-caller)
checks scalar integer outputs on one concrete input. Each hypothetical
return is bound to the resolved declaration and its argument value. This
keeps inlined calls correlated even if their arguments occupy different
graph slots. The analysis reports whether its search was exhaustive and
assumes successful returns from the holes.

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

Keep the originating definition and the caller's source location available
even when a helper is inlined. A trace from an older build should open
the corresponding revision or say that it is unavailable. A matching
line number in the current tree is insufficient evidence of identity.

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

**Proposed resolution.** Reject ambiguous sibling and dependency names
and import cycles. Check all definitions in a loaded module. Packages run
`main` in `src/main.tes`; standalone files prefer `main` and otherwise
run the last local value definition. See [module and synthesis rules](notes/language/modules.md)
and [editions and locks](notes/language/expansion.md#editions-dependencies-and-locks).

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

The proposed [application rules](notes/language/foundations.md#application)
place pipeline input last: `x → apply(square)` calls `apply(square,x)`.
Evaluate the pipe input first. Capture immutable bindings lexically and
instantiate dimensions afresh per call. Sharing requires compatible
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
Use transparent aliases and ordered structural records. Keep parameter
identity independent of [physical storage](notes/language/execution.md#memory-and-differentiation).

### Text and collections

**Proposed vocabulary:**

| Type | Intended meaning |
|---|---|
| `Bool` | Truth value |
| `U8` | Whole number from 0 to 255; arithmetic stops outside that range |
| `Rune` | Unicode scalar value |
| `String` | Immutable Unicode text |
| `Bytes` | Arbitrary byte sequence |
| `Vec Rune n`, `Vec U8 n` | Arrays with a known or symbolic element count |

Use `'A'` for a rune and `"A"` for text. The proposed default unit for
text operations is the rune. For `"こんにちは"`, `length` would return 5
and the UTF-8 byte length would be 15. A user-perceived character may
contain several runes. Expose grapheme segmentation explicitly. Document
indexing cost and define how invalid byte sequences are handled.

`["Alice", "Bob"]` illustrates why variable-length sequences matter.
Use `Seq String` here. Keep dense arrays rectangular; require an explicit
sequence context for ragged numeric rows. Decode UTF-8 strictly and
distinguish bytes from rune offsets. The [source and value rules](notes/language/foundations.md)
cover `#` in literals, escaping, interpolation, multiline locations,
nominal variants, collection order and equality.

### Control flow and failure

**Direction.** A scalar conditional evaluates only the selected branch.
Array selection may evaluate both operands; make that distinction explicit
where one operand can fail. Prefer transformations such as `map`, `fold`,
`scan` and bounded iteration that expose structure to the compiler. An
immutable state transition can reuse storage when earlier values are no
longer observable.

Use explicit recoverable results for expected errors such as a missing
file. Keep contract violations, numerical failures, resource exhaustion
and unresolved implementations distinguishable in diagnostics. Use
`Option` for absence, `Result` for recoverable errors and postfix `?`
to propagate `Err`. A missing body remains `← ?`. The [execution design](notes/language/execution.md)
specifies cleanup, failure order and scoped authority.

## Effects and the system boundary

**Decision.** Infer effects and expose them in the typed interface.
Provide a way to restrict capabilities at execution time. A pure caller
can depend only on pure operations. Effects propagate through imports,
closures and higher-order calls. An explicit effect declaration, if present,
should bound what the implementation may do.

```tessera
use std.fs (tryReadText)
use std.io (print)
use std.text (words)

type CountError ← Read(IOError) | Write(IOError)

main() : () → Result Unit CountError ←
  text ← (tryReadText("alice.txt") → mapErr(Read))?
  text → words → frequencies → serializeSorted → print → mapErr(Write)
```

The interface reports `fs.read` and
`io.stdout`. When the path comes from input, report that the path is
dynamic. A static report describes possible effects. The runtime must
enforce actual permissions at the point of use.

Represent ordering dependencies explicitly in the graph. Reading the same
path twice may yield different contents. Printing the same value twice
is observable. A failing calculation before a write may prevent that
write. Sharing, elimination, speculation and parallel scheduling must
respect all three facts.

Automatic instrumentation runs under a separate runtime policy. Enabling
it must neither grant the application new capabilities nor turn a pure
function into an effectful one. A trace writer's own file operations must
stay out of the application's effect stream and simulated schedule.
Reading trace history from application code, on the other hand, is an
explicit, permissioned read.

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
and traces. Forbid generic serialization and require reviewed provider
interfaces for public outputs. A replay
that needs unavailable sensitive input must identify that limitation.

Write as much of `std` in Tessera as practical. Start with arrays,
mathematics, text, bytes, collections, random generation and testing.
Expose narrowly scoped runtime primitives for files, paths, streams,
clocks and other host services. Native bindings must declare their effects
and whether the simulator can model them.

## Built-in observability

**Direction.** Take the automatic tracing and local query workflow of
[BAML](https://boundaryml.com/) and connect it to Tessera's typed graph.
The compiler knows how source expressions became executable work. The
runtime knows which work ran. A useful explanation needs both.

### What happened to my calculation?

Consider a library function called from two different modules:

```tessera
pub variance(xs) ←
  μ ← mean xs
  mean ((xs - μ)²)
```

Suppose a particular build fuses subtraction, squaring and reduction.
An illustrative report for one call might read:

```text
stats.variance   called from report.tes:18   input Vec F32 4096
  mean xs                 scalar captured: 0.012
  xs - μ                  fused; no separate array
  (xs - μ)²               fused; no separate array
  mean ((xs - μ)²)        scalar captured: 1.037
  CPU loop 2              8.1 µs measured for all three fused operations
  input elements          withheld by policy
```

The trace can explain why the array is absent. It cannot tell us its
seventh element. If permitted inputs are available elsewhere, the
reference interpreter could reconstruct an intermediate. Label it with
the interpreter and numerical policy used. An optimized run can round
differently, and executing a computation again can repeat external effects.
Never silently rerun a live effect to fill a gap.

Keep four kinds of information distinguishable in every view:

| Information | Example | Limit |
|---|---|---|
| Static facts | Inferred shape, possible failure, fusion decision | A plan does not establish that a path ran. |
| Runtime observations | Selected kernel, effect result, captured scalar | Attribute only what was recorded. |
| Summaries | Histogram, sampled latency, tensor norm | Include population, sampling and collection cost where known. |
| Reconstruction | Reference value or simulated effect | Identify the inputs, assumptions and replay boundary. |

Distinguish an eliminated operation, a missing event and a withheld value.
None of them means that the operation returned zero.

### Shared identities and events

**Proposal.** Use a versioned build description for source revisions,
dependency identities, definitions, types, source spans, graph nodes,
contracts, target options and optimization mappings. Runtime records
refer to that description. A graph slot such as `%3` is local to a plan.
Matching definitions across builds is a separate operation that can be
ambiguous.

Record the run, invocation, operation or effect attempt, outcome and
relevant causal links. A function call tree is a convenient view. Shared
expressions, asynchronous work and retries need additional edges. One
logical effect can make two physical attempts; two callers can consume
one computed value. Count actual work once. Distinguish host enqueue
time from device execution, and elapsed time from simulated time.

Inspection, tracing, profiling, coverage and replay should agree on these
identities. They have different data needs. A coverage counter can avoid
allocating an event per evaluation. A replay recorder may need the exact
order and result of every external read.

### What to capture

**Proposal.** Choose a policy for the question being asked. These are
independent choices; detailed value inspection need not imply recording
the environment for replay.

| Question | Candidate policy |
|---|---|
| Can I ship without instrumentation? | Compile out probes and runtime sinks. |
| How often does this fail? | Aggregate exact attempts and outcomes over a stated interval. |
| Why was this call slow? | Trace selected calls, effects, allocations, transfers and execution paths. |
| What was in this tensor? | Request a permitted summary, slice or value under a byte and work budget. |
| Can I reproduce this failure? | Record the initial state and required nondeterministic choices before the failure. |

Bound event volume, label cardinality, memory, disk use and retention.
Expose sampling, dropped events and overwritten history. A rolling buffer
can preserve recent context on failure, but cannot recover an earlier
input it discarded. A missing required record invalidates a claim of
complete replay. Diagnostic collection failures should be visible without
replacing the application's original error.

On a GPU, even a single reported minimum may require a reduction and a
synchronization. Make extra scans, copies, barriers and forced
materialization explicit. Compare disabled, aggregate and detailed modes
on small functions, the frozen CPU workloads and resident GPU training
before choosing defaults. Report instrumented and ordinary timings
separately.

**First design choice:** name existing bindings such as `training.loss`
through external selectors. A selector cannot force an unused division
by zero or materialize a fused array. Report unavailable values and make
any separate diagnostic execution explicit. Defer new syntax.

### Privacy, storage and queries

**Proposed defaults.** Collection is off. When enabled, keep observations
local, with raw values withheld
unless permitted. Apply policy before buffering, serialization or export.
Cover derived strings, paths, error messages, shapes, summaries and query
results. A redacted password field is ineffective if an exception includes
the formatted request. Never capture secret material. Require explicit
authorization for remote export, and apply the same restrictions to
agents, generated tests and crash reports.

Start with a portable local artifact and a versioned JSON view. Evaluate
SQLite as an optional index and OpenTelemetry as an export format.
Generated programs should run without a database, collector, account or
network connection.

An ordinary array query over an authorized snapshot could answer which
functions failed most often. This proposed interface counts failed calls;
individual retry attempts belong in a different query.

```tessera
use std.observe (failedCalls)

byFunction(run) ←
  failedCalls(run) → map(call ↦ call.function) → frequencies
```

A release comparison should expose differences in input shapes, targets,
precision, sample populations and fallback rates. Use a trace to select a
workload for a controlled benchmark. A correlation between a plan change
and higher latency is a lead to investigate.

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

### From an incident to a regression test

**Proposed workflow.** Suppose the configuration replacement above failed
on a real machine. Start at the failed write, follow it to its caller and
check which inputs and choices were retained. Report one of three outcomes:

- **Diagnostic only:** identify the failing operation and available context.
- **Partial reconstruction:** explain the reproducible segment and name
  missing inputs, withheld values or unsupported effects.
- **Replayable under a stated model:** reproduce the failure in isolation,
  checking for divergence without touching the live filesystem or network.

For the third case, minimize the recorded inputs, schedule and faults.
Derive the expected outcome from the contract or a reviewer: the old
configuration must survive. Copying the corrupted result from the trace
would preserve the bug. Propose a test for review, with sensitive inputs
removed or replaced by validated fixtures. Show that it fails on the
affected revision and passes on the fix. Keep the original recording and
the minimized test distinguishable.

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
    assert sort (sort xs) = sort xs
```

`⇒` pairs example inputs with expected outputs. Use ordinary iteration
for more involved cases. The [testing proposal](notes/language/systems.md#native-tests)
defines discovery, isolation, generation, shrinking and CI evidence.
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
interpreter. Use the [shared identities](#shared-identities-and-events)
for definitions, expressions, branches and obligations. Keep coverage
instrumentation optional. A sampled production trace can demonstrate a
path was taken; its absence cannot establish that a path went untested.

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
permanent regression cases for review. The native test graph publishes
[human, JSON, HTML and LCOV coverage with line thresholds](GUIDE.md#test-coverage-and-changed-sites).
It reports changed lines against a local Git baseline. Keep project-specific
obligations visible when an interchange format cannot express them.

**Evidence stays separate.** For each claim, identify the tested program,
target, bounds, assumptions, numerical policy and proof boundary. A proof
about reference semantics, successful tests on a GPU and a proof of
equivalence to generated code are three different results. Never merge
them into a confidence score. See [existing verification
boundaries](verification/README.md).

## Explaining a plan

**Proposal.** An explanation should cover the rejected alternative as well
as the selected plan. Show which result needs which input facts, the laws
and assumptions a rewrite uses, and a concrete counterexample when one is
known. For example, ascending and descending rankings can share a count
table. Reversing an ascending ranking also reverses equal-count groups.
`[2,3,5,7]` changes the selected product from 30 to 105.

Keep application promises, implementation evidence and optional optimizer
assumptions separate. An optimizer may suggest a guard or a stronger
precondition, but only an explicit contract edit can narrow the public
domain. An exact mathematical sum ignores order; a checked integer fold
can overflow in one order and succeed in another. Preserve the original
behavior or use a checked fallback. Label modeled costs, established
bounds and measured timings separately, including index construction and
reuse costs. See [rewrites and their assumptions](notes/brainstorm.md#rewrites-that-remember-their-assumptions).

For compiler tests, generate small **well-typed programs** as well as
inputs. Compare the reference and each eligible plan on ordered results,
first failures and effects. Shrink the program and the input together,
retaining the triggering plan and failure. A per-run witness establishes
one case. Symmetry-reduced tests cover a larger domain only if the symmetry
is established for both implementations under the actual numeric policy.

## Tools and sequencing

Keep `tessera fmt` canonical. The CLI and language server should share
resolution, diagnostics and inferred interfaces. A person reading a
hover and an agent querying structured output should see the same facts.
Useful proposed queries include:

```sh
tessera exports stats --json
tessera effects src/main.tes
tessera trace last
tessera explain --run R-1842
tessera test --coverage
tessera coverage --diff main --json
tessera replay failures/config.trace
```

The [seven workload gates](notes/language/programs.md#what-to-build-and-measure)
cover the first milestones, from a checked package and word counter to
simulated recovery and CPU training. Keep those fixtures as regression
tests while expanding the [native target](notes/language/next.md#native-deployment).
The [systems design](notes/language/systems.md) covers the library and
simulator. The [expansion design](notes/language/expansion.md) covers
concurrency, foreign interfaces, compile-time evaluation and documentation.

**Observability design** (`bn-55uc`): the [design review and CPU
proposal](notes/observability/README.md) connect [identity and privacy](notes/observability/semantics.md),
[events and coverage](notes/observability/events.md), [collection and
measurement](notes/observability/collection.md) and [replay](notes/observability/replay.md).
Preserve the distinction between diagnostic capture, exact replay and
[committed recovery records](notes/language/next.md#durable-execution).

Earlier goals provide [regression examples](examples/):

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
