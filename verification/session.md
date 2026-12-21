# Spike 29: persistent Tessera sessions

```sh
cargo build --release
python examples/session.py
```

The [example client](../examples/session.py) synthesizes a certified frequency report, asks the optimizer to reduce ranking workspace, then promotes and executes a proven equivalent. It keeps one process open for the entire exchange.

## Transport

Run `target/release/tessera serve` for an agent, or configure an editor's language server command as `target/release/tessera lsp` with an absolute executable path and a `*.tes` file selector. Both read JSON-RPC 2.0 on stdin and write only framed protocol messages to stdout. Each process owns its own session. `serve` accepts requests immediately and supports JSON-RPC batches. `lsp` requires `initialize` first. Both process one request at a time, with no preemptive cancellation.

Frame each UTF-8 JSON body as `Content-Length: N\r\n\r\n` followed by exactly N **bytes**. The input limit is 4 MiB per frame and 8 KiB for headers. Malformed framing ends the stream. Invalid JSON in a valid frame returns `-32700` and leaves the next frame readable. Use named parameters and a request `id` to receive a reply. Close stdin to end an agent session, or request `shutdown` and send the `exit` notification.

For example, the first request body can be:

```json
{"jsonrpc":"2.0","id":1,"method":"tessera/open","params":{"text":"f(x) ← x → sort → take 3","certify":"graph"}}
```

Use the returned `result.revision` in subsequent requests:

```json
{"jsonrpc":"2.0","id":2,"method":"tessera/run","params":{"revision":1,"input":[9,2,1,4]}}
```

The result contains `fields` as ordered `[name,value]` pairs. Integers, real numbers, vectors and ordered frequency rows use JSON numbers and arrays. Use a client that preserves 64-bit integers. `inspect:true` uses the reference interpreter and adds display strings for each trace slot.

### Authorized trace queries

A trusted local host may launch `tessera serve --observe` for an authorized
agent. The switch permits disclosure of the uploaded trace metadata to the
session, including which operations ran and their outcomes. The host must
establish that the full metadata projection is public and that the
requester and destination are authorized. Ordinary `serve` and `lsp`
deny the query.

Send `tessera/queryTrace` with `params.snapshot` containing the local JSON
artifact as a string, and optional Boolean `params.salvage`. The server never
opens an artifact or source path for this request. The response is the same
versioned JSON view as `tessera trace query`. It has no source links, values
or timings. The 4 MiB RPC request-frame limit applies to the complete JSON
request, including escaping; use the local CLI for larger snapshots.
Checking a partial artifact requires `salvage: true`. A structurally valid
response can still be incomplete; check `summary.complete` before
interpreting counts.

On an execution failure, `error.data` contains `class` and `message`, plus
`operation`, `target`, `counts`, `declaration`, and `call` where available. Use `class`
for dispatch: `arithmetic`, `bounds`, `precondition`, `postcondition`,
`predicate_evaluation` or `unsupported_target`. A false clause and a clause
whose formula cannot be evaluated have different classes. `resource_limit`
also applies to the revision limit (`-32004`), with `observed`, `permitted`,
and `unit` in `counts`. Source spans refer to the revision text: a one-based
`line` and zero-based half-open UTF-8 byte columns (`start`, `end`).

## Semantic methods

All methods have the `tessera/` prefix. `revision` refers to an immutable program. For an open editor buffer, most revision methods accept `uri` and optionally the expected `version`. Package-aware LSP requests such as `preview` resolve imports using the offline module loader. Programs use the standard `tessera::parse` graph, including the certified pair-distance expression. General indexed and composite report commands remain separate CLI operations.

`serve` can also open standalone tensor source as a revision for CPU execution.
Tensor revisions support `open`, `edit`, `run`, `release` and `close`.
Certification and plan comparison require a list-model graph.

