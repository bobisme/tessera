# Native CPU failure contract (bn-2nf4)

Use the production Rust interpreter as the oracle for the same plan, input,
execution limits, provider grants and schedule. Compare the outcome, diagnostic
and committed effect prefix. A backend that cannot preserve the required
granularity must reject the lowering before running it, or dispatch to the
existing Rust path under the selected backend policy. Never retry an
invocation on another backend after it has started effects.

## Status and provenance

The trial in `performance/native-ir/src/ir.rs` returns `INT64_MAX` for
success; failures encode a static site and a bounded logical index (plus a
multiply/add distinction for matrix multiplication). Its driver renders a
single overflow message and suppresses the output on failure. This is a useful
internal encoding for the restricted trial, but cannot represent the full
contract.

At a shared runtime boundary the status must distinguish a completed value
from a checked `ExecutionFailure`. Expected `Err`/`None` remain successful
value production; `?` propagates only an expected `Err` from the current
result-returning function. An entrypoint that converts an unhandled `Err` to a
process failure must reproduce `Plan::check_entry_result`, including a modeled
I/O diagnostic or ErrorSet provenance when present. Internal signals for
suspension, cancellation, and early return are control transitions; do not
encode them all as checked failures. A supervisor may report process death
or hard abort with incomplete data; that is not a completed checked result.

For every checked failure the boundary must preserve:

| Field | Requirement |
|---|---|
| Class and operation | Use `src/failure_class.rs` names. Preserve optional operation and target exactly, including the distinction between a missing field and an empty string. Do not derive the class from a message or an index. |
| Message and dynamic data | Preserve the Rust message, including dynamic details. Keep full logical index and sub-operation identity internally where required to reconstruct the message, without truncation or physical-address substitution. Use the source operation's oracle formatting. |
| Counts | Optional `unit`, `observed`, and `permitted`, all preserved. A checked count overflow may have no representable count pair. A byte count can describe committed output rather than memory consumption. |
| Declaration, call and related spans | Optional source file, one-based line, zero-based half-open UTF-8 **byte** columns. Resolve against the original source, not generated IR or the lowered linked file's line numbers. Preserve related span order and duplicates. |
| Cleanup | Preserve nested failure records and their encounter order; do not flatten, replace the primary diagnostic, or omit recursive counts and spans. Absent fields stay absent. |

Use a static site table for immutable provenance and a dynamically owned
record for the winning failure and its cleanup. A single status word is
acceptable as a discriminant/token referring to that record or as a
verified-local fast-path key for a bounded site domain. Define the token's
validity within its invocation, materialize the consumed record before
discarding frames or input-backed diagnostic data, and never treat an invalid
or stale token as success. Do not use a single global “last error” slot:
nested scopes and concurrent invocations can both return failures. Check
encoding limits at lowering; use a wider or indirect path if any identifier or
index does not fit. The representation and C ABI layout are separate
decisions. For allocation failure paths, be able to preserve an initial
failure without another allocation on the failing path (e.g., static site and
message tags, inline numeric details or reserved scratch). If the runtime
cannot complete diagnostic materialization, expose an infrastructure abort
rather than claiming a lossless record.

Provenance composes at a named boundary, independently of inlining:

- Evaluate strict argument producers before entering the callee. A failing
  producer points to its own operation. A failed runtime shape guard at helper
  entry or exit uses the helper signature as declaration, immediate invocation
  as call, then established witnesses and parent invocation spans in interpreter
  order (`src/composite/arrays/calls.rs`). Run all entry guards before the
  callee body, even for an identity helper.
- Preserve operation origin on failures inside a helper. Use the call site
  given by the typed plan; do not invent a full stack in a record whose
  oracle currently contains one span. The scalar-to-array bridge appends the
  previous array call and scalar caller's enclosing call (if any) to `related`,
  and installs the scalar array-call expression as `call`. An outer scope
  filling a missing site must not replace an existing more specific origin.
- Distinguish false `requires`/`ensures` from predicate evaluation failure.
  In the ordered scalar interpreter the latter attaches the clause span and
  reclassifies ordinary checked predicate failures; `HostAbort` and
  `ResourceLimit` keep their class. Outer postconditions see the result after
  inner scoped cleanup has decided it. Reverse failures retain the failing
  pullback/primal step's origin where the oracle reports one.

## Selecting the primary failure

1. Validate launcher/setup capabilities and inputs at their production
   entrypoints. Preserve input admission and guard order. Within a selected
   region, sequence strict bindings, call arguments, pipelines, product
   fields and clauses in source order. Evaluate only selected lazy regions
   and preserve short-circuit/early return. A constant diagnostic from an
   unselected branch is not an error candidate.
2. Use each primitive's logical iteration order. The elementwise error index
   is in the output shape; `sum` uses logical input order, and `sumAxis`
   prioritizes the first failing logical output cell and then its first
   failing addition. In a checked dot product or recurrence, preserve the
   original accumulator semantics and check order. A minimum over storage
   addresses, first completing threads, classes, static site IDs, or a
   commutatively reassociated accumulation is not the interpreter rule.
3. Within an admissible speculated pure region, candidates must carry a
   comparison key equivalent to the reference encounter order: dynamic region
   and invocation order followed by the primitive's logical sub-order. A
   failure computed from a poisoned input is not a valid candidate. Use a
   deterministic comparison with the correct tie rule or evaluate/replay the
   region serially to recover the precise failure. Do not replay effects.
   Pure `parMap` uses input order for result/failure collection; it is not the
   same contract as provider-scheduled tasks.
