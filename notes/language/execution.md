# Execution, failure and ownership

Proposed semantics for control flow (`bn-2znc`), errors (`bn-34la`),
capabilities (`bn-3j80`), storage (`bn-67v7`) and resources (`bn-1b3n`).
Except where marked implemented, the examples describe future Tessera.

## Control flow

```tessera
reciprocalOrZero(x) ← if x = 0 then 0.0 else 1.0 ÷ x

type Outcome ← Found(Int) | Missing
main(n) : Int → Int ←
  match if n = 0 then Missing else Found(n)
    Found(x) → x
    Missing → 0
```

`if` requires one Boolean. Check both branches against a common result
type but evaluate exactly one. `where(mask,a,b)` is an ordinary strict
array operation: both values are evaluated in source order. On input zero,
`reciprocalOrZero` succeeds; `where(x = 0, 0.0, 1.0 ÷ x)` fails. Do not
lower the former to the latter without proving speculation safe. `and`
and `or` short-circuit; mask operations are separate.

Evaluate a match subject once. Try patterns in source order. Bindings live
only in the selected arm and its guard. Require exhaustive variants,
Boolean and product patterns; guards do not count toward exhaustiveness.
Reject unreachable arms and repeated bindings. Integer ranges and opaque
types need a catch-all unless exhaustiveness is established. Adding a new
public variant can break downstream matches.

