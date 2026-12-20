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

Versioned JSON is the interchange view. An optional OpenTelemetry exporter
can map calls to spans, causal references to links and counts to metrics.
Report fields omitted or approximated, including graph origins, virtual
time, proof status and loss markers. Exported spans cannot substitute for
a replay artifact. Require destination authorization and explicit opt-in.
