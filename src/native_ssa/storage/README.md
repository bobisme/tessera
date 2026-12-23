# Native SSA storage verification

Use `module.verify()?.verify_storage(&contracts)` at a consumer that needs
storage evidence. `StorageVerified` borrows the checked SSA and the contracts.
Recheck both after changing a function, its IDs, or any helper binding. The
core `Verified` still certifies structure and types only.

Contracts annotate the storage meaning of calls and returns without changing
the instruction set. Each buffer input is a read-only loan, an exclusive loan
of private staging, or the owner consumed by an explicit release helper. An
external helper may also return text, rows or a word span that views a
`buffer<rows>` loan, or text and bytes that view each other. It may take a
unique owner if it returns a unique owner of the same type, which also holds
when the helper refuses. A
buffer input to a defined host-effect function can instead transfer a full
owner, including on a checked failure. A buffer result is a read-only view of
a designated input, or a full initialized owner with one release obligation.
For a defined function the verifier checks
owned results against all returns; it verifies loans by checking the body and
each call. Alias checks include call arguments that refer to the same root.

The worklist follows both branch arms, and takes the earliest block in reverse
postorder first, so that a block outside loops is visited once. An edge moves each owned argument into
its corresponding parameter exactly once, with parameters assigned in
parallel. Incoming paths must agree on the live obligations after rebinding;
borrow and bounds facts have to hold on every incoming path. Every cycle
contains an edge that goes backward in reverse postorder. Those edges may
only carry owners through block parameters and cannot carry live scratch.
An explicit release invalidates dependent views. When an edge moves an
owner, text and byte views of it follow it to its new name, since its storage does not
change; other views of a moved owner end there. Returns consume full owned
results, and neither a normal nor a checked failure exit can leave an
unconsumed obligation. `TryCall` can cross its implicit failure exit only
with owners explicitly transferred to the callee.

An entry-only `OptionalText` result pairs a UTF-8 lane with a Boolean result
index. Each return must prove that flag directly: `true` consumes a unique
owner, and `false` requires the non-owning `empty.text` value. The verifier
checks those transfers before the cleanup pass schedules releases of the
remaining owners. Text joins may combine immutable caller loans and empty
padding; that rule does not apply to views dependent on local ownership.
Several span results need no mode of their own: every lane is a full owner,
and a lowering copies the non-owning `EmptySpan` padding of an absent payload
into an empty one. `EmptyOwner` is a full owner of no storage, which a
lowering leaves where it moved an owner away.

Loads and stores need an index proven nonnegative and strictly below the
length of that exact buffer: a constant in a trusted fixed extent, or facts
from taken edges testing signed comparisons and `len`. These facts are lost
when their SSA values are rebound. A store also needs writable private
storage and no other available view of that root.

## Scope

Apply the [lifetime rules](../../../notes/language/native-lifetimes.md) and
the [native CPU call ABI](../../../notes/language/native-cpu-call-abi.md)
when admitting external declarations. The caller supplies checked dense,
initialized read loans and disjoint writable staging. External contracts
must describe the actual approved synchronous helper, including its
non-retention of loans, result layout and extent, independence of fresh
owners, and infallible release. SSA cannot verify a native pointer or enforce
an opaque helper's behavior. The private ABI's buffer words alone do not
transfer ownership. A consumer must realize the release and transfer
obligations with the matching runtime; the checker does not insert them.

The pass conservatively rejects ambiguous view joins, writes with a view
still available, and bounds that need arithmetic reasoning or propagation
through block parameters. It does not model retains of the same backing
allocation, partial initialization, fallible helpers with implicit exits,
callbacks, or asynchronous storage. ABI admission, diagnostic publication,
allocation charges, and cleanup failure ordering are separate from this
check. Lowerings outside this profile must use the production Rust path
before effects or reject before entry.

## Inserting cleanup

`cleanup::insert` accepts structurally verified SSA, storage contracts, a
list of approved release helpers, and the owners whose scopes end at
specified nonterminal blocks. When only one edge leaves a scope, the
lowerer splits it before calling the pass. At `Return`, `Fail` and
`FailLanes` the pass automatically releases the remaining owners in reverse
acquisition order, excluding explicit result transfers. The order follows owner moves through
block parameters. A helper returning several owners registers them in
result order; its admission contract must permit that order. A join with
different live owners or destruction orders
requires path-specific cleanup before the join. The pass inserts ordinary
SSA calls and verifies the resulting module again before emission.

Register a release obligation only on successful acquisition. With the
current SSA, an approved helper can return a checked status as a scalar;
the success branch then obtains the live handle. SSA buffer words only
describe initialized elements. A helper can keep the rest of a partially
initialized allocation in its private `Stage` or `Scratch`; releasing the
owner drops the allocation and its initialized prefix. The adapter publishes
wire results only once the kernel and required cleanup have completed.

The release helper interface consumes an owner infallibly. The three-word
private ABI failure record carries the primary site and lane. It has no
field for secondary cleanup diagnostics. A launcher that admits additional
fallible cleanup needs to collect those errors in encounter order and
delay publication; the generated-exit fixture exercises that rule with a
request-local sink. Generic fallible destruction and production packaging
of that sink are not part of the current release interface.

The generated fixture compiles LLVM at `-O0` and `-O3` and, with the
`native-cranelift` feature, Cranelift. It links each object to
the actual `owners.rs` runtime. It injects failure at each of three
reservations and two worker calls, while scratch is partially initialized.
On success and failure it checks destruction order and zero live bytes
before scope teardown. At two simultaneous 65,536-cell buffers the measured
peak is 1,048,576 payload bytes, matching the earlier two-buffer storage
experiment; the copy that escapes goes to an independent output budget.
