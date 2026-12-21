# Seven application reviews

The inline sketches explain the intended behavior. The
[workload gates](#what-to-build-and-measure) exercise the linked programs
with Tessera. The [Python reference cases](check.py) check small examples
independently.

## 1. A statistics package

The [analysis consumer](../../examples/packages/analysis/src/main.tes)
imports from [stats](../../examples/packages/stats/src/lib.tes). See the
[module rules](modules.md) for how the package exports `mean`.
In a consumer:

```tessera
use stats (mean as μ, variance)

pub describe(xs) : Vec Real n → ⟨center: Real ∥ spread: Real⟩
  spec
    requires n > 0
    ensures result.spread ≥ 0
  ← ⟨center: μ xs ∥ spread: variance xs⟩
```

For `[1,2,3,4,5]` expect `⟨center: 3 ∥ spread: 2⟩`. Resolve both uses
of the mean to the same declaration even though one is aliased. Check
whether the plan shares the reduction without duplicating obligations
or inventing a second measurement. Empty input fails at `describe`, before
an imported call. Deleting `variance`'s body and inserting `← ?` keeps
its public interface, makes the caller conditional and blocks this run.
A consumer using only `mean` still runs. Restore the original body and
compare evidence against the restored snapshot. Synthesis of an arbitrary
floating expression is outside the current search fragment; test automated
hole filling separately on a supported integer selection contract.

## 2. A word-count CLI

```tessera
use std.cli (args)
use std.fs (tryReadText)
use std.io (print)
use std.path (fromNative)
use std.text (lower, words)

type CountError ← Usage | Args(IOError) | Read(IOError) | Write(IOError)

counts(text) ← text → lower → words → frequencies

report(path) : Path → Result Unit CountError ←
  text ← (tryReadText(path) → mapErr(Read))?
  counts(text) → serializeSorted → print → mapErr(Write)

main() : () → Result Unit CountError ←
  argv ← (args() → mapErr(Args))?
  if length argv ≠ 1 then Err(Usage) else report(fromNative(argv[0]))
```

`counts` is pure. `main` needs arguments, an exact file read grant and
stdout. Input `"Β β A"` produces counts of two for `β` and one for `a`.
Invalid text fails before the program prints a table. A denied file must
not be retried through another path. The streaming version reads one
byte at a time, carries incomplete UTF-8 and the unfinished word across
chunks, and reports the original decoding offset. Default Unicode case
mapping agrees with the whole-text policy because whitespace breaks the
casing context. The table and maximum word length have separate bounds.

The [whole-file CLI](../../examples/std-word-count-cli.tes),
[streaming CLI](../../examples/std-word-count-stream.tes), and
[file-to-text CLI](../../examples/std-file-to-text.tes) are executable
examples. Their [regressions](../../tests/file_cli.rs) compare virtual
effects with CLI launches under exact read grants. The streaming CLI uses
[closed error sets](../../GUIDE.md#compose-and-handle-recoverable-errors)
to return both levels of its nested result without remapping the word
limit constructors. Both word-count CLIs build as standalone executables
on x86-64 GNU/Linux. The [native deployment tests](../../tests/native_ordered.rs)
compare the sorted JSON, result and failure diagnostics with the interpreter
under the same grants.

## 3. A JSON parser

Run the [JSON example](../../examples/std-json.tes) and compare it against
the [independent corpus](../../tests/json_conformance.rs).

```tessera
parse(input) ←
  tokens ← tokenize(input)?
  state ← (tokens → tryFold(consumeToken, emptyDocument()))?
  finishDocument(state)
```

Use a stack of frames containing container kind, expected token, pending
key and accumulated children. An array after a comma requires a value;
an initially empty array permits `]`. Check depth before pushing. Keep
byte offsets through Unicode decoding. Test `{"x":[1,true,null]}` through
parse, encode and parse. Reject `[1,]`, a second root, duplicate decoded
keys and invalid scalars. Parsing `9007199254740993` must preserve the
number token even though conversion to binary64 would round. Compare
first errors on malformed prefixes. A tokenizer that eagerly reads all
bytes can change error precedence relative to a streaming parser; prefer
pulling the next token only as demanded. Use a depth-limited explicit
stack so the first implementation does not require recursive functions.

## 4. A persistent key-value store

```tessera
put(path, key, value) ←
  old ← readMap(path)?
  next ← insert(key, value, old)
  replaceDurably(path, encodeMap(next))
```

Assume a single writer, public encodable data and one shared storage error
type. Require a supported durability model; multiple writers need their
own conflict protocol. Initial `x=1`, proposed `x=2`. Inject a failed
temporary write, then restart: report failure and read `1`. Inject a
directory-sync failure after rename: report uncertain durability and
recover a complete allowed version. After acknowledgment require `2`.
Truncate the destination before writing as a deliberately broken variant:
[F17](../observability/replay.md) should distinguish it. Test cleanup failure
as secondary evidence. Do not put production keys or values into fixtures.

[The Tessera store](../../examples/persistent-store.tes) implements this
with a bounded JSON object of string values. Its embedded `files/2`
scenarios exercise the real entry. The F17 `files/1` recording and
reviewed synthetic regression preserve the truncation counterexample;
the store's separate acknowledgment check rejects a successful no-op.

## 5. A concurrent HTTP service

```tessera
handle(request) ←
  match parseBounded(request.body)
    Err(_) → badRequest()
    Ok(document) → summarize(document) → okResponse
```

Keep `handle` pure; the transport owns timeouts, queueing, connection
lifetimes and writes. Serve a bounded, single-request-per-connection
subset through a maintained HTTP adapter. No raw protocol implementation
is assumed. Four workers and 16 queued requests give 20 admitted requests
at saturation. Request 21 waits outside that queue. A malformed document
returns 400; a valid one returns 200. Enforce byte limits before buffering.
Timeout races must produce at most one committed response; after a partial
write close the connection instead of sending a second status. On shutdown
join workers and release buffers. Distinguish queue latency from handler
time and omit bodies from traces.

The [Tessera example](../../examples/packages/http-service/src/service.tes)
exposes the pure handler and the admission and response event loop.
See [the simulated workload](../../GUIDE.md#run-the-bounded-http-service-workload)
for reproducing the saturation and timing checks.

## 6. A simulated replicated register

```tessera
merge(local, incoming) ←
  if incoming.version > local.version then incoming else local
```

Use one writer assigning increasing versions and unique contents per
version. Reject conflicting equal versions at protocol validation. A and
B receive version 2 while C is isolated at 1. A delayed 1 at B cannot
overwrite 2. After healing, retry 2 to C and deliver a duplicate. Require
`[2,2,2]` after all scheduled deliveries and monotonic versions throughout.
Omit retry in the broken implementation: `[2,2,1]` is a counterexample
under the delivery assumption. Keep this as an eventual convergence test;
it establishes neither consensus nor linearizable reads.

Vary order of duplicates and stale deliveries, preserving send dependencies.
Record the schedule, partition and seed. Reduce the case and check that the
same convergence assertion fails. If the model permits indefinite loss,
report the unmet fairness assumption instead of claiming a protocol bug.

Run the [replicated register example](../../examples/replicated-register.tes)
against `network/1` and the virtual scheduler with
`cargo test --offline --test replicated_register`. The
[input fixtures](../../tests/fixtures/simulation/replicated-register.json)
store seeds and delivery delays. The Rust driver partitions C, heals at tick 1,
scripts the retry and faults, and records and replays the scheduler transcript.
The Tessera entry consumes the admitted deliveries in order and checks the
monotone-version postcondition on each merge. To replay admitted deliveries
directly, pass `[initial, latest, deliveries, deliveryOpportunity]` as JSON
to `tessera run examples/replicated-register.tes INPUT`. Each register has
`version` and `value`; each delivery has `replica` (0 for A, 1 for B, 2 for C)
and `incoming` (a register).
For standalone replay, `tessera build examples/replicated-register.tes -o
target/register` compiles the delivery fold and scalar postcondition together.
Pass the same JSON to the binary on stdin. The native deployment gate
compares successful convergence, unmet delivery assumptions, and checked
failures with the interpreter. The Rust driver still supplies the simulation.

The convergence check is at the drained tick-8 boundary and assumes the
healed link can deliver a retry within that bound. With that opportunity,
omitting the send is a `ConvergenceViolation` even when there are no pending
packets. The regression runs the original and each reduction candidate with
a fresh scheduler and world. The minimizer removes the stale copies, then
reruns the reduced schedule and checks it against the frozen `[2,2,1]`
fixture. Local minimality covers removal of stale copies and preserves
the entry, convergence obligation, failure class and tick-8 boundary.
When every retry copy is scripted to be lost, the same versions yield
`DeliveryAssumptionUnmet`; the bounded run supplies no eventual-delivery
guarantee, and the minimizer refuses the original.

## 7. The Shakespeare training driver

The [Tessera entry](../../examples/shakespeare.tes) and
[CPU driver](../../examples/shakespeare_train/main.rs) exercise grouped
gradients, validation, generation and checkpoint resume.

Match the responsibilities of [batched.py](../../examples/batched.py)
and [batched.tes](../../examples/batched.tes) before replacing the driver:

```tessera
step(state, absoluteStep) ←
  batch ← windowsAt(state.data, state.key, absoluteStep)
  gradients ← grad(loss(state.weights, batch), state.weights)
  adamw(state, gradients)

main() ←
  options ← parseOptions()?
  corpus ← loadVerifiedCorpus(options)?
  initial ← initializeOrRestore(options, corpus)?
  trained ← stepRange(options, initial) → fold(step, initial)
  saveAndGenerate(options, trained)
```

The fallible application helpers share a declared driver error. Keep I/O
outside `step`; split a long fold at validation or checkpoint boundaries.
Use an explicitly provisioned corpus for offline runs. Verify the pinned
edition, decode UTF-8, split at `floor(9n/10)` runes and sort the training
alphabet by scalar. Reject an unseen validation rune or invalid prompt.
For each of four rows choose a start in `[0,trainLength−64)`, read 65
tokens and form two shifted vectors of length 64. Positions restart at
zero per row. Never let one row attend to another.

Use two blocks, four heads per block, width 256, head width 32 and feed
forward width 768. For vocabulary size `v`, the 39 trainable tensors
contain `2×v×256 + 64×256 + 2×(4×4×256×32 + 2×256×768)`
parameters. At `v=65` that is 1,098,240. Compare ordered gradients to
the flat adapter, keeping token, label and position inputs out of the
parameter group. A failed update must preserve weights, moments and step.

For validation use complete nonoverlapping blocks of 256 next-token
predictions, reject zero blocks, divide total loss by prediction count
and exponentiate for perplexity. Save snapshot, next step, vocabulary,
corpus identity, generator and sampling versions, numerical policy,
shape and optimizer settings. Reject incompatible restores. Use a separate
generation key and bounded context. Compare resumed and uninterrupted
runs under the same build and deterministic policy; compare against Python
using imported weights and windows, not an assumed identical seed mapping.
CPU coverage must remain available without any GPU dependency.

## What to build and measure

Run the [seven-workload gate](../../tests/workload_gates.py) from the
repository root. It needs Python 3.11+, Rust, Git, Neovim and Lean 4.36.0
on `PATH`, cached Cargo dependencies and a Linux host for the confined
directory provider. The network tests use memory transports and loopback.

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
python3 -B tests/workload_gates.py > target/workloads.json
```

If Lean is installed through mise, prefix the Python command with
`mise x lean@4.36.0 --`. Use `--gpu` to request the NVIDIA backend
differential. The default run needs no GPU. Device execution is reported
separately from GPU lowering, with `unrun` and `hardware unavailable`
distinct from a passing test.

| Workload | What the gate runs |
|---|---|
| Statistics | Locked packages, module edits, a cross-package Lean selection proof and invalidation of stale evidence |
| Word count | Whole-file and streaming CLIs, malformed Unicode, bounded reads and report round trips |
| JSON | Tessera traversal, independent decoder comparisons and malformed input offsets |
| Store | Restricted directory access, crash and recovery boundaries, replay, minimization and reviewed regression proposals |
| HTTP | A simulated four-worker queue and a single worker bound to an in-memory HTTP transport |
| Register | Partition, delivery, retry, causal replay, reduction and the permanent-loss control |
| Training | Grouped gradients, rollback, validation and CPU checkpoint resume on test data |

The JSON report identifies the binary, source dependencies, input, tool
and policy. The unbound interpreter probes for effectful entries must fail
on the stated line for the expected missing provider. Their provider-backed
regressions run separately. The statistics and register CPU builds are
required. On x86-64 Linux with glibc, both word counters and the store must
also build.
Other native builds may explicitly report `unsupported`. A changed rejection,
internal error, missing proof, failed editor check or failed suite exits
nonzero. Inspect `failed_gates` and `checks` for the corresponding command
and diagnostic. Test totals include nested Rust harness summaries.

On Linux at `487c2b0`, all seven workloads passed with Lean 4.36.0.
The 77 tool results across eight application entries (two for word count)
and three controls included 41 acceptances, 19 expected rejections and
17 unsupported targets. The selection proof and stale-proof regression
both passed. GPU execution was unrun.

The smallest useful chain is a library and consumer, a checked text CLI,
then a fault-tested file replacement. Each adds one boundary: imports,
host access, then recovery. Keep the larger four workloads as constraints
without requiring their full runtime in the first release.

| Gate | Required evidence before expanding |
|---|---|
| Modules and source | Two packages, moved working directory, alias collision, changed dependency, locked offline Git build, one hole edit and all 17 `.spec` fixtures migrated. |
| Functions and values | Same projection locally and imported; reject incorrect rank and conflicting axes. Compare expanded decoder interfaces, failures and gradients. |
| Execution | Scalar lazy branch, checked failures, stream cancellation, retained view and budget failure. Compare results with and without optimization. |
| Host and tests | Word count and replacement under restricted and virtual providers. Replay the same failed write, prove no host mutation, minimize and rerun the regression. |
| Expansion | Bounded HTTP shutdown, fair replica schedules, foreign descriptor checks, edition change and a verified resume path. |

For `bn-39oa` use a matrix keyed by fixture, source snapshot, tool,
target and policy. Columns: parse/type, interpreter, plan, check, native
CPU, optional GPU and editor. Record `accepted`, `rejected` with diagnostic
class, `unsupported`, `hardware unavailable`, `internal error` or `unrun`.
An expected rejection counts only when the location and reason match.
Keep unsupported proof fragments distinct from failed runtime tests.
See the [executable capability baseline](capability-matrix.md) for the
fixture manifest, report command and measured tool differences.

For `bn-2903` record edits, commands, files touched, error-to-origin hops,
repeated annotations and external scripts. Use the same starting snapshots
for a statistics edit, cross-package error and decoder projection change.
Compare the first diagnostic, navigation to both conflicting arguments,
repair and rerun. Publish actual observations separately from targets.
See the [authoring baseline](../../performance/authoring/README.md) for the
scripted workflows, participant protocol and available trials.

### Conflicts resolved by the examples

* A data-last pipeline works for `apply(square)` and `mapErr(Read)`.
  A data-first projection needs a wrapper. Keep one rule.
* An `Err` is an ordinary return. Durability contracts must distinguish
  pre-commit failure from uncertain commit; a blanket rollback promise
  would be false.
* A byte stream and a Unicode token sequence have different offsets.
  Preserve both only where requested and permitted.
* Shared storage cannot define parameter identity. A tied weight and two
  equal-valued weights require different optimizer states.
* A deterministic schedule and deterministic arithmetic are independent.
  Record the numerical policy with a replay, including any approximation.

Before freezing syntax, prototype diagnostics for implicit application
and nested variants. Before promising reproducibility, pin Unicode and
random distribution versions. Before shipping capabilities, validate
platform containment, durability and interruption behavior. Before
freezing an ABI, test layouts on supported targets. All require
implementation evidence beyond these examples.
