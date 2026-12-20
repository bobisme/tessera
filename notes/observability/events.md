# Reading a run

Design for `bn-1epg`, `bn-z881` and `bn-d9v1`. All times, IDs and device
choices below are illustrative. The [identity rules](semantics.md) apply.

## Event contract v1

An immutable header names the schema major/minor, build dictionary, run,
capture channels, filters, clock domains and permitted fields. The dictionary
maps local IDs to static descriptions. The trailer declares final sequence
numbers per producer, loss by channel, collection status and application
outcome independently. Require a complete header before accepting data.

Use length-delimited frames. A compact event is the following tuple:

```text
[producer, sequence, kind, invocation, work, attempt, clock, tick, links, outcome]
```

Unsigned integers use varints; kinds, outcomes and clocks use dictionary
codes. Links are counted lists of `(role,producer,sequence)`. Zero denotes
an absent optional ID. Optional length-delimited fields follow the tuple.
Use local sequence numbers starting at one, assigned **before** dropping
events. A production JSON view uses decimal strings for unbounded counters
and ticks. The following small-number fixture uses decoded codes and
`role:producer:sequence` links. Its header binds run R, dictionary D,
producer 1 to the host, 2 to device stream A and 3 to device stream B.

```json
[
  [1,1,"begin",10,7,0,"host",0,[],"pending"],
  [1,2,"end",10,7,0,"host",4,["begin:1:1"],"ok"],
  [1,3,"use",11,8,0,"host",5,["value:1:2"],"ok"],
  [1,4,"use",12,9,0,"host",6,["value:1:2"],"ok"],
  [1,5,"attempt",13,10,1,"host",7,[],"timeout"],
  [1,6,"attempt",13,10,2,"host",17,["retry:1:5"],"ok"],
  [1,7,"enqueue",14,11,0,"host",18,[],"accepted"],
  [1,8,"enqueue",15,12,0,"host",19,[],"accepted"],
  [2,1,"begin",14,11,0,"device0",100,["launch:1:7"],"pending"],
  [3,1,"begin",15,12,0,"device0",105,["launch:1:8"],"pending"],
  [3,2,"end",15,12,0,"device0",112,["begin:3:1"],"ok"],
  [2,2,"end",14,11,0,"device0",120,["begin:2:1"],"ok"]
]
```

Equivalent expanded JSON excerpts:

```json
[
  {"producer":1,"sequence":"4","kind":"use","invocation":12,"work":9,"clock":"host","tick":"6","links":["value:1:2"],"outcome":"ok"},
  {"producer":1,"sequence":"6","kind":"attempt","invocation":13,"work":10,"attempt":2,"clock":"host","tick":"17","links":["retry:1:5"],"outcome":"ok"},
  {"producer":2,"sequence":"2","kind":"end","invocation":14,"work":11,"clock":"device0","tick":"120","links":["begin:2:1"],"outcome":"ok"}
]
```

An invocation is one dynamic instance of a logical operation. A physical
span starts at a `begin` event and ends by reference to its event ID.
An optional `parent` links to the enclosing span. `use` records a consumer,
not another evaluation. `attempt` here records a completed attempt; add a
begin link when measuring latency. Record final logical outcomes separately
when retry policy can change the result. An enqueue acknowledges submission
only. The fixture gives one evaluation with two consumers, two attempts
at one effect and two device completions.

Within a sequential producer, sequence orders records. Across producers,
follow explicit causal links. Validate unique IDs, acyclic links and
compatible endpoints after assembling the run. Missing parents leave
orphans, never invented roots. Keep the valid prefix on truncation;
mark open spans unfinished. Reject incompatible majors. Skip unknown
optional extensions by length; unknown required features or kinds make
affected analyses incomplete. Expose gaps, malformed links and absent
trailers. Never interpolate a missing result.

Ticks carry a declared unit and clock domain. Wall time locates incidents;
monotonic time measures host intervals. Virtual ticks include a simulation
epoch. Only comparable device timestamps support overlap estimates. With
one shared device clock in the fixture, work durations are 20 and 7 ticks,
busy union 20, overlap 7. No host-to-device subtraction is justified.
Report inclusive span duration; subtract the union of known synchronous
children for self time only with complete comparable intervals.