| Method | Parameters | Result or effect |
| --- | --- | --- |
| `open` | `text` | Parse a root revision and set its initial head. |
| `edit` | `revision`, either `text` or `changes` | Create a child; `changes` uses LSP content changes in order. |
| `spec` | `spec` (contract text) | Completeness verdict, with witnesses when available. |
| `determine` | `spec` (standalone `.tes` source), `selection`, optional `only`, optional `input` | Structured domain, existence, selected determination and implementation claims. |
| `refine` | `spec`, optional `examples` | Read-only comparison of executable promise additions. See [the example loop](#spike-32-refine-a-specification-by-example). |
| `program` | `spec` to start; `job`, `turn` and `action` to resume | [Resolve intent, certify and optimize](#spike-33-resumable-programming) in a new revision family. |
| `synthesize` | `spec`, optional `revision`, `strategy` | Return a new root or child with generated `text` and candidate count. Strategies: `joint` (default), `local`, `enumerate`. |
| `primitives` | optional `name` | Edition and schema version with the same `primitives` entries as `tessera primitives --json`. Accepts a name or glyph without opening a revision. |
| `inspectGraph` | `revision` | Source, signature, reference and optimized nodes, output slots, analysis, plan, `primitivePlan` (as in `plan --primitives`) and certification state. |
| `view` | `revision`, optional `view` (`graph`, `pipeline`, `glyph`) | Read-only, source-linked view of the typed integer graph, with sharing and checked requirements. |
| `viewDelta` | `revision` or `uri` with `version`; optional `view`, `base`, `budget` | Reuse the previous typed view and dictionary. See [incremental views](#incremental-views). |
| `prepareViewEdit` | `revision`, `snapshot`, `operation`, `value`, optional `inputs`, `selection` | Review a single operation parameter edit against an exact snapshot. |
| `applyViewEdit` | `revision`, `review` | Apply that review once to its original base, creating an unchecked child. |
| `run` | `revision`, `input`, optional `inspect`, optional `target` (`cpu`), optional tensor `dims` (e.g. `"m=2,n=3"`) | Execute with runtime checks. Tensor inputs are flat row-major arrays of numbers in parameter order; tensor fields are nested in logical axis order. |
| `preview` | `uri`, `version`, `input`, optional `snapshot`, optional `mode` | LSP only. Execute the current pure integer graph with the supplied input and report value reuse. |
| `suggest` | `revision` | Inferred promises, possible requirements and remaining conditions. |
| `check` | `revision` | Analysis and eligible local Lean claims. Reuse and change counts compare successive `check` requests in this process. |
| `certify` | `revision`, `scope` | Check a concrete theorem or return evidence already earned for this revision. |
| `explainInvalidation` | `revision`, `against` (another revision) | Added, retained and removed eligible claims plus any required contract review. Eligibility alone does not establish a proof. |
| `findCounterexample` | `revision` | Bounded failure search. `found:true` includes `input` and structured `failure`; `found:null` means inconclusive. |
| `comparePlans` | `revision`, `against`, optional `input` | Ranking costs and bounded behavior comparison: `agree`, `different`, `review` or `inconclusive`. Supply an admitted input when built-in samples are too short. |
| `equivalent` | `revision`, `against`, optional `export:true` | Prove equality of the optimized graph bodies under matching contracts, or return `inconclusive`. |
| `optimize` | `revision`, optional `objective`, `input`, `maxCandidates`, `budgetMs`, `preserve` | Search for a cheaper equivalent child. Leaves the head unchanged. |
| `promote` | `revision`, `expectedHead`, optional `preserve:"equivalent"` | Move this family's head if the old head still matches and the checks below pass. |
| `release` | `revision` | Drop a non-head snapshot. Children remain usable; parent IDs can refer to released snapshots. |
| `close` | `revision` | Drop the entire revision family. Editor families use `didClose`. |

On a checked failure, `run` returns error `-32000` with the structured
failure in `error.data`. It uses the same class, operation, counts and
source-span fields as [CPU CLI failures](../GUIDE.md). Source supplied as
RPC text has line and byte columns but no file path.

### Preview the current buffer

Open the entry with `textDocument/didOpen`, then request a preview explicitly.
Opening a buffer or changing a dependency does not execute the program.

```json
{"jsonrpc":"2.0","id":3,"method":"tessera/preview","params":{"uri":"file:///work/app.tes","version":1,"input":[3,2,1]}}
```

`document` identifies the entry buffer; `snapshot` covers its exact source and
resolved source closure. Pass that snapshot back to require the same closure,
even when the entry's `version` has not changed. A mismatched version or
snapshot returns `-32801`. The loader uses open dependency buffers in place
of their disk contents and also reads unopened dependencies afresh. Missing or
invalid source returns an RPC error. A checked execution failure is instead an
`outcome.failure` with the first `run` failure's structured data, mapped to
current source locations. Success is `outcome.fields` in declared field order.

`mode:"incremental"` (default) retains the latest successful evaluation for
one entry per server, up to `retainedLimitBytes` (4 MiB). A later request
reuses a slot only for the same input vector, operation, optimized choice and
unchanged operand slots. Source edits still go through resolution, linking and
parsing. Admission and postconditions execute on every request. A changed
input vector recomputes all results; this does not implement per-cell deltas.
Closing the entry drops its cache. Unsupported operation kinds within the
graph use ordinary full evaluation. Host effects and the typed/composite
frontends are outside the preview interface.

`mode:"full"` executes the same optimized checked graph from scratch without
consulting or populating the cache. `reuse` reports reused and invalidated
previous slots and estimated retained heap bytes. Slots not reached before a
failure also count as invalidated when their cached values are discarded.
The estimate includes input and intermediate payload capacities and cache
tables, excluding allocator overhead, the compiled graph and transient memory.
`timing.setupNs` covers request validation, resolution, linking and parsing;
`timing.runNs` covers execution, invalidation, retention and field encoding.
See the [public edit replay](../performance/previews/README.md) for a measured
comparison against full recomputation.

### Source-linked views

```json
{"jsonrpc":"2.0","id":3,"method":"tessera/view","params":{"revision":1,"view":"glyph"}}
```

Use `graph` (the default) for typed producer/consumer edges, `pipeline` for
left-to-right stages or `glyph` for right-to-left operators where supported.
All three show the same ordered slots and reuse the same slot IDs, including
`%0` for the input. The rows are annotated displays; the authored source
remains the program. The glyph view keeps a readable expression for operations
without a supported compact form.

`version:1` identifies the view schema. `revision` identifies the source
snapshot; requests using `uri` also return `document: {uri,version}`.
`dictionary` uses the reference-mode
[source and graph dictionary](../notes/observability/semantics.md).
`bindings` and `uses` are indexed by slot; uses count operation operands
and output leaves. `outputs` contains ordered `[name,slot]` leaves.
Each display row has `text` and a nullable `origin` site ID. Operation rows
also carry an `operation` ID for editing. Look up the
origin in `dictionary.sources.sites`: lines are zero-based and any `bytes`
range is half-open and absolute within the exact UTF-8 snapshot. The
dictionary's call rows also identify repeated calls sharing an expansion.
Generated equation reports have no reliable operation origins.

`take_requirements` includes the strict length check for each `take` reached
by static inference. `distinct_input_path` traces the required cardinality
through a ranking and its frequency table back to `%0` when it equals the
number of distinct input keys. `runtime_check` means the check is not
established at that point; `established_on_reach` can rely on a declared
requirement or on an earlier successful check. Neither removes a runtime
check. Unconfirmed output promises are reported without running samples.
Opening and dismissing views requires no inputs, proof worker, new revisions
or edits. Views support standalone integer graphs and pure, self-contained
module buffers, including supported unary vector holes reached by an
implemented entry. Hole rows name the resolved declaration and the view
omits inferred checks when there are reachable holes. Imports, package
resolution and composite programs are outside this interface.

### Incremental views

For a persistent `serve` or `lsp` connection, start with a full result:

```json
{"jsonrpc":"2.0","id":4,"method":"tessera/viewDelta","params":{"revision":1,"view":"graph"}}
```

Save both fields of the result: `handle` and `full`. The latter is
exactly the `view` result. Pass the handle back as `base` to switch
notation or refresh after an edit:

```json
{"jsonrpc":"2.0","id":5,"method":"tessera/viewDelta","params":{"revision":1,"view":"glyph","base":"<handle>","budget":4096}}
```

The server retains one successful result per connection. A response with
`full` replaces your entire local copy. Otherwise check that `base` matches
your saved handle, apply `patch` (RFC 6902 `replace` operations with JSON
Pointer paths) to the saved view, and store the new `handle`. An unchanged
view has an empty patch. Changing notation reuses the dictionary. Source
edits may update origins, checks and slot IDs as well as rows. Apply the
entire patch before using any ID. The server regenerates changed views
and sends a full refresh if the patch would be larger or exceed 4096
operations. `handle` identifies the rendered result; use its `snapshot`
field for `prepareViewEdit`.

Use the same live revision or its direct child, or the same open document
with its current version. A stale base (`-32003`) requires a request
without `base`. An outdated document version (`-32801`) needs a refresh
from the editor. `budget` bounds the compact JSON result in bytes, excluding
the RPC envelope, from 1 to 4194304 (default). Oversized results and bad
parameters return `-32602` without advancing the cache. Plain `view`
requests leave this cache alone.

### Review a view edit

Copy `snapshot` and the operation row's `operation` from `tessera/view`.
For example, to edit operation 3 in a revision:

```json
{"jsonrpc":"2.0","id":4,"method":"tessera/prepareViewEdit","params":{"revision":1,"snapshot":"<view snapshot>","operation":3,"value":4,"inputs":[[2,3,5,7]]}}
```

Use an unsigned count for `take` / `↑`, or `"asc"` / `"desc"` for
`keysByCount` / `⍏` / `⍖`. Tessera replaces just the authored parameter,
preserving the rest of the source byte for byte. It rejects stale snapshots
(`-32003`), synthetic or imprecise origins, and locations with multiple graph
expansions. A module edit must target its entry body without changing another
public definition through that entry. Use the source editor for broader edits.

Preparation reparses both versions and checks that the intended operation is
the only graph change, including bindings, contracts, the public result
layout and sharing across calls and aliases. The `patch` gives the byte range
and the exact text before and after. For an executable graph, `comparison`
reports bounded reference executions on admitted inputs from the supplied
samples and a built-in bank, including signed integer extremes. It reports
the first ordered result difference and the first change in the failing
operation or contract site, failure class, or checked counts. A null witness
means none was found; `tested` and `jointSuccesses` show how much was compared.
This evidence is not a proof of equivalence.

For a reachable hole, preparation compares hypothetical completions of a
single scalar `Int` result named by `selection` (default `"result"`). It
uses the supplied `inputs` or `[2,3,5,7]` if admitted and reports the limits of
the completion search. This analysis does not execute a hole or provide a
runtime first-failure comparison. Reviews support up to 512 graph nodes and
up to eight supplied inputs of at most 64 integers.

After reviewing the patch and evidence, submit its `review` ID to
`tessera/applyViewEdit` with the original `revision`. A session retains only
its most recent successful preparation. Applying it creates a child of
the exact reviewed base without moving the head or certifying the child.
An immutable revision remains a valid branch base while retained; a review
cannot be moved to a newer revision. For an editor, use `uri` and `version`
in both requests instead of `revision`. If that buffer version is still
current, apply returns a versioned `edit` for the client to apply. A stale
buffer version returns `-32801`. Neither request writes files.

The [matched authoring harness](../performance/authoring/README.md#matched-source-and-view-tasks)
replays both edits through source, pipeline, glyph and graph. It records
the requests, replies and context costs for each path.

### Selected determination

`tessera/determine` accepts a field such as `"result.rare"` or a checked
vector reduction such as `"product result.rare"`. Supply `input` as an
integer array to ask about a single admitted input. The result uses the
same schema as [`spec --json --select`](../GUIDE.md#does-a-contract-determine-the-answer),
including complete paired results for a refutation and the scope of the
evidence. The query does not create, certify or promote a revision.

An LSP client can instead supply `textDocument: {"uri": ..., "version": ...}`
and a UTF-16 `range` in one open definition's source. The version is optional.
The server uses the selected source text as the expression, or the explicit
`selection` parameter if supplied. It uses the current buffer, including
unsaved edits and holes. The `input` option has the same meaning as in a
standalone request.

### Evidence and promotion

`open`, `edit` and `synthesize` accept `certify:"graph"`, `certify:"selection"` or `certify:"report"`. Omit this option for an unchecked revision. Requesting certification makes publication atomic: parse or proof failure creates no revision. `graph` proves reference/optimized equivalence, including failure, within the list model. `selection` additionally proves successful execution and every supported entry promise for admitted inputs. `report` checks ordered scalar values and arithmetic failure against the declared formulas. `check` remains separate for ordinary reusable claims.

Each edit reparses the source. Identical nodes in corresponding slots share immutable storage when their dependencies also match. `sharedNodes` counts these nodes. Contracts, eligibility and concrete graph evidence are evaluated for each new revision. A repeated certificate request on the same revision reports `reused:true`. The concrete checker starts a private Lean worker lazily. The separate `check` path uses the ordinary receipt cache. There is a limit of 1,024 live revisions; release unused branches or close families.

Promotion requires graph certification, successful contract preservation against the current head, no impossible analysis or unresolved promises, and matching contract certification for contracted candidates or previously contract-certified heads. Changing the input domain or dropping a guarantee can therefore require review even when the candidate is independently certified. Promotion changes an in-memory pointer only. Use a new root for a deliberately incompatible contract.

### Spike 30: require equivalent behavior

```json
{"jsonrpc":"2.0","id":3,"method":"tessera/equivalent","params":{"revision":2,"against":1,"export":true}}
```

You can compare any two live revisions, including independently opened programs. `status:"equivalent"` reports the revision IDs, model, checker and axiom dependencies. `export:true` includes the Lean source in `certificate`; replay with `StableTop.olean` on `LEAN_PATH`. An inconclusive result carries a reason. To look for a concrete difference, try `comparePlans` with an admitted input.

```json
{"jsonrpc":"2.0","id":4,"method":"tessera/promote","params":{"revision":2,"expectedHead":1,"preserve":"equivalent"}}
```

This option adds a proof against the **current head** to the existing promotion checks. The service retains only the most recent successful comparison per candidate, keyed by the exact reference revision. If needed it checks the pair during promotion. An inconclusive comparison blocks promotion with `-32010`. Omitting `preserve` retains the original contract-based policy. Neither operation edits files or editor buffers.

For the scope, failure semantics, limits and measurements see [the equivalence checker](README.md#spike-30-equivalence-between-revisions).

### Spike 31: search for a verified improvement

```json
{"jsonrpc":"2.0","id":5,"method":"tessera/optimize","params":{"revision":1,"objective":"workspace","preserve":"equivalent","maxCandidates":8,"budgetMs":100}}
```

Use `open` or `synthesize` to create the starting revision. The optimizer always requires equivalence. Choose an objective:

- `workspace` (default): minimize the number of full rankings, then bounded rank entries, then total nodes. This is a static cost estimate for the executable plan. Omit `input`.
- `runtime`: provide one integer `input` that runs successfully. Tessera measures the reference revision and candidates with the optimized interpreter. After one warmup it rotates their order over nine timed rounds, including runtime contract checks and excluding input copying and JSON encoding. A candidate must reduce median time by more than 5%. Results depend on the sample and machine load. An execution error aborts the timing request.

`maxCandidates` defaults to 8 and accepts 0–32. `budgetMs` defaults to 5,000 and accepts 0–60,000. Zero disables search. The time budget is soft: checked between timing runs and before each candidate's proof attempt. Proposal generation, a running evaluation, or a proof including cold Lean startup can finish after the deadline.

`status:"improved"` returns the winning child `revision`, its parent `against`, generated `text`, `before` and `after` costs, `certificateScope` and `equivalence` evidence. `trials` lists costs, merged node counts and projections as `[producerSlot,quota]` in each proposal's starting graph. `proofAttempts` counts pair checks. `unchanged` covers no alternatives, no measured or estimated improvement, and exhausted budgets. `inconclusive` covers unsupported graphs and unconfirmed improvements. Both retain the original revision. Worker errors also leave the session head unchanged.

Use `tessera/equivalent` with `export:true` on the returned pair to obtain the portable proof. To accept it, pass the child and the expected head to `promote` with `preserve:"equivalent"`. See [search scope and trials](README.md#spike-31-verified-optimization-search).

Semantic errors include `-32000` for program errors or contract review, `-32001` for unknown or invalid snapshots, `-32003` for a stale head, `-32004` for the revision limit and `-32010` for unconfirmed proofs. Invalid parameters use `-32602`. A stale editor version returns `-32801`.

### Spike 32: refine a specification by example

Run `python examples/refine.py` after `cargo build --release`. The [interactive client](../examples/refine.py) begins with a length requirement and a two-element output, leaving both membership and order open.

```json
{"jsonrpc":"2.0","id":6,"method":"tessera/refine","params":{"spec":"requires input length ≥ 2\nensures result length = 2"}}
```

The service returns `status:"question"`. For `[0,1,2]`, the four synthesized programs produce `[0,1]`, `[1,0]`, `[1,2]` and `[2,1]`. To indicate the third result, repeat the original header and supply the observation:

```json
{"jsonrpc":"2.0","id":7,"method":"tessera/refine","params":{"spec":"requires input length ≥ 2\nensures result length = 2","examples":[{"input":[0,1,2],"output":[1,2]}]}}
```

One candidate remains. Its `additions` are `ensures result largest-of input` and `ensures result nondecreasing`. Review the proposed `spec` before submitting it to `tessera/synthesize` with `certify:"selection"`. `selectionEligible` reports whether Tessera can encode that proof request. Only successful certification establishes the theorem.

Every response includes `original` (the unmodified specification verdict), `generated` (alternative count before filtering), `tested` (admitted inputs tried for the next question), `options` and a nullable `question`. The `options` indices in each answer refer only to this response. Each candidate shows its complete header, additions, executable source and uniqueness rule. Send all observations on each call. Refinement has no session side effects and never starts Lean.

| Status | Meaning |
| --- | --- |
| `question` | The displayed input separates at least two remaining implementations. |
| `candidate` | One generated interpretation remains. Other possibilities outside the search may exist. |
| `noMatch` | Valid observations eliminated every generated implementation. For example, `[0,2]` is allowed by the original header above. |
| `inconclusive` | No supported executable completion or no separating input within the search. |
| `complete`, `noOutput` | The original header already has a general uniqueness rule or a witnessed impossibility. |

The `spec` field accepts `.tes` source with a single untyped contracted hole, or normalized clauses as returned by the service. Use the CLI for typed synthesis. Refinement requires a single vector named `result`. Supply at most 64 observations with at most 1,024 integers per input or output. The service rejects conflicting observations, inputs outside the declared domain and outputs violating original promises. See [search limits and validation](README.md#spike-32-executable-specification-refinement).

### Spike 33: resumable programming

```sh
cargo build --release
python examples/program.py
```

The [demo](../examples/program.py) asks about one field of [an incomplete report](../examples/specs/shortlist.tes). Choose `[1,2,3]` for the example input to request the most frequent keys. Approving the additions allows Tessera to compute the shortlist from the larger ranking. The other choice requests the least frequent keys, so the two fields need different rankings.

Use `tessera/program` for every step. Here is a smaller single-output exchange; each line is the body of a separate framed request. Read the `job` and `turn` from each reply.

```json
{"jsonrpc":"2.0","id":1,"method":"tessera/program","params":{"spec":"requires input length ≥ 2\nensures result length = 2","export":true}}
{"jsonrpc":"2.0","id":2,"method":"tessera/program","params":{"job":1,"turn":1,"action":"answer","output":[1,2]}}
{"jsonrpc":"2.0","id":3,"method":"tessera/program","params":{"job":1,"turn":2,"action":"approve"}}
```

| Response status | Client action |
| --- | --- |
| `question` | Review `field`, `input` and `answers`. Send `action:"answer"` with the intended `output` array. You may give a different valid output. |
| `approval` | Review `additions` and the complete `spec`. Send `action:"approve"` to accept those exact clauses. A complete starting header skips approval. |
| `paused` | The call reached a checkpoint. Send `action:"continue"` to run the `next` stage. |
| `blocked` | No program was published. Review `reason` and start again with a revised header. |
| `done` | Use `revision` with `run`, `inspectGraph` or `close`. The result includes executable `text`, final `spec`, `baseline`, `head`, `evidence` and `optimization`. |
| `cancelled` | The private job was discarded. |

Send `action:"cancel"` instead of any pending decision to stop. A stale `turn` returns `-32021`; unknown and finished jobs return `-32020`. A request error leaves the previous checkpoint intact. A successful turn consumes its predecessor. Jobs are private to one server process; restarting it discards all jobs and revisions.

**Options at start.** `objective` defaults to `workspace`; `runtime` requires a successful `input` of at most 65,536 integers. `maxCandidates` limits optimizer alternatives (default 8, maximum 32); zero retains the certified baseline. `export:true` returns `certificate` and, when an improvement wins, `equivalenceCertificate`. Save them as separate Lean modules with `StableTop` on the import path. These options and the original specification are fixed for the job. Headers are limited to 16 KiB and 32 fields; up to 32 unfinished jobs can coexist.

**Per-call budgets.** `maxSteps` (1–128, default 64) counts field evaluations, synthesis, baseline certification and optimization as separate steps. For example, `maxSteps:1` gives control back after each step. `budgetMs` (0–60,000, default 5,000) is a soft deadline checked between steps. Zero pauses before computation. Running steps, including Lean startup, may overrun. The optimizer receives the remaining time and can retain the baseline if it exhausts that allowance. No extra time is charged for waiting on a decision.

The final step creates a fresh revision family. It promotes an improvement only after proving equivalence to the certified baseline and checking the winner's own selection or report theorem. Other families, open documents and source files stay unchanged. See [validation and limits](README.md#spike-33-resumable-programming).

### Order statistics

Submit [the median header](../examples/specs/median.tes) to `tessera/program`. For input `[0,1]`, reply with `output:[0]` or `output:[1]`. The example protocol wraps a scalar in a singleton array. Review the additional strict bound before approving. The final `run` response contains a scalar, for example `fields:[["result",4]]`.

`refine` exposes `quantileEligible` on alternatives. Use `certify:"quantile"` on `open`, `edit` or `synthesize`, or `scope:"quantile"` on `certify`. `inspectGraph` reports `quantileCertified`. [Example client](../examples/median.py) · [Supported properties](../GUIDE.md#synthesize-an-order-statistic)

### Scalar reports

```json
{"jsonrpc":"2.0","id":1,"method":"tessera/program","params":{"spec":"requires input nonempty\nensures total sum-of input\nensures average mean-of input\nensures spread population-variance-of input","export":true}}
```

Each [scalar field](../GUIDE.md#generate-a-scalar-report) specifies an exact formula, so the job begins at synthesis. `maxSteps:2` pauses after baseline certification. Resume with `continue` to search for shared expressions. The [demo](../examples/report.py) does this for six fields.

`tessera/spec` returns `status:"report"`. A finished job has `evidence.scope:"report"`; `inspectGraph` exposes `reportCertified` separately from `selectionCertified`. A report can fail on admitted inputs, including when the integer sum used for a mean overflows. A runtime optimization sample must execute successfully. See [the report theorem](README.md#spike-34-checked-arithmetic-reports).

`program` also accepts [equations with forward references](../GUIDE.md#relate-report-fields). Original equations remain in the returned source. Unsupported or cyclic dependencies produce an error before publication. The pair-distance optimization applies inside the operation even when `maxCandidates:0` disables graph search. The graph node count therefore does not measure its asymptotic improvement.

## Editor behavior

`initialize` advertises UTF-16 incremental synchronization, hover and `refactor.rewrite` code actions. `didOpen` and `didChange` publish versioned diagnostics. Parse failures invalidate the current graph; URI queries cannot accidentally execute the previous valid program. Stale changes are ignored. A malformed range requires a full text change to resynchronize. Hover reports the document signature, analysis and plan. The code action proposes a versioned workspace edit inserting inferred output promises only. Clients decide whether to apply it.

The first valid buffer becomes the family's initial head. New changes update the current buffer snapshot, leaving the head alone. Previous transient snapshots can be retired on the next valid change. Create an explicit branch with `edit` to retain a candidate until release or `didClose`. Closing the document clears diagnostics and its revision family.

## Trial

```sh
mise x lean@4.36.0 -- cargo test --release --test service -- --include-ignored --nocapture --test-threads=1
```

The [client tests](../tests/service.rs) launch the actual binary over pipes. In one release run the first certified synthesis took 2.02 s including lazy Lean startup. The next 31 full-source edits of the top-three/top-seven program varied the larger quota from 8 to 38. A second series changed the specification and reran synthesis over the same quotas. Every request created and certified a new revision.

| Request | Median | p95 |
| --- | ---: | ---: |
| Edit and certify | 2.81 ms | 4.08 ms |
| Synthesize and certify | 2.89 ms | 3.35 ms |

Timings include client message construction, framing, stdio, graph construction, direct kernel verification and reply decoding. They exclude a separate `check`, running the generated program, editor rendering and process launch. The test asserts certification and revision identity, with no machine-specific timing threshold.
