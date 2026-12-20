# Collection, cost and queries

Design for `bn-22ve` and `bn-32w2`. Limits below are starting points
for experiments, not measured costs or promises of support.

## Policy

Default to **off**. A generated executable built without observation has
no probes, collector dependency or initialization. A tool supporting
both paths selects once at the entry point. Policy changes apply to a
new run. Capture choices are independent:

| Channel | Selection and bounds | Saturation |
|---|---|---|
| Aggregate | Preallocate counters for at most 4,096 static keys; no dynamic labels | Reject oversize inventory before enabling; flag overflow |
| Sampled | Select whole invocations by a reproducible run-local rule, initially 1 in 100; record inclusion rule | Count dropped records separately from unsampled calls |
| Detailed | Explicit selectors, metadata only unless separately granted; 10,000 records/s and 1 MiB/s per run | Drop excess, report affected interval |
| Flight recorder | Optional 4 MiB ring, freeze on error | Evict oldest complete frames and mark missing prefix |
| Replay | Dedicated bounded channel for required inputs and decisions; no sampling | Invalidate replay on any gap; preserve program outcome |

Start with an 8 MiB total in-process collection budget including buffers,
counter tables and bookkeeping. Reject combinations whose reservations
cannot fit. Bound frames at 64 KiB, withhold oversized fields whole.
Reserve health counters outside the queue within that budget. A failed
sink stops collection; report through a separate operator status if
available. A crash can leave no status. Readers require a valid trailer
to claim completeness. Do not block an application waiting for storage.

Keep local history for at most 24 hours or 256 MiB per owner, whichever
limit binds first. Enforce size on admission, expire oldest closed runs
first and stop recording when active runs exhaust the quota. Check expiry
on access and purge on collector startup and periodically while active.
An offline artifact may remain on disk past expiry; deployments requiring
guaranteed timed erasure need an independently managed store.