Scalar `if` and `match` run in the current interpreter. See
[match patterns](../../TYPES.md#match-patterns) for supported domains and
syntax.

Initially reject recursive call cycles with their call paths, as the
current graph expansion requires. Use folds or an explicit work stack
for parsers. A later runtime may admit annotated first-order recursion
with a depth budget; a termination argument is separate from a depth
limit. Neither a successful sample nor a time limit proves termination.

### State transitions

```tessera
advance(total, item) ← total + item
total(xs) ← xs → fold(advance, 0)
prefixes(xs) ← xs → scan(advance, 0)
```

`fold(step,init,xs)` traverses logical order and calls `step(state,item)`.
The state type is invariant. `scan` returns successive states excluding
the seed. On `[2,3]` expect `5` and `[2,5]`; on `[]` expect `0` and
`[]`. A checked fold stops at its first failure. `tryFold` stops on `Err`
too (proposed). Use `foldWhile` with `Continue(state)` or `Stop(state)` for early
success. `iterate(step,n,state)` requires a nonnegative count and returns
the final state. `for x in xs` executes a `Unit` body sequentially.
General mutation and unbounded implicit fixed-point iteration are deferred.

The CPU interpreter implements these ordered operations with named,
lexically scoped or partially applied callbacks, `Seq` and leading-axis
dense array traversal.
See the [guide](../../GUIDE.md#traverse-and-update-state-in-order) for the
execution syntax and plan display.

Arrays and sequences are strict. `Stream T E` is an explicit, single-use
producer with item type `T`, expected error type `E` and latent effects.
The internal pull operation returns a result containing either
end or one element and the continuation. Each downstream request advances
at most as far as needed. `takeUpTo(0,stream)` issues no reads; taking two
from `[1,2,failing third read]` succeeds without forcing the error. This
differs from checked `take` on a short array. Dropping the continuation
releases it through the owning scope. No implicit memoization, speculative
prefetch or second traversal of a file stream. Require an explicit bound
to collect an unknown-length stream. Blocking and cancellation points are
part of the producer interface. See the [stream operations](../../TYPES.md#single-use-streams).
The scalar interpreter checks the provider's cooperative step boundary
before each pull and before each callback instruction. A synchronous host
call may block until its provider returns; stopping does not interrupt a
host call already in progress or undo effects that finished. There are no
outstanding speculative reads to join. The continuation owns its cleanup
across mapping and every successful pull. End, expected error, checked
failure, cooperative stop, and dropping the continuation all release it.
`parMap` callbacks cannot capture or operate on streams, even pure ones.
Collect a bounded prefix before running parallel work on its strict items.

## Error boundaries

The typed scalar interpreter implements the operations documented in
[Option and Result](../../TYPES.md#option-and-result).

Use `Option a = None | Some(a)` for ordinary absence and
`Result a e = Ok(a) | Err(e)` for expected failure with information.
Both are ordinary values. Ignoring a result requires explicit handling or
discard with a lint. Postfix `?` unwraps `Ok` or returns `Err` from the
nearest enclosing result-returning function or lambda. The return type
must admit the propagated error, including by membership in a closed
[`ErrorSet`](../../GUIDE.md#compose-and-handle-recoverable-errors). Use
`mapErr` for explicit conversion. No implicit conversion from `Option`.
`?` never catches a checked failure. A whole-body `← ?` remains a hole.

```tessera
type LoadError ← Read(IOError) | Decode(JsonError)

load(path) ←
  text ← readText(path) → mapErr(Read)
  value ← text?
  decodeJson(value) → mapErr(Decode)
```

Recover defaults only on the intended error. A missing optional config
may select defaults; a denied read or malformed file must stay visible.
An `Err` that the entry returns gives a nonzero exit and structured error.
Stable exported variants and fields form the API; localized OS strings
are display data. Adding a variant requires compatibility review.

| Case | Classification and action |
|---|---|
| Absent map key | `None`; no exceptional exit. |
| Invalid bytes, denied path, partial file write | `Err` with stable class and permitted position or count. |
| Checked overflow, bounds, nonfinite result | Execution failure at the operation. Use a named checked-to-result primitive where recovery is intended. |
| False precondition / postcondition | Caller / implementation violation, with declaration and invocation spans. A predicate that fails evaluation is reported separately. |
| Missing implementation | Static reachable-hole diagnostic; no host effects start. |
| Exceeded memory, step or depth quota | Resource limit with observed and permitted quantities where safe. A host abort may yield only an incomplete run. |
| Unsupported backend | Planning diagnostic before dispatch. Never silently change precision or target. |

`ensures` on a `Result` applies to the **returned variant**, including
`Err`. State success-specific guarantees by matching `Ok`; track vacuous
cases. Ordinary `Err` does not roll back prior effects. Specify transactions
explicitly. Check outer postconditions after scoped cleanup determines the
actual return value.

### Failure order

Sequence strict bindings, argument evaluations, field construction and
contract clauses in source order. Within a primitive use its documented
logical index order. If `sum xs` overflows before a later division by zero,
report overflow and do not attempt a following print. Compare optimization
against that outcome, including committed effects. A parallel kernel may
compute ahead only when later work has no observable effect and the same
first failure can be recovered. A single unordered failure flag cannot
justify a precise first index. Report the supported granularity or reject
that lowering when precision is required. Explicit approximate numerical
policies carry their own contract; preserve the [existing array rules](../../ARRAYS.md).

The CPU interpreter and emitted CPU kernels report the zero-based logical
index for dense elementwise arithmetic (in the result shape) and sums
(in the input). `sumAxis`
prioritizes the first failing output cell and then its first failing add;
the optimized dense reduction recovers that order on failure.
`tessera build --require-first-failure` rejects the current GPU targets
before code generation because their shared flag cannot identify that
first operation and index. See [GPU numerical choices](../../GPU.md#numerical-choices).

## Effects and authority

Use inferred sets of **possible** operational effects. Track checked
failure separately so a pure numeric helper can still overflow. Combine
effects by union over calls and reachable arms. A stated `effects` list
is an upper bound. An empty list requires purity. Interface output shows
inferred effects, declared bound and remaining callback variables.

```tessera
use std.fs (readText)

pub loadIf(enabled, path)
  effects
    fs.read
  ← if enabled then readText(path) else Ok("")
```

`loadIf` has `fs.read` even when one call passes false. Calling
`map(loadIf(true),paths)` instantiates the callback effect variable with
`fs.read`. Partial application itself only evaluates captured arguments.
`loadIf(readFlag(),path)` also has the effects of `readFlag`. Reject
an enclosing `effects` bound that omits them and show the import-to-call
chain. A sequential `map` may call effectful functions; parallel lifting
requires purity. Contracts and compile-time expressions require purity.
An unresolved callback cannot be assumed pure for optimization. Do not
common-subexpression eliminate reads or reorder them around failures.
The scalar interpreter implements ordered `map` on strict sequences and
vectors. Callback construction runs before iteration; invocation bodies
are separate regions in the plan and preflight checks their possible host
operations. `unfoldStream` and `mapStream` also use separate callback
regions, but construction does not select them. Source effect summaries
transfer their possible host effects to `takeUpTo`; cancellation alone
does not invoke a callback. Provider preflight remains conservative and
checks the host capabilities of linked callback regions before execution.

The current provider-backed scalar interpreter lowers strict steps and
inlined calls into success-dependent chains. Lazy regions get independent
chains entered by their control node; its successor waits for the selected
chain to finish. The [guide](../../GUIDE.md#inspect-possible-effects)
describes the provider API, preflight, run-wide grant intersection, explicit
CLI stdout and modeled I/O results. Virtual file keys are exact strings.
Monotonic time, wall time and timers have their own
[explicit grants](../../GUIDE.md#clocks-durations-and-deadlines).
On supported Linux kernels the Rust host can bind an already-authorized
directory handle. Text opens enforce containment, reject symlinks and
mount crossings, and are limited to regular files. Rename requires
write rights at both endpoints and is limited to direct children of the
root, where the kernel can act directly on the authorized directory
handle. Finer-grained delegation is future work.

The ordered interpreter also supports [scoped TCP and HTTP](../../GUIDE.md#bind-scoped-tcp-and-http)
when an embedder binds a transport. Run-owned handles close on exit,
and HTTP checks each redirect against the same authority ceilings.

### Enforcement

1. Describe possible effects before launch, including dynamic targets.
   A missing capability implementation is a setup error. A modeled
   denial is an ordinary operation result, so conditional programs can
   still run with a restrictive policy.
2. Intersect operator grants, package restrictions and delegated task
   permissions. Default to no ambient filesystem, network, environment,
   process or entropy grants. Bind CLI input and output streams explicitly
   in the launcher. Never infer authority from an import or annotation.
3. Check each operation at use. Anchor file operations to authorized
   directory handles, constrain resolution through the final open and
   reject escapes, including symlink races. Require both source and
   destination rights for rename. Fail closed on platforms unable to
   provide the promised restriction.
4. Network grants distinguish listen, connect, name resolution and
   destination. Recheck actual endpoint and every redirect, including
   changes of scheme or port. A grant for one host cannot authorize
   arbitrary redirects. No implicit shell invocation. Pass an explicit
   argument vector and environment for any future process operation.
5. Simulated runs use virtual providers only. Collector permissions are
   independent. Native code is a trust boundary: reject unapproved native
   calls in restricted mode. For untrusted agent code require OS isolation,
   quotas and a restricted host protocol; an effect checker alone cannot
   confine a native process. Treat compilation and package fetch as
   separate host operations.

Acceptance: run the same conditional helper with a denied path and false
flag (no access), true flag (`Err(Denied)`), simulated file (virtual text)
and imported callback under a pure bound (compile error). No test requires
real network access.

### Restricted scalar worker

[`run-restricted`](../../GUIDE.md#run-untrusted-scalar-code) launches the same
installed Tessera executable directly, with a cleared environment, a neutral
working directory and a private socket as input and output. The child loses
extra descriptors and installs Linux `no_new_privs`, resource ceilings and a
default-deny seccomp syscall filter before receiving source. The filter
allows only protocol reads and writes on their respective descriptors and a
small set of anonymous-memory, signal-return and exit operations. The worker
cannot open files, create sockets or subprocesses, or run a shell. Isolation
setup has no fallback.

Admission and execution are separate protocol phases. The worker acknowledges
isolation before reading a length-limited source frame and acknowledges
successful compilation and provider preflight before receiving the bounded
argument frame. It uses embedded standard-library modules and the scalar
interpreter. Compiler or interpreter output crosses back only as a single
bounded result or failure frame, with no callbacks for host operations.
Ordinary package fetch and native build remain separate commands.

The trusted launcher chooses and reads the two input files; the wall deadline
supervises the worker, not stalled I/O on the launcher's filesystem. Per-worker
limits are not a service-wide concurrency budget. The protocol is local to
the executable and does not expose full source spans or interpreter warnings.
The Rust runtime initializes its internal hash table seed before confinement;
source and arguments arrive afterward, and the worker cannot request entropy
after the filter is installed.

## Memory and differentiation

Immutable values have value semantics. Scalars copy; arrays and large
records may share backing storage. Represent a view by owner, element
type, offset, extents and strides. Validate reachable addresses with
checked arithmetic, including empty axes. Retain owners while slices,
closures, gradient tapes, pending kernels or inspection snapshots refer
to them. `compact` explicitly copies a small retained view out of a large
backing allocation. Do not promise zero-copy reshape of a transpose.

The CPU array runtime implements checked immutable host views, `sliceAxis`
and `compact`. Interpreter slots retain their backing storage through
inspection and the reverse pass. The Rust result-view API can also retain
an owner after evaluation returns; see [owning CPU views](../../ARRAYS.md#owning-cpu-views-from-rust).

Prefer static lifetime planning in dense graphs and reference counting
for escaping immutable data. No strong cycles of mutable containers,
self-referential closures or unrestricted interior mutation in the first
version. A recursive type can represent a finite tree without a cycle.
Defer tracing GC until cyclic values have a concrete use case.

**Reuse criterion:** the old value has no further observable reads,
layout and element type permit the new write, no unfinished operation
borrows it and failure leaves required prior state intact. A fold may
reuse its accumulator. A scan retaining every state cannot overwrite a
previous result. If `prefix` is a view of `x` captured in a closure,
`x + 1` must preserve the old prefix. On a 1,024-element F32 input a
second full buffer adds 4,096 bytes to the 4,096-byte live payload,
excluding metadata. Ten views of that owner do not count as ten copies.

Check element products, bytes, strides and addressability before allocation.
Track live and peak bytes separately for host, device, temporary workspace
and transfers. Charge each backing allocation once, including staging,
pending frees and allocator reservations where known. Reject a 6 KiB
payload budget for the two-buffer example before allocating the second.
`[2⁶²,4]` must fail checked element arithmetic. Distinguish budget denial
from host allocation failure. Inspection should explain why reuse failed.

`Budget::new(bytes).with_reuse()` lets the budgeted CPU interpreter
overwrite a private, full, contiguous host buffer at its last unary use.
Plain `Budget::new` keeps the allocation-by-allocation reference behavior.
`budget.report().reuse` counts successful overwrites, disabled decisions,
later reads (including returned fields), shared or pending owners and
incompatible layouts. Both the payload and its accounting lease must be
exclusive. A checked error discards the private buffer, including any
already updated elements. This permission never extends to caller slices
or live optimizer state. Compare `host.peak` with a fresh budget per run.

For example, for 1,024 F32 values, `a ← x → abs` followed by
`b ← a → sign` peaks at 4,096 payload bytes when returning `b`, or
8,192 when returning both `a` and `b`. With reuse disabled both executions
peak at 12,288. The `memory` integration tests check these byte counts
and the values of the retained fields.

For `fold` steps returning a freshly mapped sequence, the interpreter
keeps the current state readable while writing the next one. It can reuse
the sequence from two steps earlier if the length matches and no other
owner exists. A `scan` retains each prefix, so its outputs cannot be
overwritten. Reference, inspection and recording runs disable this
optimization. The host array budget above counts dense array payloads
only; sequence reuse is tested separately by counting actual overwrites.

The CPU host interface `Program::group_inputs` binds an `InputGroup`
record to a checked array entry. Declare each input exactly once by its
entry parameter name. For example, `first.weight → w1` and
`second.weight → w2` are two paths in one record. Supply values as
`ArrayRecord`s with shaped, row-major `TensorLeaf`s. Fields project by
full path; the two `weight` names live in separate scopes, and duplicates
within a scope are rejected. The record is structural: values carry no
nominal type or identity. The schema supplies declaration order and
maps fields to entry argument slots; value construction order does not
affect binding. Tensor extents must satisfy the array signature, including
equal occurrences of a symbolic axis. The existing flat APIs still
consume payloads in entry argument order.

On a grouped forward program, `.gradients("result", &[&["weights"]])`
selects the `weights` subtree for differentiation of the single scalar
output. A request may instead select several nonoverlapping paths.
Executing the request evaluates the forward graph once and runs one
reverse sweep for all selected floating leaves. The result contains
the loss and a pruned gradient record with the original paths, shapes
and precision. The request's `optimizer_slots()` lists those paths
and their original entry input indices in depth-first declaration
order. Leave metadata out of the selection; inputs that feed discrete
token IDs or labels are rejected if selected.

A parameter used twice, including through a local alias, accumulates
both contributions to one logical leaf. Two distinct parameters with
equal contents or shared physical storage remain distinct. Mapping one
input under multiple record paths is rejected. Use
`Program::group_inputs_with_ties` to declare distinct entry inputs as one
parameter. Their supplied shapes and logical values must agree exactly.
The earliest declared member represents the tie; selecting any member
returns that one canonical gradient, with every contribution accumulated
in the shared reverse sweep at the original precision.

The CPU `GroupedAdamW` owns one weight and two moments per selected
canonical leaf. It evaluates the grouped objective with caller-supplied
batch leaves and stages all replacements before committing weights,
moments and step together. Previously retained immutable views still read
the old values. Checkpoints preserve the bits of both floating
precisions, validate compatibility before restore, and leave batch
ownership with the caller. The CPU decoder regression compares the
grouped state against an independent flat AdamW oracle, including resume
and a numerical failure in the last slot. See
[grouped AdamW from Rust](../../ARRAYS.md#grouped-adamw-from-rust).

## Resources and durability

Separate values from owned handles. A handle is affine: move once, borrow
within a scope, no implicit duplication, hashing, serialization or capture
by an escaping closure. Provide higher-order `withFile` first; reserve
special syntax until ordinary callbacks prove inadequate.

```tessera
copyHeader(path) ←
  withFile(path, ReadOnly, file ↦ readUpTo(80, file))
```

In edition 1, import these operations from `std.fs`:

```tessera
use std.fs as fs
copyHeader(path) : String → Result Bytes IOError ←
  fs.withFile(path, ReadOnly, file ↦ fs.readUpTo(80, file))
```

`ReadOnly` is the supported mode. The callback receives a scoped loan,
and `readUpTo` advances its cursor by the number of bytes returned.
Zero bytes and end of file return empty `Bytes`; a negative count is a
checked precondition failure. The callback returns `Result T IOError`.
The loan may be used for repeated reads or passed to statically resolved
helpers in the scope. It cannot be moved into a value, stored in an
aggregate, or captured by a stream callback. `std.fs.streamFile` instead
starts with a path and a positive chunk size. During a bounded collection,
the moved continuation owns the file from its first pull until end, the
requested bound, or failure. Cleanup uses the same join-then-release
protocol as `withFile`. The interpreter requires a scoped-file
provider and the existing exact-key read grants. Both the virtual and
directory providers support scoped reads.
`withFile` accepts either a text key or an exact native `Path`. A `parMap`
callback cannot open or read a file or capture an existing file loan.

Acquire once. On normal return, `Err`, propagation, checked failure or
cooperative cancellation, stop new operations, cancel or join outstanding
work, release in reverse acquisition order exactly once. A failed acquire
does not register a release. Reject returning `file` or a stream borrowing
it. A delayed device transfer keeps its host buffer alive until completion.
No user code in a nondeterministic finalizer. Process death and hard abort
do not guarantee cleanup.

| Body | Release | Result |
|---|---|---|
| `Ok(x)` | succeeds | `Ok(x)` |
| `Ok(x)` | fails | release error |
| error or checked failure | fails | original class and location remain primary, ordered cleanup failures attached |
| nested acquire fails | outer release fails | acquisition primary, outer release secondary |

Providers that start pending operations quiesce them in `ScopedFile::join_pending`,
even when joining returns an error. `release` still runs. The interpreter
unwinds on cooperative cancellation reported at a provider step boundary
without passing cleanup through that cancellation check. `ExecutionFailure::cleanup()`
and the JSON `cleanup` array report secondary failures in encounter order.
Returning a modeled I/O error from `withFile` preserves its operation and
source span if it reaches the launcher; the Tessera `Err` payload remains
the modeled `IOError`.

`write` reports committed byte count; `writeAll` loops on progress,
reports short failure and rejects zero progress. Closing, flushing to the
OS and syncing for durability are separate. For replacement create an
exclusive temporary in the same directory, write all, sync file, close,
atomically rename and sync the directory where supported. Before rename
failure preserve the old file and attempt temporary cleanup. After rename,
a directory-sync error means **commit durability unknown**; never claim
the old file is intact. Require explicit model support for atomic rename
and durability. Test every boundary with a restarted reader and distinguish
ordinary restart from power loss.

The Rust `modules::write_all` implementation reports the accepted byte
prefix on failure, separately from flush, sync and close. The ordered
interpreter exposes `std.fs.replaceFileAtomic(path, bytes)` through a
separately opted-in directory provider. Virtual text files do not claim
this capability. See the [command guide](../../GUIDE.md#write-all-bytes-or-replace-a-file-durably)
for the supported hosts and result semantics. The Linux boundary tests
exercise real staging files, rename and sync, and read back through a
new process after each injected failure. They do not cut power or
establish how a particular device honors flush barriers.
