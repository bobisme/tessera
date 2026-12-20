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
exit and device/array execution are outside the checked-failure guarantee.

## Measurement plan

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
projection does not yet include effect retries, invocation durations,
release/shape groups, or cross-run queries.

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