The [Unix integer CLI history](events.md#local-trace-history) implements
these starting limits per owner-local state directory. Its short-lived
collector purges at admission and publication, and readers purge on access.

## Checked integer collection API

`tessera::observe::collection::Collection` binds one lowered integer graph,
its execution mode and the policy for a sequence of invocations. All
channels are off in `Options::default()`. Enabled channels require a
metadata grant and public classification for the entire view, including the
information controlling work presence, outcomes and loss. The configured
execution mode does not change when a channel fills, the sink fails or an
invocation is unsampled.

```rust
use tessera::observe::{
    CapturePolicy, Classification, Grant, Mode,
    collection::{Collection, MAX_FLIGHT_BYTES, Options, Sample},
};

let source = std::fs::read_to_string("examples/day1.tes").unwrap();
let graph = tessera::parse(&source).unwrap();
let g = Grant::Metadata; // public fixture
let mut collection = Collection::new(
    &graph,
    Mode::Optimized,
    CapturePolicy::new(g, g, g, g),
    Classification::Public,
    Options {
        aggregate: true,
        sampled: Some(Sample::one_percent(128)),
        flight_bytes: Some(MAX_FLIGHT_BYTES),
        ..Options::default()
    },
).unwrap();

assert!(collection.run_with(vec![1, 2, 3], ToString::to_string).is_ok());
assert!(collection.run_with(vec![1, 1, 2], ToString::to_string).is_err());
assert_eq!(collection.health().unsampled_invocations.value, 1);
assert!(collection.health().flight_frozen);
let last = collection.flight_frames().last().unwrap();
assert_eq!(last.invocation, 2);
```

- Aggregate counters count completions and failures for at most 4,096
  static selected work IDs, including admission (ID zero). Resolve work
  through `dictionary()`. The counters also count work in unsampled
  invocations; they saturate and set an overflow flag.
- Sampling selects invocation 1 and then every Nth invocation in that
  collection, including its admission, attempts and termination. Read the
  rule with `sampling_rule()`. A full buffer may retain part of a selected
  invocation. Unsampled invocations and capacity drops are separate.
- Enable details with `Detail::new(&work_ids, capacity)`. Only the listed
  physical sites (including admission if requested) and invocation termination
  are eligible. The fixed one-second windows start when the collection opens;
  `health()` records the first and last windows with rate drops. Default
  ceilings are 10,000 records and 1 MiB of frame bytes per window. They can be
  lowered; the tighter limit applies. A burst can span two adjacent windows.
  Bytes here are fixed in-memory charges, not JSON export sizes. Capacity
  drops are tracked independently.
- The flight recorder retains the most recent complete frames. Its size
  rounds down to whole frames, capped at 4 MiB. `flight_evicted` marks a
  missing prefix. The first checked error freezes the buffer after its
  termination frame. Later invocations cannot overwrite it.
  If invocation ID space is exhausted, `unidentifiable_invocations` reports
  subsequent calls for which no channel can issue identifiable frames.
- The 8 MiB limit includes a conservative allowance for the metadata
  inventory, counters, inline health and the reserved buffers for all
  enabled channels together. Frames contain only numeric metadata, with a
  compile-time size check against 64 KiB. There are no variable-sized
  fields to truncate. The limit does not cover application memory, the
  caller's copies or exports, or allocator bookkeeping outside the requested
  storage.
- Use `pending(channel)` to inspect the oldest retained records, then
  `acknowledge(channel, count)` after delivery. `sink_failed()` stops both
  delivery channels, accounts for outstanding records and reports subsequent
  stopped invocations. Local counters and the flight ring are independent
  of that sink. The collector does no I/O and does not invoke callbacks to
  deliver records while the graph runs.

`Collection` is a synchronous Rust API for one executor and one owner; it
does not detect blocked sinks automatically or seal a portable artifact.
The existing `tessera run --trace-out` and `MetadataRecorder` publish the
single-invocation contiguous prefix format described in [Events](events.md).
That CLI writes its requested local file synchronously after evaluation.
The in-memory flight ring is not a salvage or replay file. Panic, process
exit and device/array execution are outside that collector's checked-failure
guarantee.

## CPU array path observations

`Program::run_array_observed` takes typed `ArrayInput` (`Int`, `F32` or `F64`),
the normal dimensions string, `Mode::Optimized` or `Mode::Reference`, and an
`observe::arrays::ArrayRecorder`. Require a metadata grant and public
classification for the records and everything controlling their presence,
path and result. The recorder retains at most 4,096 fixed-size records from
one invocation. A new call clears the old prefix and its drop count. A full
recorder counts omitted sites and still runs the requested plan.

Each record is a timed CPU site: shape binding, operand admission, a helper
shape guard or a lowered destination slot. It records success or a typed failure class,
the array element precision (`Int64`, `Float32` or `Float64`), and the path
actually entered. For example, an integer matrix product can take a checked
fallback after the arithmetic bound rejects wrapping accumulation, or select
an AVX-512 kernel only if the existing CPU and operand checks pass. The
AVX-512 kernel uses narrow inputs with full-width integer accumulation.
`Empty` means the computation's loop body did not run, even if it produced
nonempty zeros. `GuardRejected` identifies a kernel precondition that failed;
`NotEntered` covers other failures before path selection. A failed helper
shape guard has its own record and no record for its unentered body. `Direct`
sites have no further path detail. `Reused { from }` records the lookup of an
existing forward slot, so its duration does not count the producer's work again.
`sliceAxis` selects `View` for valid ranges and reports a bounds failure as
`GuardRejected(ValidSliceRange)`. `compact` selects `Materialized`, including
when its input is already contiguous.
Forward attention emits
one record for the fused or separate schedule, including its internal work;
there are no component durations to count again.

Generate opt-in Rust source with `tessera plan ARRAY.tes --rust-observed`.
The generated `kernel_dims_observed` takes a recorder created with
`ArrayRecorder::for_public_metadata(capacity)`. That standalone constructor
requires the host to establish the same disclosure policy before capture.
The generated `main` and `kernel_dims` still run with collection off. The
observed entry returns the same typed `NativeFailure` as the unobserved
`kernel_dims_checked`; the original `kernel_dims` keeps its string errors. The
regular `--rust` export includes no recorder or timing code. The Rust
`Program::rust_array_observed(NativePlan::Materialized)` API can also produce
the reference schedule.

The recorder describes each executor's own order: standalone Rust loads its
arguments up front; the interpreter admits later operands as their slots are
reached. Existing application output and failure reporting stay unchanged.
The timer is monotonic host time around each site, including its setup and
validation. These durations exclude output formatting and do not measure
interpreter/GPU overlap. Reverse differentiation is a single site at its
first gradient use; its internal paths and the separate budgeted and device
executors are outside this API. This local path recorder has no file format,
streaming sink, sampling or replay; it is separate from checked-integer
`Collection` channels.

The [measurement report](../investigations/bn-2ml3-case/report.md) covers
the pre-integration implementation; it does not measure the integrated
typed failures, reuse or runtime guard records.

## Passive binding summaries

`tessera::observe::values::Capture` is an opt-in Rust interface for
authored standalone sources on the checked integer CPU interpreter.
For example, with `training(xs) ←` and a local `loss ← sum xs`, request
`training.loss`:

```rust
use tessera::observe::{
    CapturePolicy, Classification::Public, Grant, Mode,
    values::{Authorization, Budget, Capture, Request, Summary, ValueGrants},
};

let source = "training(xs) ←\n  loss ← sum xs\n  loss\n";
// This fixture and the data controlling presence are public. In a hosted
// integration supply each participant's real grants and classifications.
let source_grant = Grant::Source;
let authority = Authorization::new(
    CapturePolicy::new(source_grant, source_grant, source_grant, source_grant),
    Public, Public, Public,
    ValueGrants { application: true, host: true, requester: true, destination: true },
);
let capture = Capture::new(
    source, Mode::Optimized, authority,
    &[Request { selector: "training.loss", summary: Summary::Scalar }],
    Budget { scan_bytes: 0, copy_bytes: 8 },
).unwrap();
let (application, report) = capture.run_with(vec![2, 4], ToString::to_string);
assert!(application.is_ok());
assert_eq!(report.cost.copied_bytes, 8);
```

- Resolve exact `definition.binding` names against the source revision and
  selected execution mode held by the capture. `build_id()` identifies this
  plan. Parameters, result labels and generated names are not local bindings.
  A missing or ambiguous name is a setup error indexed by request position.
  A helper expanded for different operands can be ambiguous; a reused
  expansion for the same operand is one selection.
- Requests never add a use or rerun a computation. An authored binding in a
  helper that was never expanded is `eliminated`. If the selected plan
  substitutes a prefix for the full value, or a product has no single
  runtime value, report `not_materialized`. On a checked failure, later
  runtime selections remain `not_reached`. An unused expression in a
  checked, eager body can still fail as it does without collection.
- Source identity and presence must be public and permitted before
  resolving names. A value and everything controlling its presence and
  summary must be classified by the trusted host; only public values
  with all four value grants are summarized. Otherwise resolved rows are
  `withheld`, independent of what the run did. The report contains neither
  source names nor application diagnostics.
- Each invocation has a fresh byte budget for scanning and copying payloads.
  A nonempty vector min/max charges the entire input buffer, plus both
  returned scalars. A scalar charges its copied width; an empty vector reports
  `empty`. If either charge would exceed the remaining budget, report
  `budget_exceeded` without scanning or copying. Values are considered in
  execution order, then request order for the same slot. At most 128 rows
  are admitted. Copies in the caller, its output encoder and exports lie
  outside this budget. Passive materialization is forbidden and the
  materialization charge is always zero.

This API returns a local report alongside the ordinary application result.
It has no provider or sink handle and does not support linked packages,
ordered effects, general array or device execution, or a diagnostic
materialization mode. It does not modify `--trace-out` or its metadata-only
artifact format. A caller must separately authorize any subsequent
disclosure of a report.

## Ordered effects and simulation

An embedder can pass `observe::effects::EffectTrace` to
`EffectBindings::with_trace` before running an `OrderedPlan`, or give it to
`simulation::World::new_observed`. The recorder requires independent
application, host, requester and sink metadata grants and a public
classification. This classification includes when work happens, which
outcomes occur, timing, and losses. Binding the recorder grants no
application capabilities.

The recorder starts at call one and selects every Nth effect call (`N = 1`
for all calls). A selected call's attempt records link to its call and,
for retries, the preceding attempt. The final `Returned` is the operation
result, not the top-level application result. A denied call has no
provider attempt. A plan rejected during preflight does not dispatch any
calls. The standalone numerical seed binding can also report missing
provider support without an attempt.

`Committed` is recorded for successful write, rename and output calls.
It records provider-reported success, with no durability guarantee;
a failed write or output may have partially changed external state.
`AllocatedReadResult` marks the interpreter's allocation of the shared
text result after a successful read. It does not count allocator calls
inside the provider or measure bytes. The physical attempt boundary is one
provider dispatch by default; nested syscalls and internal library
retries are not inferred. A read provider with its own retry loop can
override `read_text_with_attempts` and use `Attempts::read` around each
attempt. Observation does not change the retry policy.

In a simulated world, the attempt records the injected fault or model
outcome before the invariant checks. An invariant can abort the logical
call after a successful committed mutation. The trace still records that
commit and returns `Aborted`. Neither fault rules nor invariant names or
diagnostics are captured.

Simulated timer enqueue and delivery records link independently of effect
sampling. Delivery means admission to the harness's runnable batch,
not execution of a task. Their clock and the clock of simulated provider
calls are virtual nanoseconds; provider calls are currently synchronous
at one virtual tick. Host attempts instead use host monotonic
nanoseconds relative to collector creation. Compare ticks only within
the same collector and clock domain. No timer source identifier, path,
contents, entropy value, or rendered diagnostic is included.

Use `pending()` and `acknowledge(count)` after delivery. The queue holds
at most 10,000 fixed-size records within 1 MiB. Each clock domain has
its own fixed one-second rate windows, capped at 10,000 retained records
and 1 MiB per window. Full and failed sinks never block dispatch; the
recorder has no sink I/O or delivery callback. `health()` distinguishes
unsampled calls, capacity and rate drops, dropped records after
`sink_failed()`, and exhausted IDs. It also reports the first and last
rate-loss windows by clock domain. Sequence numbers are assigned before
capacity or rate loss; a surviving record can refer to a missing event.
Timer delivery and attempt chains are exact only where the relevant
records survived. These in-memory views have no seal or file format.

This API does not extend `tessera run --trace-out`, `trace query`, or
`std.observe.Snapshot` to ordered effects. It does not capture native
tasks, allocator internals, persistence, or replay.

## Measurement plan

Generated CUDA sessions have a separate opt-in
[`--observe` interface](../../GPU.md#observe-a-resident-session).
Its host call time, accepted and witnessed-completed work, device batch
duration, and requested summary costs are separate. Its elapsed CUDA event
durations are insufficient to infer overlap. For timestamps already
measured against a common device epoch, `observe::device::activity`
computes the busy union and the time covered by at least two intervals.
Mixed or unknown clocks are rejected rather than joined.

Compare an unchanged baseline, compiled-out build, enabled counters,
sampled spans and detailed capture. Test replay separately once modeled
effects exist. Match compiler flags, target, inputs, power policy and
thread counts. Verify values, first failure and effect order before timing.
Record build IDs, machine, policy, dropped events and output size.

| Workload | Pair and measure |
|---|---|
| Tiny integer calculation | Batch calls in one process, consume results, time an empty harness separately. Report ns/call and bytes/call. |
| Files | Repeated 4 KiB reads and a missing-file case on a controlled fixture. Separate warm and cold runs, collector I/O and application I/O. Until capabilities exist, label any host harness as a proxy. |
| [Frozen 50](../../performance/frozen/README.md) | Keep sources, inputs and prior Rust comparisons intact. Pair each Tessera variant with itself uninstrumented, report each ratio, geometric mean and worst regression. Repeat separately on unseen inputs. |
| Optional resident GPU training | Same checkpoint, batches, precision and graph replay policy. Warm up, measure complete steps/s, launch counts, device time, extra barriers and bytes copied. Compare metadata, scalar readback and one requested tensor summary separately. |

Pin single-core trials and report parallel trials separately. Start with
five warmups and 30 alternating randomized pairs per case; increase batch
duration beyond timer noise. Publish raw pairs, median ratio and paired
bootstrap 95% interval. Use at least 10,000 individual calls for p99,
otherwise omit it. Include startup, peak resident memory, code size and
drain time separately. Stress a stalled sink and a full ring. A minimum
over 4,096² F32 elements scans 64 MiB even if it returns four bytes.

**Proposed gates:** disabled builds must have no new linked service,
database or GPU requirement, no sink activity and no inserted probes in
the hot loop. Investigate any repeatable slowdown above 1%. For counters
target ≤5% geometric mean overhead and ≤10% per frozen case. For sampled
capture target ≤10% p99 increase on the I/O fixture with no unexpected
loss. An interval crossing a limit is inconclusive; repeat before
recommending a mode. Reject automatic collection that changes outcomes,
exceeds budgets or adds device transfers or barriers. Keep detailed and
replay modes opt-in regardless of results.

## Storage boundary

Start with one portable artifact per run. One writer publishes a sealed
snapshot by atomic rename; concurrent readers see the previous or next
snapshot. Explicit salvage reads a partial artifact as incomplete. Keep
source text outside it. Version the header and dictionary together; build
new derived indices from immutable inputs rather than rewriting history.

Sequential scans need no service and suit inspection of one run. Add an
optional owner-local SQLite index only when repeated cross-run scans
justify it. Use transactions per import, key rows by artifact and event
identity, expose snapshot reads and expire rows with the source. Apply
the [same grants](semantics.md) before indexing, querying and exporting.
Neither SQLite nor a query engine belongs in generated binaries.

See [the history scan measurement](../investigations/bn-1lvd.md) for the
current lookup and a repeated cross-run query proxy.

Expose typed read-only views over authorized snapshots. Illustrative
queries below assume a grant for the grouping keys:

```tessera
failedAttempts(snapshot) ←
  effectAttempts(snapshot) → filter(a ↦ a.failed)
    → map(a ↦ a.caller) → frequencies

latencies(snapshot) ←
  completedCalls(snapshot) → groupBy(c ↦ (c.release, c.shape, c.path))
    → map(g ↦ percentile(g.duration, 99))
```

The checked integer prototype's [trace query and `std.observe`
projection](events.md#checking-a-local-json-trace) expose physical work
and checked clause attempts, outcome classes and completeness. That
projection does not include effect retries or invocation durations.

The retry fixture in [events](events.md) contributes one failed attempt;
it gives no final logical failure count. Report counts and missingness
alongside quantiles. For example:

```text
release  shape    path      complete/eligible    p99
A        64×128   fused     12000/12000          4 ms
B        64×128   fused     12000/12000          5 ms
B        64×128   fallback    300/unknown        unavailable: loss
```

Separate incompatible clocks, units, targets and precision policies.
Compare matched populations; benchmark the same inputs and force each
eligible variant before attributing latency to a change. Never silently
drop withheld groups or imply they have count zero.

### Comparing release profiles

```sh
tessera trace compare baseline.json candidate.json
```

This command compares two private, owner-only JSON manifests supplied by
a timing harness and prints a JSON report. It does not execute a program,
measure durations, convert clocks, or read `run --trace-out` artifacts.
By naming the files, the local caller authorizes the disclosed metadata
on stdout. A hosted caller can use `observe::profile::Profile::read`
and `Profile::compare`; the capture policy and public classification
must cover the entire manifest, including names, IDs, timings and the
data that controls their presence.

Version 1 manifests contain:

- `version: 1`, a `release` label, and an optional
  `controlled_protocol` label described below.
- `withheld_groups`: `{"kind":"known","count":0}` when no groups are
  withheld, a positive count if disclosure permits it, or
  `{"kind":"unknown"}`. This is independent of missing calls inside
  disclosed groups. Omit a withheld group's identity and its calls.
- `groups`: each has a `key` with `workload`, `target`, `shape`,
  `precision`, `path`, `sampling` and `clock`. Include the machine and
  concurrency configuration in `target` and distinguish fallback paths
  from the primary path. Sampling is `{"kind":"census"}` or
  `{"kind":"sampled","rule":"fixed-cohort-v1"}`; a rule identifies the
  complete selection policy, including seed/phase when applicable.
  The clock has `kind` (`host_monotonic`, `device` or `virtual`),
  `domain` (a harness label for a compatible time base) and `unit`.
  Labels match exactly; use different labels for incompatible clocks
  even when both report the same unit. A virtual-clock quantile reports
  virtual time in its declared units.
- Each group also has `eligible_inventory_complete` and `calls`, with
  one record for each disclosed eligible call, even if there is no
  duration. `id` is an unsigned 64-bit integer local to the group; reuse
  an ID across releases only for the same input and trial. Do not use
  independent run-local trace sequence numbers. `timing` is
  `{"kind":"complete","duration":12}` (unsigned 64-bit elapsed units)
  or a `kind` of `unsampled`, `lost`, `incomplete`, `withheld`, or
  `unknown`. Use `lost` for a known collection drop, `incomplete` when
  the call lacks a valid end-to-end measurement, and `unknown` when its
  missing timing cannot be classified. Mark the inventory incomplete if
  eligible calls may be missing from the list or if their IDs cannot be
  disclosed. Include the attempt/outcome selection in the workload
  identity if it affects eligibility.

See the [baseline](../../tests/fixtures/release-profiles/baseline.json)
and [candidate](../../tests/fixtures/release-profiles/candidate.json)
fixtures for inputs with sampling, loss and withholding. Copy the fixtures
to private files (mode `0600`) before passing them to the command. Duplicate
groups or IDs and undeclared fields are rejected. Each file is limited to
16 MiB and each label to 128 bytes.

The report lists the union of disclosed keys. A `null` side means no
disclosed group at that key. Per-side quantiles describe available timings
only; use `matched` for comparisons. That row pairs the eligible ID
intersection at an identical key and calculates both sets of quantiles
on exactly the same IDs with complete timings on both sides. Both the
side and matched summaries give a `known_eligible` lower bound and a
`complete` count. `eligible` is `null` when the inventory is incomplete.
`missing` counts known eligible calls (or pairs) without a complete
timing; the side summaries distinguish reasons. Absent groups and
unknown totals do not become zero. Quantiles use nearest ranks without
interpolation; `p99` requires at least 10,000 complete observations in
the reported population, and all quantiles are `null` for no observations.

Treat comparisons as descriptive. For attribution, run a controlled
experiment with the same inputs and conditions, forcing each eligible
variant. Put the same nonempty `controlled_protocol` identifier on both
files to attest that they were produced by this paired experiment, and
keep its protocol and raw timing data separately. Only profiles with
matching attestations, known zero withheld groups, and identical complete,
nonempty census populations in every disclosed group report
`controlled_rerun_reported`; otherwise the report says
`controlled_rerun_required`. The comparison cannot verify how the
harness ran, whether omitted variants exist, or whether any observed
difference is caused by the release.

## Authorized export

```sh
tessera trace export failed.json --to handoff.json
tessera trace export events.bin --to handoff-events.json --events
```

Export is explicit and offline. On Unix, the CLI reads a private regular
file owned by the current user without following a final symlink. It
validates the recording, projects metadata and prepares the entire JSON
payload before publishing to a fresh, owner-only file. It does not write
to stdout, follow an existing destination symlink, or replace an existing
file. Use a trusted destination directory; parent directories are
resolved by the OS. `--salvage` permits an intact, validated prefix of an
unsealed recording. Malformed recordings fail without publishing.

For the local CLI, `--to PATH` authorizes one destination and affirms
that the projected metadata is safe to disclose. In a hosted Rust
integration, `observe::export::DestinationGrant::authorize` instead
requires a separate host grant for the requested path, the current
`CapturePolicy` and a public classification. This classification covers
the numeric IDs, outcomes, counts and topology as well as the data that
controls them. Establish these permissions independently before reading.
Grant matching uses the exact path spelling; trusted directory resolution
and restricted publication are the host's responsibility when using
`AuthorizedDestination::prepare` directly.

JSON export `version: 1` is a projection, separate from the input
formats' versions. `events` contain run-local numeric identifiers and
known [event kind and outcome codes](../../src/observe/events.rs);
unknown codes become `null`. `spans` pair observed begin and end events,
including a completed attempt with an explicit begin. Missing begins
or ends never create spans. `links` record compatible observed causal
edges other than the begin/end pairing; `event` references `target`
using the stable numeric `role`. These IDs do not join across exports.
Counters count observed records, with decimal string `value` and
`overflow` fields. `collection` retains completeness, application
outcome, issues, sequence gaps, unfinished spans, orphan references and
reported loss. Loss counts are sorted by value and overflow with channel
names withheld, one record per reported channel. `loss: null` means there
was no trailer. Missing records do not count as successes, and an
incomplete recording cannot establish exact totals.

`omissions` lists withheld data classes, including the build/source
inventory and graph origins, free-form labels and extensions, clocks
(including virtual time), and proof status. Withholding also removes
run and dictionary fingerprints and application diagnostics.

### OpenTelemetry evaluation

| Export evidence | Possible OpenTelemetry mapping | Limit |
|---|---|---|
| Observed begin/end pair | One span for the recorded physical evaluation or timed attempt, with a fixed name and known outcome | This projection has no wall-clock timestamps, so it cannot produce a faithful OTLP span. Static graph calls and untimed completion-only attempts do not imply spans. |
| Validated causal reference | A parent reference or span link if both endpoints have usable span contexts | Many links connect standalone records such as uses, retries and enqueues. Keep those as event-level edges; do not invent span IDs, parents, or missing endpoints. |
| Observed attempts, consumers and results | Per-recording sums with bounded labels | No measurement interval or global aggregation scope is known. Preserve overflow and report collection completeness and loss separately. Do not turn these into rates or interpret missing counts as zero. |
| Origins, virtual time and proof status | No mapping in this export | Do not flatten multiple origins into one source location, convert virtual ticks to wall time, or turn a runtime status into a proof claim. |

The JSON is an offline interchange, not OTLP or a replay artifact. No SDK,
background exporter, or network transport is included in CLI or generated
programs. A future transport would require a separate destination grant and
must preserve collection health when translating the projection.
