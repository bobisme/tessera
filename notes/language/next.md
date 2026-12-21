# From array programs to standalone applications

**Design direction.** These are requirements for future work. Syntax,
command lines, module boundaries and storage choices below are proposals.
For current behavior see the [guide](../../GUIDE.md), [target matrix](capability-matrix.md)
and [executable examples](programs.md).

An agent should be able to transform values, operate on arrays, handle
events and resume work after a crash in one application. All four use the
same types, contracts, effects, source locations and evidence. Keep `.tes`
authoritative and `tessera fmt` canonical. A person reviewing a run should
be able to trace a decision back to source.

## Implementation order

| Goal | Acceptance workload |
|---|---|
| `bn-2sbf` [Agent interfaces](#agent-interfaces) | Repair an unfamiliar multi-package program within a context budget. |
| `bn-3qud` [Symbolic foundations](#symbolic-foundations) | Reject cross-dataset masks, tenant mix-ups and invalid protocol states. |
| `bn-r4b0` [Calls and effects](#calls-and-effects) | Run an ordinary higher-order helper with pure and suspending callbacks. |
| `bn-1yed` [Native deployment](#native-deployment) | Ship and test application binaries on a clean CPU host. |
| `bn-3v9q` [Data libraries](#data-libraries) | Ingest, validate, join and aggregate heterogeneous data. |
| `bn-3yld` [State machines](#state-machines) | Check a concurrent order service against its transition model. |
| `bn-29n9` [Assurance](#assurance) | Catch weak specifications, stale proofs and unauthorized changes. |
| `bn-3ffn` [Durable execution](#durable-execution) | Recover a native fulfillment service at every crash boundary. |
| `bn-8fvu` Distributed deployment (punt) | Reuse the service under partitions, lease loss and failover. |

Start the agent baseline, symbolic parameters and native link boundary
in parallel. Prototype the pure transition driver and a simulated crash
protocol early enough to inform type and effect design. Native application
parity gates deployment of the durable runtime. Each new production
feature extends that gate. Use `bn list -l language-next -n 0` to find
the work and `bn show ID` for prerequisites and acceptance cases.

Defer authoritative graph storage, a separate semantic editing language,
full dependent types, general metaprogramming, unrestricted higher-rank
polymorphism and further GPU scaling. Revisit glyph compression only if
total editing cost warrants it.

## Agent interfaces

In the [Sol pilot](../../performance/authoring/agent-trials/README.md),
all eight first submissions passed. Source took 409–410 visible tokens;
the derived views took 2,586–2,684 despite smaller outgoing edits. Five
sessions repaired request formatting before submission. Two small ranking
edits give little evidence about debugging or unfamiliar programs.

Default to source. [`tessera context PATH SYMBOL --budget 1200`](../../GUIDE.md#retrieve-source-linked-context)
provides an initial source-linked view with ranked facts, snapshot IDs,
costs, omissions and follow-up handles, including positional queries and
static failure IDs. Extend it to cover more field and shape facts, failure
paths and outstanding obligations. Reuse dictionaries and send validated
deltas. Never omit a warning silently or disclose a protected value to
fill the budget.

[`tessera semantic-diff OLD NEW`](../../GUIDE.md#compare-package-behavior)
provides a read-only comparison of resolved package snapshots. It compares
available static facts, including suspension summaries, and flags evidence
for rechecking. Full behavior equivalence remains unknown.

[`tessera review`](../../GUIDE.md#review-and-publish-a-source-patch) stages an
ordinary Git patch in isolation, includes the semantic diff, and checks
the selected package's CPU tests, CI proofs and authorized virtual
simulations. Approval rechecks the candidate and atomically updates a
dedicated Git ref. The first implementation accepts same-tree local
dependencies. Extend it to cover more proof subjects and dependency
sources and to offer minimized counterexamples and rechecked repairs.
Opening or inspecting code grants no application effects.

The [held-out repair harness](../../performance/authoring/repairs/README.md)
freezes five shape, contract, sharing, numerical and multi-edit tasks. In
the [CLI and editor follow-up](../../performance/authoring/repairs/interface-trials/README.md),
all first submissions passed. The frozen source, current CLI and current
editor sessions used median 497, 914 and 1,951 visible tokens respectively.
The editor fell back on six initial buffers. No participant requested a
warm view, so measure delta costs on longer repairs with repeated navigation.

## Symbolic foundations

Generalize fresh per-call dimension binding into kind checking, inference,
substitution and specialization. Begin with `Type`, `Nat` and `Identity`.
Use constrained effect variables for callbacks. Try shape lists, protocol
tags and record schemas as library types before assigning separate kinds.
Keep ambiguous relationships explicit and explain both origins on mismatch.

The [parameter-kind evaluation](../investigations/bn-v0u5/report.md) kept
symbolic extents for fixed-rank contractions, structural key labels for
explicit joins, and phantom `Type` tags for known transitions. Revisit
dedicated kinds when a concrete rank-generic composition, schema transform,
or transition relation shows an inference or safety improvement.

```tessera
add(a, b) : Money currency × Money currency → Money currency
filter(mask, rows) : Mask origin × Rows origin a → Seq a
commit(tx) : Transaction db Open → Transaction db Committed
```

[Parameterized opaque variants](../../TYPES.md#parameterized-opaque-variants)
now support generic payloads and phantom `Type` arguments on the CPU
interpreter. The port fixture checks `1 ≤ port ≤ 65535` in the factory
and keeps its constructor private across re-exports. Future work should
track whether a proof or a runtime check discharged each obligation and
prevent reuse of the original handle after consuming an open transaction.

[`std.origin`](../../GUIDE.md#keep-rows-masks-and-optimizer-state-aligned)
checks scoped origins for ordered CPU interpreter callbacks. Distinct loads
cannot share masks or optimizer state, even at equal lengths. Projections
retain the origin and selection and joins introduce fresh ones.
[Tenant restore](../../GUIDE.md#restore-a-persisted-tenant-id) checks the
persisted ID against the current grants and a trusted provider before opening
a fresh scope. A brand alone grants no access. General identity-kind
annotations, native lowering and deployment providers remain future work.

Infer restricted record rows so updating `price` retains unknown fields
and their types. [Preserving updates](../../TYPES.md#records-and-tuples)
now specialize against concrete inputs in scalar entries. Allow records
containing `Vec Int n`, `Matrix F32 n d`,
Boolean masks and text labels. Check alignment before effects and require
explicit numerical conversion. Compose recoverable errors through `?`
with exhaustive handling and preserved provenance. Keep checked arithmetic,
contract failure, resource exhaustion, cancellation, host abort and
uncertain external outcomes distinguishable.

## Calls and effects

No `async` function color or mandatory `await`. An ordinary call may
suspend. A proposed signature for ordered mapping is:

```text
map : (a → b ! e) × Seq a → Seq b ! e
```

Infer callback and latent stream effects across modules. A pure map stays
pure; a database map preserves sequential request and failure order. Make
stop-on-error versus collect-all a deliberate choice. Expose suspension,
cancellation points, possible mutation, allocation, failures, authority
and recovery requirements per expression. A `noSuspend` constraint rejects
even an indirect suspending call with the complete witness path. It does
not ensure isolation against other threads or processes; use transactions
for shared updates.

Keep task creation, join, yield, sleep, races, deadlines, external waits
and checkpoints explicit. `task.both` takes deferred computations;
`task.mapConcurrent` bounds active children. Specify ordered results,
failure selection, sibling cancellation and cleanup. Preserve `parMap`
for pure parallel computation. Extend affine ownership through closures,
arrays and collections: forbid duplication, track moves and loans, and
release remaining resources exactly once on every exit.

Typed provider interfaces describe operations and recovery promises.
Check selected implementations before effects, intersecting operator,
package, dependency and task grants. Keep continuations under compiler
control. Lower potentially suspending calls into resumable frames with
only live values. Direct pure paths incur no suspension or journal cost.

## Native deployment

```sh
tessera build fulfillment.tes -o fulfillment
./fulfillment
tessera build fulfillment.tes --profile simulation -o fulfillment-sim
./fulfillment-sim --seed 42
./fulfillment-sim --replay failure-7317
```

Compilation selects native code and the runtime components reachable from
the entry. The package declares guarantees; deployment supplies authorized
providers, locations and credentials. A numerical binary should omit the
journal. A durable binary includes recovery. Neither needs Tessera, source,
a parser, a bytecode interpreter, CUDA or an orchestration daemon. List
required system libraries, external services and storage explicitly.

Link deterministic providers and a controllable scheduler into a separate
simulation profile using the same application logic. Exclude privileged
debug and fault injection controls from production by default. Strict
replay checks compatible identities and requests before mutation; mark
changed-build experiments separately.

Release gate: build the [workloads](programs.md#what-to-build-and-measure),
inspect dependencies, remove the development environment, run with only
declared dependencies and compare with the reference interpreter. Include
denied grants, checked failures and spans, effect order, numerical policy,
deadlines, cleanup and checkpoint resume. Unsupported targets must fail
explicitly. Keep this gate as the language grows.

## Data libraries

Prefer Tessera implementations. Reserve trusted primitives for checked
storage, efficient kernels, provider access and maintained protocol and
cryptographic libraries. Specialize only against an executable reference.

| Library | Required behavior |
|---|---|
| `std.seq`, `std.collections` | Indexed transforms, partition, zip, interleave, chunks, windows, scans, safe lookup, update, merge, multimaps, ordered grouping and aggregation. Define empty and mismatched lengths. |
| `std.text`, `std.bytes` | Bounded cursors, slices, spans, search, builders, endian reads and incremental UTF-8. Specify byte, scalar and grapheme positions; cover trim, split, replace, normalization and formatting. |
| `std.parse` | Typed patterns and grammars with alternatives, bounded lookahead, structured errors, streaming and progress checks. Distinguish incomplete input from final failure. |
| `std.schema` | Derive codecs, validate predicates, compare wire revisions and migrate explicitly. Generate `parse(print(x)) = Ok(x)` obligations where representable. |
| `std.table` | Typed projection, joins, grouping, aggregation and ordering. Specify uniqueness, multiplicity, nullability, ordering, row identity and cardinality bounds. |

[`std.table`](../../GUIDE.md#project-filter-join-and-aggregate-tables) now
supports scoped projections and filtering, inner and left joins, and stable
grouped aggregation on the CPU interpreter. The typed interpreter pushes a
single-use filter into its predicate scan and can use a bounded dense index
for joins on refined integer keys. General ordering and pushdown across
relational operators remain future work.

Represent ragged data with flat values and monotone offsets starting at
zero and ending at the value count. `[0,3,3,5]` includes an empty middle
segment. Use segmented maps, reductions and scans for strings, nested
collections and event histories. The CPU interpreter fuses simple checked
integer callbacks into segmented scans and reductions. Compare parser
specialization, fusion, predicate pushdown and index selection with
reference execution, including first errors and peak memory. Measure
ingestion on frozen and unseen data.

## State machines

Start with ordinary variants and a pure function:

```text
step : State × Event → Result (State × Seq Command) Error
Pending × Authorize(id)       → Authorized(id), []
Authorized(id) × RequestShip  → Shipping(id), [Dispatch(id)]
Shipping(id) × Dispatched(t)  → Shipped(t), []
Pending × Cancel              → Cancelled, []
```

The driver interprets commands and supplies outcome events. An accepted
transition emits commands in order; a rejected event leaves state intact
and emits none. Distinguish explicit ignores from rejection. Require
initial and terminal declarations and coverage of remaining cases,
including late authorization after cancellation. The sketch above omits
those cases deliberately. A `machine` declaration earns its place only
if it improves checking or navigation over this representation.

The [`std.machine` prototype](../../GUIDE.md#model-state-machines-with-stdmachine)
uses `Result (Option Change) Error` to distinguish an accepted change from
an explicit ignore and a rejection. The
[order](../../examples/order-machine.tes) and
[HTTP queue](../../examples/packages/http-service/src/service.tes) models
declare initial and terminal behavior in their own functions and variants.
The library folds events for final state and scans for history, preserving
command order. [Batching and explicit edits](../../GUIDE.md#batch-machines-and-reuse-history-prefixes)
run independent scans and reuse snapshots from unchanged prefixes. Within a
history, parallelize composition only when associative summaries preserve
failures and observations.

[`tessera machine inspect`](../../GUIDE.md#inspect-transition-coverage)
extracts a source-linked constructor graph from pure functions and
reports coverage, overlaps, guard uncertainty and dead ends. Positive
abstract reachability does not establish a feasible event history.
Extend checking to stranded resources. A reachability query should return a
short event witness with source locations. Generate and shrink histories
in `std.test`. Check decreasing loop measures, productive waits and explicit
fuel separately. The [concurrent order fixture](../../GUIDE.md#validate-an-order-service-against-a-machine)
checks cancellation against payment, duplicate dispatch, timeouts,
compensation and cleanup in the CPU interpreter. It compares each observed
transition with a pure machine and replays a minimized negative control.
Never infer successful external shipment merely from emitting a command.

## Assurance

Monitor safety such as “at most one shipment per order” on actual histories.
Prove invariants with initial and preservation obligations where supported.
Distinguish a monitored run, bounded search, exhaustive finite exploration
and proof. For “eventually shipped or refunded”, name fairness, availability
and retry assumptions. Permanent loss can invalidate an assumption;
exhaustion is inconclusive. Check for vacuous triggers, inconsistent
preconditions and competing legal answers, including constant results and
answers for the wrong account.

Publish a machine-readable manifest and assumptions query linking each
claim to its version, evidence, bounds, provenance, trusted providers and
remaining obligations. Distinguish assumptions, observations, runtime
checks, proofs, unknowns and counterexamples. Reuse evidence only when
semantic dependencies, tools and assumptions remain compatible. Allow
independent specification owners and approval policies to reject weakened
guarantees even when tests pass.

Track confidentiality and integrity through data and control dependencies.
Require explicit authorized declassification and validation of untrusted
inputs. Cover traces, failures, persistence and generated examples. Check
work, memory and termination contracts across aliases and pending tasks.
Optimizations must preserve authority, information flow, checked failures
and promised resource bounds. Report the limits of enforcement.

## Durable execution

The [billing recovery simulation](../../GUIDE.md#simulate-billing-recovery)
exercises the transition protocol with separate in-memory workflow and
provider state. The optional [SQLite journal](../../GUIDE.md#store-workflow-transitions-in-sqlite)
provides writer exclusion, startup validation, and atomic transition commits
to Rust hosts. The [durable eligibility check](../../GUIDE.md#check-durable-continuations)
derives versioned, typed state codecs for named relative timer suspensions.
The [standalone durable profile](../../GUIDE.md#deploy-a-durable-timer-workflow)
uses that journal to resume named relative timers. External activities
require a separate recovery policy for each provider.
The [provider activity protocol](../../GUIDE.md#recover-provider-activities)
adds durable attempts, outcomes and recovery to CPU provider hosts;
the [fulfillment gate](../../GUIDE.md#verify-fulfillment-across-crashes-and-upgrades)
exercises a generated worker against an independent test provider.

```tessera
fulfill(order) ←
  reservation ← inventory.reserve(order.items)?
  payment ← billing.charge(order.total)?
  shipment ← shipping.dispatch(reservation)?
  Ok(receipt(payment, shipment))
```

Ordinary application calls express the success path. The invoked activities
must also specify how to handle rejection, timeouts and ambiguous outcomes.
Durability is a checked execution policy. A proposed `tessera.toml`:

```toml
[execution]
durability = "required"
recovery = "automatic"

[storage]
provider = "sqlite"
```

Refuse startup if guarantees cannot be met. Generate versioned state
codecs and stable logical suspension identities. Never persist native
stacks, program counters or compiler instruction ordinals as a workflow
format. Reject live file loans, sockets and unapproved secrets across
durable boundaries. Show acquisition, suspension and next use in the
diagnostic. Keep application states independent of compiler frame layout.

Begin with one executable, one writer and local SQLite storage. On restart:

1. Acquire exclusive writer authority, validate storage and versions,
   and restore committed instances, pending commands, signals and timers.
2. Consume an input once in the same transaction that records the next
   state and ordered command intents. Acknowledge only after commit.
3. Dispatch committed intents using stable workflow and operation IDs.
   Record attempt IDs separately. Persist results before advancing the
   continuation. Deduplicate repeated deliveries.
4. On interruption, reuse committed results. Resolve outstanding attempts
   under their declared recovery policy before proceeding.

Pure work can recompute. Recorded results can replay. Retry idempotent
effects with the original key; transactional effects require a shared
commit boundary. If billing charged the customer before the reply was
lost, an ordinary retry can double-charge them. Surface `Unknown(id)` and
reconcile with the provider or an operator. Compensation is a separate
fallible activity. Reject nonrecoverable effects. No runtime can guarantee
exactly-once behavior for arbitrary external services.

`std.workflow` supplies activities, bounded retry and backoff, compensation,
durable timers, signals, cancellation and checkpoints. Specify downtime
and clock-change semantics. Pin compatible program and schema versions;
validate migration and checkpoint recovery before compacting history.
Fail closed on corruption, incompatible upgrades or unavailable storage.

| Record | Purpose | Loss policy |
|---|---|---|
| Diagnostic trace | Explain behavior and cost | Bounded sampling with explicit loss counts |
| Replay transcript | Reproduce requests and outcomes | Refuse exact replay on gaps |
| Durable journal | Decide committed state and recovery | Preserve acknowledged commits within declared storage guarantees |

Share logical event IDs, source mappings and authorized queries. Keep
retention and access policies separate. Force trace loss during recovery
tests. Simulate multi-day waits, kill the deployed process at every commit
and provider boundary, and restart the binary without developer tools.
Verify against independent provider records, including unknown outcomes,
duplicate signals, failed refunds, disk exhaustion and interrupted upgrades.

The optional [PostgreSQL journal](../../GUIDE.md#share-a-workflow-journal-in-postgresql)
supports shared storage on a synced primary. `just distributed-release`
exercises renewable leases, fenced writes and opt-in synchronous replay on
a named standby. Each deployment must state its isolation,
consistency and loss bounds. Require compatible providers before moving
unchanged application code to a stronger deployment.