4. For cooperative tasks use the first **observed** scope failure under the
   authorized schedule; `src/task/scope.rs` preserves that winner and requests
   sibling cancellation. The winner is annotated with its task path. An
   already-observed sibling checked failure is retained in task-path order,
   with its class/message, related locations and recursive record via
   `secondary_task`; it is not substituted for the winner. Cleanup from a
   child can be attached to that child's outcome before the scope merges it.
   Scope-drain errors attach under the scheduler's cleanup rules. Tickets
   returning expected errors are values and do not themselves cancel siblings.

## Effects, outputs, limits and cleanup

- Pure computation may continue past a candidate only while it has no
  observable effect and cannot affect the reference outcome. Generated
  instructions must be defined even on lanes destined to fail; do not
  issue invalid accesses, hardware traps or IR undefined behavior. Stage
  writes to private scratch or outputs and publish only after the winning
  status, required cleanup, and enclosing checks are known. Scratch size,
  allocation, fuel, instrumentation and cancellation are observable when
  enabled. Preserve the metered/recorded behavior or disable speculation
  where it would change it. Do not run untaken branch work if it cannot be
  masked or otherwise proven unobservable.
- Gate every next ordinary host call, effect, externally visible store, and
  ownership handoff on success of its required predecessor. On a checked
  failure stop later ordinary effects in that chain. In a task scope, stop
  other tasks at their cancellation boundaries according to the schedule;
  in-flight provider calls may finish. Required cleanup is allowed to run and
  deliberately bypasses normal cooperative cancellation checks. Neither
  committed effects nor partial provider output are rolled back. Preserve the
  provider's partial counts and actual committed prefix. A buffered language
  result, an ABI result buffer, and an effecting stdout/file sink are distinct
  publication boundaries. For example, the Rust C array adapter writes
  caller result/handle storage only after successful private evaluation.
- The dense budgeted path checks shape/element arithmetic, then charges the
  requested live payload, then tries allocation, then performs element checks
  in the operation (`arrays/budget.rs`, `memory.rs`); input admission has its
  own checks. Preserve the enabled path's failure point and accounting unit:
  denied quota is `ResourceLimit` with requested/permitted in bytes when
  representable; fallible host reservation refusal is `HostAbort`. Element
  limits, checked overflows and bounds follow the specific operation mapping.
  A failed reservation drops its charge. Scalar `ExecutionLimits` instead
  meters source work and cumulative logical allocation/frame units
  (`work_steps` / `memory_units`), charging work first at step entry. Do not
  substitute physical bytes, scratch consumption, or elapsed time for those
  units. A lower primitive must not let a later arithmetic failure mask an
  earlier allocation denial, nor introduce a speculative denial that would
  win over earlier checked arithmetic.
- Register cleanup only on successful acquisition. Unwind nested scoped
  resources inside out. Join/quiesce pending operations before releasing their
  owner, **even when join fails**, and attempt release exactly once. For
  `withFile` and stream-file cleanup, a checked primary is preserved and
  cleanup failures append in encounter order. For a modeled I/O body `Err`,
  attach cleanup to its diagnostic while keeping the ordinary error payload.
  With an otherwise successful body, first cleanup failure determines the
  outcome (a modeled error or checked abort as appropriate), and later
  failures attach. A cancellation with no prior primary may expose cleanup
  failure. A failed acquisition has no cleanup of its own; outer owned
  resources still unwind.
- Task teardown is registry/scheduler ordered, not a generic global stack.
  Keep the distinct task owner, scope, receiver-queue, timer and nested group
  paths. `tasks/channels.rs` releases registered owner/scope files in reverse
  file acquisition order within that sweep; receiver exit drains queued files
  in queue encounter order. Preserve the join/release pair per removed entry.
  Do not infer a release just because a token was overwritten or collection
  storage was dropped. Do not reuse a resource while pending work owns it.

## Golden records

`tests/fixtures/native_cpu_failure_records.json` contains full serialized
Rust records. The executable `tests/native_cpu_failure_contract.rs` uses
scripted, CPU-only providers and asserts planned/reference agreement on
failures and effects before comparing goldens. Temp source paths are reduced
to their basename; other fields are exact.

| Record | Observable check |
|---|---|
| `competing_errors` | A strict first record field overflows before the next field divides by zero. Prior print is committed; later print and result never publish. |
| `partial_output` | A provider commits three bytes of its second print before aborting. Keep those bytes, the previous print, and the reported count; skip the next print. |
| `cleanup_failure` | Callback division by zero remains primary; pending join failure precedes release failure; acquisition/read/join/release each occur once. |
| `task_failure` | A started sibling's output stays committed, the scheduled failing child is identified, and the parked and pending siblings are canceled before their next effects/failures. |
| `helper_origins` | A failing nested helper shape guard keeps declaration, immediate call, witness and enclosing call. |
| `allocation_limit` | The required output allocation is denied (`32` requested, `16` permitted) before an `abs` overflow; input charge is released. |

```sh
cargo test --locked --no-default-features --test native_cpu_failure_contract \
  --test failure_order --test resources --test tasks --test execution_limits \
  --test array_helpers
```

This contract and fixtures are self-reviewed against the production code.
The goldens are oracle records for future backend comparisons; they do not
establish that either shared native backend can already reproduce them.