The [ordered-provider recorder](collection.md#ordered-effects-and-simulation)
uses an in-memory typed view with call, attempt, result allocation, reported
commit and return records. Simulated timer handoffs are also linked. Its
sequence numbers and clock domains are local to that collector; these
records are not accepted as event wire frames.

## Plan versus execution

### Checking a local JSON trace

`tessera run FILE [INPUT|-] --trace-out PATH` records one ordinary
optimized integer-graph execution on Unix. Composite execution,
`--dims`, `inspect` and native builds do not support the flag. A failure
before graph execution (for example, malformed input) produces no
recording. Omitting the flag does not initialize a collector.

The explicit local request authorizes the metadata view, including
operation presence, outcomes and counts. These can depend on sensitive
inputs even though raw values are withheld. The artifact contains no
source or input paths, text, fingerprints, timings or rendered errors.
Use it only when the metadata is safe to disclose. Hosted callers must
establish their own grants rather than using this CLI authorization.

Use a fresh filename in a trusted directory. The CLI writes a private
temporary file there and publishes it atomically with mode `0600`.
Existing entries, including symlinks, are never overwritten. The event
buffer retains at most 16,384 events, starting at the first event. Loss
is recorded independently of the application outcome. Publication
finishes before the command exits. A collector warning goes to stderr,
except when a failed `run --json` reserves stderr for its original JSON
error. Neither loss nor a failed sink changes the program's output or
exit status. Explicit `--trace-out` files have independent retention.

To create a separately authorized local export rather than copy the
recording, use [`trace export FILE --to PATH`](collection.md#authorized-export).

`tessera trace check FILE` opens an owner-only regular file owned by
the current user without following a final symlink. The reader checks
the version, dictionary references, selected work, sequential event
prefix and trailer against a 16 MiB byte budget. It prints a JSON
report with `observed_events`, `observed_attempts`, `application`,
`complete`, `dropped` and `issues`. A valid report with `complete: false`
is not an exact count of the full run. The report command's status
indicates whether the artifact could be read and validated; it is
independent of the recorded application status.

The local format is one UTF-8 JSON object. At the top level, fields
appear in the order `version` (currently `1`), `header`, `dictionary`,
`events`, `trailer`. `trace check FILE --salvage` explicitly allows a
truncated suffix or absent trailer after an intact header and dictionary.
Only complete, validated events survive. In the salvage report
`application` and `dropped` are `null` and `complete` is `false`. This
is structural validation of an owner-local snapshot; it does not
authenticate the file or establish that every reported action happened.
The local reader does not accept the binary event wire format below.

`tessera trace query FILE [--salvage]` uses the same reader and private
file boundary. The versioned JSON view has separate `static_work` and
`static_operations` inventories, `attempts` actually seen, aggregate
`admission`, and a `summary` with collection status and loss. A selected
static work alternative does not prove it ran. A failed attempt does not
establish a final application failure; use the sealed trailer for that.
Missing attempts from an incomplete prefix cannot be counted as successes
or failures. This untimed view has no timestamps, values, elapsed durations
or component attribution. It does not execute the application.

Use `trace query FILE --tessera` to emit a single JSON argument for the
edition 1 `std.observe.Snapshot` type. Pass it to an ordinary query program:

```sh
printf '1 1 2\n' | tessera run examples/day1.tes --trace-out failure.trace
# The run fails its first take; the authorized trace is still published.
tessera trace query failure.trace --tessera | tessera run examples/trace-query.tes -
# ⟨failures: 1, sealed: true, status: "failed"⟩
```

`std.observe` provides typed projections `attempts`, `failedAttempts`,
`complete` and `application`. Their immutable input already crossed the
host's authorization boundary; these functions cannot open artifacts,
subscribe, or acquire authority. Passing a typed record directly does not
establish that it came from a validated artifact. The typed work IDs are
local to one snapshot. Do not join them across runs.

### Local trace history

```sh
printf '1 1 2\n' | tessera run examples/day1.tes --trace-history
tessera trace last
tessera trace last --tessera | tessera run examples/trace-query.tes -
```

`--trace-history` opts the checked integer CPU interpreter on Unix into
managed retention for one run. It is exclusive with `--trace-out`. The
grant covers the same metadata and neither mode enables the other.
`trace last` selects the newest publication, regardless of application
outcome, and reads it without rerunning the program. A sealed recording
can still contain loss. An empty history or invalid latest artifact
produces an error.

Use a trusted absolute `XDG_STATE_HOME`, or the default `~/.local/state`
when it is unset or relative. The `tessera/trace-history` subdirectory and
its files must be private and owned by the effective user. The directory
is created at `0700` and snapshots at `0600`. The store does not follow
symlinks for its final directory component or managed entries. There is no
shared or delegated history mode. Managed filenames are reserved for this
store and must be accessed through `trace last`. `trace export FILE`
accepts portable files, not managed history entries. Portable files are
explicit copies outside this policy. An OS user who can read the files
directly can copy them and is responsible for retention on those copies.

The quota is 256 MiB per history directory. Before collection a run
reserves 16 MiB, the maximum size of a sealed artifact. Admission first
purges expired files and abandoned stages, then evicts the oldest
published snapshots as necessary. A run proceeds without recording if
active reservations leave no room or the store is busy or unavailable.
Publication changes the reservation to the actual artifact size with
an atomic rename. A reader selects a sealed snapshot while holding the
store lock and reads that open file even if a later run evicts it.

Snapshots expire 24 hours after they were written. The CLI checks age on
read and purges at admission, publication and reads. There is no background
timer or timed erasure when no CLI operation touches the store. Do not
change the state directory between runs if you want one history and quota.

### Explain a new run

For a new execution, use
`tessera explain --run PROGRAM.tes [INPUT|-] [--json]`. It runs the checked
integer CPU graph once and reports metadata even on a checked failure, with
the observed execution's exit status. Malformed input or an unsupported
graph fails before that run. `--source` additionally authorizes linking
failed attempts to paths, snapshot fingerprints and byte or line locations
from the exact sources used for lowering. Use it only with public source
closures and paths. Check the snapshot before navigating; a line-only
location is not a token range. A failure can have no recorded source site,
for example at aggregate admission. No trace loaded from disk can gain
source links by supplying a path. `--reconstruct` explicitly adds a separate
reference execution of the same pure checked integer graph and input, labeled
`reconstructed` with its own run and dictionary. It cannot fill gaps in the
observed execution. It collects metadata, not reference values. Neither
mode runs effectful programs, reports component timings, or supports
composite, generated native and device execution.

For a local agent, `tessera serve --observe` enables the same snapshot
projection over uploaded metadata; see the
[session protocol](../../verification/session.md#authorized-trace-queries).
The Rust `observe::query::Snapshot::read` and `observe::query::Explain`
interfaces require independent host-established grants and classifications.

### Checking a v1 recording

`tessera events check FILE` reads a binary recording and prints a JSON
report. Check `complete` before using totals: a readable prefix returns a
report even when a trailer or causal endpoint is missing. Malformed frames,
cycles and incompatible major versions fail the command. Application failure
and collection completeness are independent. Timing totals are per clock;
`overlap` counts time with two or more active spans once. The reader does
not estimate self time or join clocks.

The Rust API is `tessera::observe::events::{encode, decode, Run}`.
Use `Header::check_dictionary` with the original plan dictionary before
joining to source sites. The CLI checks the embedded inventory only.
The reader accepts up to 16 MiB, 100,000 events and 250,000 links.
`MetadataCapture` produces authorized integer-graph records with an
`untimed` clock domain (v1.1). Ticks must be zero; queries leave duration and
clock totals absent. `MetadataRecorder` attaches to one actual execution
(v1.2). Its aggregate `ADMISSION` event uses zero work, invocation and
attempt IDs and does not contribute to the attempt count. Node and clause
attempts carry one completion each, with stable codes for checked failure
classes and `UNKNOWN_FAILURE` when there is no specific observation class.
Read these recordings with a reader that supports v1.2 admission events.
Termination is stored in the trailer, independently of dropped events.
`encode` is a wire codec and assumes its inputs and
destination are already authorized. `events check` reports structural
evidence and returns generic errors for malformed files; it does not grant
access to an artifact.

Each frame starts with a canonical unsigned LEB128 length including its
one-byte tag. Tags 1 and 3 carry UTF-8 JSON `Header` and `Trailer` objects;
tag 2 carries the tuple above as unsigned LEB128 fields. The fixed v1
codes live in `events::code`. The link count precedes the triples. After
the outcome, extensions use a varint tag, varint byte length and payload.
Unknown even extension or frame tags are optional; odd ones mark the run
incomplete. Header and trailer fields are closed. Counters use a decimal
string `value` and an `overflow` flag. The tests read the example above
directly, serialize it and check every truncated prefix.

| Plan dictionary | Runtime evidence | Permitted conclusion |
|---|---|---|
| Variance: inline `mean`, then fuse subtract, square and sum into loop L | L completed in 8 µs, final scalar captured | One loop measurement. No component timings or centered array. A separately evaluated norm is a summary with its own cost. |
| Same source, empty-input guard | Guard rejected input | L was eligible in the plan but never entered. A removed temporary has no runtime count. |
| Batched attention: specialized product, causal softmax/value fusion, optional separate kernels | Work 11 dispatched fused for one batch; work 12 ran an independent product for another on stream B | Use the intervals above. Associate all fused sites with 11. No claim that dependent operations overlapped. |
| Another shape or target lacks a supported fused path | Dispatcher recorded separate softmax and product with fallback reason; transfer completed | Count this fallback once, and bytes once per copy. An absent launch alone cannot establish fallback. |

Record actual precision and target alongside the chosen variant. Distinguish
inferred shapes, measured outputs, sampled summaries and reference values
recomputed later. CUDA graph capture describes a template; count actual
replays separately. If only graph-level completion is measured, leave
per-kernel duration unknown. The [driver](../../src/composite/arrays/driver.rs)
already distinguishes dispatch, graph capture, timing events and checked
status reads. Do not insert synchronization just to fill a report.

## Counting coverage

[`tessera test --coverage`](../../GUIDE.md#test-coverage-and-changed-sites)
instruments the CPU native test graph used by isolated unit, table and
property tests. It freezes package-local line, definition and contract sites
before execution. It reports runtime attempts, checked failure classes,
explicit exclusions and lower bounds if source mark limits are exhausted.
`tessera coverage --diff REV` filters the current inventory against local Git
source at line precision; a candidate or ambiguous match stays in scope.
This report is separate from the finer reference interpreter counters below.

Run `cargo run --offline --example coverage` for cumulative integer and
scalar coverage on public inputs. `tessera::observe::coverage::Coverage::new` freezes the
reference CPU integer graph and its metadata dictionary. The caller must
authorize the outcomes, counts and relative `take` lengths for every input.
`run_with` returns the ordinary application fields or checked failure.
Serialize `report()` with serde for per-operation counters and separate
admission, entry body and contract inventories. `functions` measures the
entry body, which starts only after admission and can succeed even if a
postcondition later fails. `expressions` measures lowered operations in
this graph. A different graph requires a new inventory.

`contract_inventory.raw` includes all declared clauses in the dictionary.
`contract_inventory.eligible` includes clauses with an emitted runtime
check. `contract_cases` explains exclusions and counts skips caused by a
rejected admission, a failing body or an earlier failed check. Statically
validated helper clauses remain in the raw inventory with `null` runtime
counters. An entry with `requires` reports the conjunction as
`implication_antecedent`: it is reached at admission, true when admitted
and false when rejected. Individual requirement counters tell which
clauses ran. The language has no independent conditional contract syntax.
`postcondition_evidence` distinguishes no runs, no admitted inputs, no
body returns, and returns without a verdict. A predicate evaluation error
counts as a checked error but does not pass or refute the predicate. Use
the per-clause counters to distinguish a check with a verdict from a later
check that was skipped. If evidence was lost, absence of a verdict is
reported as `unknown` rather than vacuity.

`ScalarCoverage::new` freezes the typed scalar interpreter inventory for a
`composite::Program`. `run` accepts the same raw arguments as `run_scalars`
and returns the same output, warnings and checked errors. Its grant must
also authorize observed Boolean results. Each lazy `if` contributes two
arms. Each `and`/`or` or continuation of a comparison chain contributes an
evaluate-right and a short-circuit arm. The interpreter counts a decision
only when its condition produced a value, and counts the selected arm even
if evaluating it then fails. A failed condition reaches neither arm.
`where` evaluates both operands eagerly and contributes no lazy arms.
Boolean expression sites expose true/false counts separately from branch
arms. Literal and lowered operator expressions are distinct interpreter
slots; synthetic argument loads are omitted. Scalar input and return type
validation are counted separately from execution of the body. Coverage
evaluates the original typed steps, so a folded branch still records its
selected arm and any source expressions that arm executes.

For an explicitly provider-backed `modules::OrderedPlan`, use
`OrderedScalarCoverage::new` with either ordered dispatch (`Mode::Optimized`)
or typed-block dispatch (`Mode::Reference`). Pass the same `EffectBindings`
as for unobserved execution. Both modes preflight before counting input
admission and enforce the linked package and launcher grants at each
operation. The collector counts attempted host expressions without
storing arguments, effect payloads, or diagnostics. An `Err(Denied)`
returned by `try*` counts as a successful expression evaluation; a host
abort or a denied bare operation counts as a failure. The metadata grant
must cover provider-dependent outcomes and is separate from permission
to perform effects.

`with_trace` adds a separately authorized bounded recorder to the same
integer execution. Dropped trace events leave the direct counters intact. Call
`mark_loss` for missing counter intervals; that report and subsequent ones
carry `lower_bound: true`. Saturating counters also set `overflow`. Coverage
currently does not report independent helper invocations: inlining and
shared slots lack runtime call boundaries. Array and generated/native
paths and loop iterations have no coverage in the integer collector. No branch arms are
removed based on guessed reachability, including literal guards.

`ArrayCoverage::new` binds metadata coverage to one typed CPU interpreter
plan, dispatch mode and precision. Run it with the same payload and dimensions
as `run_array_observed`. Its counters use the actual dispatcher independently
of bounded timings. Zero-work paths, one-term kernels and one-invocation maps,
failed dimension guards, incompatible products, non-tile-sized integer dense
products and checked accumulation overflow count only with runtime evidence.
An empty path does not count any processed elements. A bounds failure at
input binding does not cover a later shape guard. Arithmetic-bound fallback
does not establish overflow. If a dense reduction replays a checked path to
identify the first failure, each selected path gets one hit and the physical
site gets one attempt. Alternatives are listed as observed without a coverage
percentage. A map's stacked result owns its interval. Individual fused
operations, callback sites and exact loop iteration counts have no independent
counts. Generated CPU and device execution are outside this collector.

Native simulation lists the exact explored seed, mask and schedule with
modeled fault coverage. Arming a selector and observing it fire are separate.
Match its task, operation, occurrence and modeled error against a dispatched
transition before recording activation. Record subsequent successful dispatch
of the same operation and resource separately from a process restart. Neither
implies that a scenario's recovery assertions passed. Bounded suggestions
re-run proposed faults in fresh virtual worlds and keep only witnessed new
hits. These proposals stay outside the baseline and require review before
becoming fixtures.

Freeze an inventory from the selected entry, source revision and target
before running. Report eligible counts, exclusions with reasons and unknowns.
Use separate inventories for source sites, physical alternatives, contract
cases and branch arms. A site is reached on entry, successful on return.
For a complete interval, attempts = successes + failures + unfinished.
Keep finite counters saturating with a visible overflow flag. Never infer
exact totals from sampled spans. A separate intact counter channel can
remain exact after diagnostic loss.

For the seven non-input graph nodes of [day1](../../examples/day1.tes),
the reference execution on `1 1 2` should yield:

```text
site                          attempted  ok  failed
%1 frequencies                    1       1    0
%2 descending keys                1       1    0
%3 take 3                         1       0    1
%4 product                        0       0    0
%5–7 ascending pipeline           0       0    0
reached 3/7; succeeded 2/7; observed length below boundary
```

On `1 2 3` all seven succeed, both products return 6. Together the runs
exercise the `<3` and `=3` input-length categories at the first take.
Generate `1 2 3 4` for `>3`. These are operation boundaries, not three
source branches. For the successful variance example, report `L 1/1`,
three mapped logical sites, independent site attempts unknown unless the
lowering supplies an exact execution map. An empty loop is especially
important: entering a loop does not establish an element was processed.

Count distinct arms taken over declared eligible arms. Separate accepted
and rejected preconditions, postconditions evaluated/pass/fail, and
implication antecedents reached. Zero valid inputs means no postcondition
evidence. A skipped proven check remains unexecuted. Remove proven
unreachable arms only with a matching proof and stated assumptions; show
the raw denominator too. List unavailable targets separately. Compare
changed sites against the new inventory using the identity rules; show
unmatched and ambiguous sites explicitly. An incomplete channel provides
lower bounds only. Use gaps to suggest tests, never to certify a theorem.
