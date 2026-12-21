# Native SSA storage verification

Use `module.verify()?.verify_storage(&contracts)` at a consumer that needs
storage evidence. `StorageVerified` borrows the checked SSA and the contracts.
Recheck both after changing a function, its IDs, or any helper binding. The
core `Verified` still certifies structure and types only.

Contracts annotate the storage meaning of calls and returns without changing
the instruction set. Each buffer input is a read-only loan, an exclusive loan
of private staging, or the owner consumed by an explicit release helper. A
buffer result is a read-only view of a designated input, or a full initialized
owner with one release obligation. For a defined function the verifier checks
owned results against all returns; it verifies loans by checking the body and
each call. Alias checks include call arguments that refer to the same root.

The worklist follows both branch arms. An edge moves each owned argument into
its corresponding parameter exactly once, with parameters assigned in
parallel. Incoming paths must agree on the live obligations after rebinding;
borrow and bounds facts have to hold on every incoming path. Every cycle
contains an edge that goes backward in reverse postorder. Those edges may
only carry owners through block parameters and cannot carry live scratch.
An explicit release invalidates dependent views. Returns consume full owned
results, and neither a normal nor a checked failure exit can leave an
unconsumed obligation.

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
