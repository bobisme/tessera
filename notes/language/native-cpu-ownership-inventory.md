# Native CPU ownership inventory (bn-1wtf)

The production Rust interpreter is the behavioral reference. This inventory
records its roots and escape routes. It does not select a native allocation,
reference-counting, lifetime inference, or reclamation policy.

| Object | Current owner and escape route | End of lifetime |
|---|---|---|
| Dense CPU payload | `Tensor<T>` wraps `ArrayView<T>` (`src/composite/arrays/runtime.rs`); the view owns an `Arc<Vec<T>>`. Flat host slice inputs are admitted into owned payloads. Grouped view inputs can share a caller's backing. Plain evaluation keeps a slot vector; recorded array metadata does not own it. | Last owning view; ordinary Rust scope exit drops execution slots including on checked failure. Returned owning views can outlive the program, invocation, and input. Rendered results own text, not array backing. |
| Dense view | `src/array_view.rs` keeps owner, element offset, shape, element strides, length and density. Clone, slice, transpose, and dense reshape retain the same owner; a non-dense reshape and `compact` materialize in logical row-major order. Even an empty view can retain its original owner. | Drop its owner reference. The typed view is immutable; views sharing any part of a buffer must still read their original values after unrelated operations. |
| Budgeted CPU payload | `src/composite/arrays/budget.rs` pairs the tensor with a `Lease` (`src/memory.rs`), an `Rc` reference to one charge. Aliases retain both; observing a view can also share the tensor independently. Budgeted public entrypoints render and return text. | Last lease returns the charge. Existing optional unary reuse checks planned last use, full contiguous layout, exclusive lease, and actual payload uniqueness. Arithmetic failure midway may discard a partially overwritten **private** payload, with no published result. No native reuse policy follows from this example. |
| Scalar and aggregate data | `Scalar` in `src/composite/scalars/runtime.rs`: immediate numbers/bools/runes copy; strings, bytes, sequences, scalar-plan dense cells and shapes, products, variants, maps, sets, and Result/Option payloads can retain shared allocations. Product/variant/collection values recursively retain their members. Scalar-plan dense cells are not the homogeneous `ArrayView<T>` representation. | Last value alias; slots, parked frames, queues, and result values can each hold roots. Scalar logical `memory_units` is a cumulative meter, not evidence of retained bytes or frees. |
| Callbacks and streams | Ordinary named, partial and lexical callbacks are resolved into regions by the scalar planner; do not treat a returned source-level callback as proof of an exported callable ABI. `src/composite/scalars/streams.rs` has a genuine deferred runtime callback with a region and owned captured `Scalar`s. Internal clones of a `Stream` share a move cell, not a duplicable producer. Taking it moves the continuation; pulling a file stream acquires a local provider cursor on demand. | Unconsumed continuation drops at the last cell root. A taken producer and captures drop on end, error, cancellation or abandonment. The active consumer explicitly joins and releases an acquired cursor on bounded collection exit, even when a pull failed. Capture retention is distinct from permitting a scoped loan to escape. |
| Scoped and affine files | Scoped loans select a single `Box<dyn ScopedFile>` in `Evaluation.files`; helper loans do not own or duplicate it. The distinct task `OwnedFile(id, version)` token names the file registry in `tasks/channels.rs`; the registry checks owner and version. `fileChannel` can transfer ownership, including to the queue; an unsuccessful send returns its unsent value. | Scoped owner joins pending work then consumes the file in release. Task termination, receiver exit and scope teardown remove registered files before joining and releasing them once. Failed acquisition never creates a resource entry. Cloning an internal token does not create another resource or extend the scope. |
| Other handles | Network handles name binding-owned socket entries and are subject to owner/scope checks; task tickets and channel endpoints name scheduler/queue entries, not owning pointers (`src/modules/provider/network.rs`, `src/task/scope.rs`, `src/composite/scalars/tasks/channels.rs`). A task join takes its result from the finished child. | Explicit operations or owner teardown retire entries. Canceled tasks drain outstanding timers, frames, and resources; task and scope exits close their registered sockets. Ordered invocation boundaries clear invocation socket state. Endpoint/ticket copies cannot make an out-of-scope handle usable. |
| Cross-task captures | `task_captures` finds referenced slots; spawn clones values into a sparse `Frame` (`tasks.rs`, `tasks/frames.rs`). Resume drains the saved values into execution slots; suspension keeps live values and control/cursor state for retry or resume. A finished child may retain its result until join or scope exit. Pure `parMap` workers also hold their captures through completion. | Completion, cancellation drain, or scope exit drops each frame/result root. Ordinary owned values can cross the task boundary; scoped loans cannot and direct owned-file capture is rejected. Receiver capture is an assignment to one child, not an independent second receiver. File transfers use the explicit channel path. |
| Reverse-mode tape and adjoints | `src/composite/arrays/reverse.rs` borrows forward slots for the reverse pass and owns adjoint accumulators; pullbacks read stored primal values and propagate along graph edges. Grouped gradient outputs own their returned leaves. Tie-by-declaration controls accumulation, independent of physical alias identity. | Keep every required primal readable through its last pullback. Intermediate slots/adjoints drop on failure or completion; returned gradients may survive both. Do not recycle primal storage based solely on forward last use. |
| Optimizer and inspection snapshots | `groups/adamw.rs` owns weights and both moments; borrowed moment slices cannot escape the borrow, cloned weight views can retain old backing, and checkpoints own copied bit patterns. Step/restore stage replacement state before commit. Array inspection reads the slot vector and produces owned text/JSON; `ArrayRecorder` captures bounded metadata only. Scalar observation captures/messages should distinguish owned serialized data from live handles. | Previously retained weight views drop independently of the optimized state. Failed staging drops replacements without changing committed weights, moments, or step. Dropping a materialized inspection snapshot releases its own data; it does not close execution resources. |
| C array ABI result | Existing `src/abi/exports/arrays.rs` has a distinct owned-result registry; its handle owns a flat materialized result until explicit release. The caller-buffer API stages output privately before copying. | Release through the exported API, not Rust `ArrayView` destruction on the caller's side. An error cannot transfer an uninitialized handle or a partial result. This ABI is a reference entrypoint, not the shared native runtime design. |

