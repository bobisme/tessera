# Native CPU lifetime rules

Apply these constraints to the native compiler trial. See the
[owner inventory](native-cpu-ownership-inventory.md) and
[failure contract](native-cpu-failure-contract.md) for the existing behavior.

1. **Borrowed** values carry an owner identity and an upper bound on
   lifetime. Read-only input loans expire at call return. Borrowed slices
   retain offset and layout evidence, including empty and overlapping
   slices. A loan may cross a synchronous call if the callee cannot store
   it. Suspension, unknown callbacks and foreign handoff require promotion
   to a validated owner or rejection. Never promote a scoped file loan.
2. **Local unique** buffers have one destruction obligation. A last use
   can transfer it to the next value only for full, contiguous, compatible
   storage with no surviving reader on any successor. Prove disjoint reads
   and writes within the operation or stage privately. Require actual
   uniqueness for imported shared storage. Unknown aliasing disables reuse.
   Keep a separate charge for each allocation, carried with its owner.
3. **Shared immutable** buffers have one release per acquired reference.
   An escaping result, captured value, live inspection snapshot or tape
   holds a root. Share the original allocation for slices; `compact` copies
   logical cells into a new owner. Preserve resource limits and observable
   identity. Use thread-safe retains for owners visible to other workers;
   send a unique owner only by explicit transfer. Task-local state and
   affine tokens stay under their existing registry rules.
4. **Bounded scratch** is an optional implementation of local storage for
   temporaries whose lifetimes end together. Size it with checked arithmetic
   under a per-invocation cap. Reset after all users and destructors finish,
   including on failure. No arena pointer crosses a return or suspension.
   Prefer individually owned storage when escape is possible. The measured
   eager three-buffer region does not justify a general arena allocator.

## Control flow and cleanup examples

* A join takes exactly the selected predecessor's owned argument. Transfer
  consumes the source. Release any other live local obligations on that edge.
  The untaken branch never acquires or releases a value.
* Pass an owner to a join as a block parameter only if some arm updated or
  took it. Every edge then moves it, so its old name is dead after the join.
  An owner that no arm touched dominates the join and keeps its name. A loop
  passes only its own state, because its body may not take an older owner.
  Each backedge transfers the next state once; exit transfers or releases the
  final one. Reject a backedge whose live owners differ from those at entry,
  or that carries a loan to iteration scratch.
* Failures share their cleanup. `unwind` writes the diagnostic and enters a
  chain of blocks that release one owner each, newest first, and end in
  `resume`. Failures whose live owners start alike meet in the same blocks, so
  code grows with failures plus owners, not with their product (`bn-2f6o`).
* On partial construction, track the initialized prefix and registered
  obligations. Destroy ordinary initialized members in reverse construction
  order only where that preserves reference behavior. Release backing once.
  Registry, scheduler and provider rules take precedence. Preserve primary
  and cleanup failures as specified by the failure contract and never publish
  a partially written result.
* On cancellation, stop new effects, drain or join pending users and then
  release their roots. Retain values needed by a suspended frame and its
  cleanup actions. A queued owner moves to the consumer or is released on
  queue destruction; an unsuccessful send returns the original obligation.
* A finite recursive tree can share leaves. Release each retained edge once
  and bound traversal stack use. Do not admit strong ownership cycles:
  reject recursive closure environments, mutable container backedges and
  unmodeled foreign cycles during capability checking. A tracing collector
  requires a separate use case, cost study and review.

The verifier must track live roots, moves, access proofs and cleanup on
both ordinary and exceptional edges. At opaque calls assume all declared
escapes are possible. If a required invariant is unavailable, copy when
semantically permitted or reject the lowering before effects. Scratch,
promotion, copies and reuse must preserve observable allocation failures,
metering and resource limits. Policy may select the Rust reference before
execution. Never retry after effects have started. Conformance
tests must include one negative mutation for each rule above. These are
implementation requirements; the Rust microbenchmarks do not prove them.
