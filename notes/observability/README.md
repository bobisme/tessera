# Observability design review

`bn-55uc` · `bn-2i4o` · Design and integer dictionary prototype. [Modules and unified source](../../DESIGN.md#tools-and-sequencing)
remain the first implementation milestone.

Implementation goals: `bn-7ysd` for CPU recording and measurements,
`bn-2sa7` for additional targets and queries, `bn-29nh` for coverage,
and `bn-19b5` for replay and regression tests. The virtual providers
and scheduler are tracked under `bn-2058`.

The first useful question is **which operations succeeded before the
program failed?** Answer it from the actual execution, without rerunning
the input, changing the selected plan or recording the values.

| Design | Worked case |
|---|---|
| [Identity, evaluation and privacy](semantics.md) | Two calls across a rename, an unused failing expression and a derived secret |
| [Events, attribution and coverage](events.md) | Shared values, retries, overlapping device spans and a checked failure |
| [Collection and cost](collection.md) | Bounded channels, paired experiments and release comparisons |
| [Replay and regression tests](replay.md) | A failed configuration replacement followed by restart |

## What works today

Run from the repository root, using the existing CLI:

```sh
cargo run -q -- inspect examples/stats.tes examples/stats.txt
cargo run -q -- plan examples/stats.tes
echo '1 2 3' | cargo run -q -- inspect examples/day1.tes -
echo '1 1 2' | cargo run -q -- run examples/day1.tes -
echo '1 1 2' | cargo run -q -- inspect examples/day1.tes -
```

The statistics example returns mean 3 and variance 2. Its reference slots
include the centered vector and squares. `plan` reports no eligible prefix
rewrite. The fused variance example in the design is hypothetical.
The successful `day1` inspection returns two products of 6. Both failing
commands report line 3, `take 3` with length 2 from `%2`. To retain the
completed prefix from the ordinary optimized CPU run:

```sh
printf '1 1 2\n' | cargo run -q -- run examples/day1.tes - --trace-out failed.json
cargo run -q -- trace check failed.json
```

The artifact includes the chosen physical work dictionary and checked
attempts. The [local reader](events.md#checking-a-local-json-trace)
distinguishes a complete collection from a successful application.

In [Graph::run_with](../../src/lib.rs), `inspect` disables optimization
and formats values only after `execute` succeeds. Calling it to explain a
failed ordinary run would switch execution modes and lose the original
failure context. The [session API](../../verification/session.md) also
exposes display strings. Keep both interfaces unchanged. The separate
[array executor](../../src/composite/arrays.rs) and generated kernels have
different dispatch and materialization behavior; they need separate designs
for probe placement.

### Inspect the integer execution dictionary

```sh
cargo run -q -- plan examples/day1.tes --dictionary
cargo run -q -- plan examples/day1.tes --dictionary-source
```

The first command emits a versioned JSON inventory of slots, operations,
contracts and physical alternatives without reading any application input.
`selected` is the interpreter's dispatch choice, not an attempt or a
completion. Slot `%0` is the input and has no producer. A selected prefix
producer and its strict `take` still have separate work IDs.

`--dictionary-source` authorizes fingerprints of the loaded sources and the
resolved plan, including static literals. Use it only for shareable source.
This adds package edges and snapshot identities, UTF-8 byte ranges for
attributed single-line expressions and tokens, and inline call edges.
Cached calls point to the original expansion and do not add physical work.
The package identity uses the loaded module closure and any pinned Git
revision; it does not scan unrelated files in local package trees. Source
names, source text and host paths are absent in both modes. The default
mode gives each inventory an opaque ID without fingerprinting the source.

Site comparisons are available through `Dictionary::match_sites`. Exact
matches require the same dictionary. Structural matches and explicit
rename candidates are for navigation; ambiguous or line-only sites are
unmatched across builds. Generated equation report locations are omitted
where the original expression is unknown. No runtime evidence is collected.

### Authorize observation before capture

Hosted callers use `CapturePolicy::new(application, host, requester, sink)`
and `Dictionary::inspect_path_with_capture`. Supply observation grants from
each authority and classify the static inventory separately from the full
source closure. A denied inventory is rejected before source loading. Without
source authorization, only the opaque inventory is built; source origins and
fingerprints are never computed. The CLI flags are explicit local requests;
`--dictionary-source` asserts that the whole loaded source closure is public.

`events::MetadataRecorder` is the policy-bound recorder for the checked integer
graph. It requires authorization for operation presence, outcomes, counts and
run termination before building the dictionary and allocating its event
buffer. Classify the whole metadata view, including data that controls these
fields. A sensitive or unknown view is withheld as a whole; the caller can
still run the graph through its ordinary API. Application I/O permissions
and diagnostics are separate.

For an ordered entry or a simulation, a trusted launcher can bind
`observe::output::TraceOutput::bind(policy, classification, private_writer, byte_limit)`.
The writer is the explicit destination grant. Keep it separate from all
application streams and files. Classify the entire series, including which
calls occur. If binding fails, run the application without observation.
`output.run(|| plan.run_entry(...))` and `output.simulate(|| world.run(...))`
execute the closure once. They buffer only entry outcomes as newline-delimited
JSON, for example `{"version":1,"entry":"ok"}`. The other outcomes are
`failed` and `inconclusive`. This summary cannot be replayed.

Call `output.finish()` after execution. Only this step invokes the trusted
writer. Check the returned drop count and sink status separately from the
application result. A full buffer retains a prefix; discard a failed write
because its final line may be partial. To share exported history with a
program, supply a separate readable copy through a file provider and grant
that exact key at each application authority. `std.fs.readText` remains an
`fs.read` effect. No application can read the collector through its output grant.

For an explicitly public local binding, see the
[passive binding summary API](collection.md#passive-binding-summaries).
It uses separate value grants and reports unavailable summaries through
the Rust interface.

```rust
use tessera::observe::{CapturePolicy, Classification, Grant, Mode, events};

let source = std::fs::read_to_string("examples/day1.tes").unwrap();
let graph = tessera::parse(&source).unwrap();
let grant = Grant::Metadata; // public fixture; hosted callers supply independent grants
let policy = CapturePolicy::new(grant, grant, grant, grant);
let recorder = events::MetadataRecorder::new(
    &graph, Mode::Reference, policy, Classification::Public, 64,
).unwrap();
let (result, evidence) = recorder.run_with(vec![1, 1, 2], ToString::to_string);
assert!(result.is_err()); // the application's original typed failure
assert!(evidence.trailer.collection_complete);
assert_eq!(evidence.events.len(), 4); // admission, %1 OK, %2 OK, %3 bounds failure
let bytes = events::encode(&evidence.header, &evidence.events, Some(&evidence.trailer)).unwrap();
```

Use `Mode::Optimized` to observe the ordinary CPU dispatch. The record
contains only the chosen physical work, including optimized prefix producers
and the separately executed strict `take`. `Mode::Reference` selects the
reference evaluator without collecting `inspect` values. Match event work
IDs to the returned dictionary. Preconditions appear as attempts before
the aggregate admission event. Postconditions run only after the body
succeeds. A checked failure retains earlier completions and stops collecting
attempts where the application stopped.

The recorder is single-use and retains the earliest events up to the supplied
capacity (capped at 100,000 events, excluding inventory and trailer). A full
buffer reports dropped events and incomplete collection; it still reports
whether the application succeeded. Recording collects no values, file paths,
diagnostic text, or timings and has no sink I/O. The caller owns the returned
dictionary and may encode the recording for a separately authorized sink.
Panic or process abort does not produce a sealed recording. Coverage
queries and performance measurements are separate milestones.

For repeated invocations of the checked integer interpreter, the
[bounded Rust collection API](collection.md#checked-integer-collection-api)
adds independent counters, whole-invocation sampling, rate-limited
metadata capture and a flight ring that freezes on checked failure.

## Proposed first milestone

1. Give the single-file integer graph interpreter a build-local dictionary
   with line precision, slot origins and selected work IDs. Record source
   snapshot identity under policy. An input slot is not an executed node.
   Upgrade to module and expression origins as the parser exposes them.
2. Use the optional bounded Rust recorder above to retain admission, actual
   checked graph work, clauses and termination across an application `Err`.
3. `tessera run FILE INPUT --trace-out PATH` records that executor. It
   writes one local, owner-only versioned JSON artifact with a dictionary,
   events and trailer. `tessera trace check FILE [--salvage]` validates it.
   No automatic history.
4. Compare enabled and disabled runs using the [measurement plan](collection.md).
   See the [paired CPU results and reproduction commands](../../performance/observation/README.md)
   for the tested modes, regressions and remaining measurement limits.

### Acceptance fixtures

| Case | Required result |
|---|---|
| Ordinary `day1`, `1 2 3` | Same output and chosen path with capture on and off. Reference fixture has seven successful operations. Count only actual optimized work in an ordinary run. |
| Checked failure, `1 1 2` | Same first error and nonzero status. Reference fixture retains `%1` and `%2` successes, `%3` failure, no product attempt. Terminal application error with complete collection is valid. |
| Withheld input | Run with a distinctive sentinel integer and a private filename. Inspect serialized bytes and dictionary for leaks. No raw input, path, diagnostic text, formatted expressions or derived values. |
| Incomplete evidence | Force a tiny queue, failed sink and truncated trailer separately. Report loss or unavailable artifact. No invented completions, exact missing counts or replay claim. |
| Disabled | No trace files or collector initialization. Build and run on a CPU without CUDA, database or telemetry service. |

This slice excludes full expression coverage, value selectors, simulation,
production replay, concurrent capture, device instrumentation, a binary
codec and external export. A metadata-only run cannot support exact replay.
The event examples specify the intended logical format; byte-level encoding,
digest algorithm, retention limits and timing budgets still need validation.
Before adding history, measure local scan costs. Before adding replay,
settle capability models and failure semantics. Revisit domain syntax,
dashboards, alerting and hosted storage only after local use demonstrates
a concrete need.