## Lowering checks

- Enumerate roots across calls, selected branches, suspension, joins, tape use,
  result handoff and diagnostics. Mark borrowed values with their owning region
  or invocation. An escaping view must retain its allocation (or own a copy)
  before its producing slots unwind. Never export a pointer into a dead frame.
- Match source layout rules before dereferencing: equal rank; rank zero denotes
  one element; an empty layout reaches none and allows offset through one past
  the end. Check the products of nonzero extents even with an empty axis,
  maximum reachable element, element-to-byte conversion, alignment and
  initialized length. `validate_layout` checks metadata against a supplied
  length; it cannot validate raw pointer provenance. Broadcast zero strides and
  overlapping immutable views are valid, but neither implies a writable
  contiguous destination. Negative strides and layouts whose checked products
  exceed the element limit are unsupported. The Rust flat output-view adapter
  also rejects nested structured results; use the structured value path.
- On partial failure, output staging is not a result or a resource transfer.
  Keep cleanup duties live across the failure edge, then retire each registered
  owner exactly once; see [failure contract](native-cpu-failure-contract.md).
  A native implementation that lacks an owner/cleanup model for a value kind
  must keep the Rust path or reject it at capability checking before execution.
  This includes device transfers, externally rooted provider resources,
  suspending tasks and foreign-held values unless their boundaries are modeled.
- Supported source construction has no general mutable reference, recursive
  closure slot, or queue message containing a task/stream handle. Regular
  aggregate and callback capture edges point to already constructed values.
  **Cycle audit hotspots:** the internal `Stream` move cell can own captures and
  unfold state, and the internal JSON `AppendBuffer` has mutable `Arc` storage
  containing `Scalar`s. The latter's `push` does not perform a cycle check; an
  unchecked helper able to insert a value retaining the same storage could
  create a strong cycle. Likewise reintroducing a stream handle into its own
  producer/continuation or storing strong frame-to-scope backlinks can create
  cycles when bypassing current construction boundaries. These are representation
  hazards, not demonstrated source-level leaks. Do not admit such edges
  through a new generic native helper or ABI without a separate ownership design.

## Executable reference examples

`tests/native_cpu_ownership_contract.rs` covers escaping overlapping outputs
and a compact copy, deferred stream and parked task captures, and checked
failure unwinding private payload/lease state with a live alias. The existing
`array_view` tests use a weak owner to prove the final pending holder releases
it; `resources` tests cover early affine failure, cancellation, and queue
ownership; `parameter_groups` covers retained weights and failed step/restore.

```sh
cargo test --locked --no-default-features --test native_cpu_ownership_contract \
  --test array_view --test memory --test resources --test parameter_groups
```

CPU-only reference scope; device lifetime and resource/ABI design require their
own validation. Inventory is self-reviewed against the cited code and tests.
