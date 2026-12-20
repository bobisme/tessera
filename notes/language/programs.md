# Seven application reviews

`bn-69oy` applies the proposed rules to seven programs. Code is a design
sketch: helper names stand for application code or future library functions.
The [reference cases](check.py) exercise small expected results in Python.
They neither parse the sketches nor establish compiler conformance.

## 1. A statistics package

Use the [two packages](modules.md) and export `mean` through `stats`.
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
effects with CLI launches under exact read grants.

## 3. A JSON parser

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

## 7. The Shakespeare training driver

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
These two implementation/measurement Bones remain open.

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
