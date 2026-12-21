# Native CPU buffer owners

`owners.rs` is a standalone `std` module for the v1 launcher and runtime.
Include the source in the prebuilt runtime crate, relative to that crate's
module file:

```rust
#[allow(dead_code)] // The launcher can use a subset of the buffer primitives.
#[path = "owners.rs"]
mod owners;
```

If the root is elsewhere, point `#[path]` at `runtime/native_cpu/owners.rs`
relative to that root, or copy the source alongside the packaged root and use
the declaration above. Compile it into the runtime once per target; generated
applications only link that runtime. Nothing in this module needs Tessera's
production crate, Cargo dependencies or CUDA.

## Launcher integration

1. **Negotiate and admit at the ABI adapter.** Match the wire kind to `T`,
   check unused lanes and disjoint destinations, then use `Borrowed::from_abi`
   under the adapter's read-only loan lifetime. It checks canonical strides,
   byte size, nonempty address alignment, offset, rank and checked bounds
   before creating a slice. It cannot prove raw pointer provenance. The
   adapter still owns value validation (finite floats, Boolean bytes, UTF-8),
   provenance attachment, error mapping, and token/status publication. The
   internal `Borrowed::from_slice`, `View::view` and slice operations accept
   checked noncanonical or overlapping read-only layouts; use `compact` if an
   export needs a contiguous representation.
2. **Stage output privately.** Use `Budget::new` and `Budget::stage<T>(shape)`.
   Safe producers use `push`. A verified kernel writing all its private
   output can use `spare_mut().as_mut_ptr()` and the **logical element count**
   in the private ABI word slots. Call `commit_prefix` only for initialized
   elements. A failed call can drop the stage directly; do not commit
   unverifiable bytes. All supported storage elements are `Copy` with no
   element destructor. Source/resource cleanup is charged to the caller's
   explicit lifetime obligations, not the elements.
3. **Publish after checks and cleanup.** Use `Stage::borrow` for copying a
   fully initialized into-buffer result. Use `Stage::freeze` for a retained or
   owned result; it has a fallible reference-count metadata allocation, so
   freeze before exposing a result or registering its token. A blob registry
   can hold the `View` until the adopted `nc_blob_release_v1` operation removes
   it; these Rust types are not wire records. Sharing via `try_retain` or a
   slice keeps one backing allocation live. For a borrowed result that needs
   its own owner, `compact` materializes logical order and retains no caller
   storage. An optional last-use `View::try_into_stage` requires a sole,
   contiguous, full-allocation owner **and** compiler proof that mutation and
   the changed allocation schedule are unobservable. A partially modified
   private stage may be discarded on failure.
4. **Map errors at the owning boundary.** ABI admission errors become
   transport details in the adapter. During execution `Quota` supplies
   observed/permitted payload bytes, `ElementLimit` supplies an observed count
   against `ELEMENT_LIMIT`, and `Allocation` is a host reservation refusal.
   The caller chooses the production operation/class/site and preserves
   cleanup and the source failure order. Physical allocators may abort the
   process; the module handles ordinary fallible reservation failures.

## Scratch and high-water evidence

Use `Budget::with_scratch` and `ScratchScope::stage` for private temporary
stages. These allocations are individually owned and bounded by the same
budget. Drop them at last use; Rust also drops them on ordinary early failure
or unwind. The higher-ranked closure prevents returning a `Scratch` or a
borrow into it. Do not retain scratch addresses in kernel words after the
synchronous call or carry scratch through suspension. If a value must escape
the scope, use an independently owned output stage or explicitly compact
the borrowed logical result under an appropriate budget.

The deterministic test alternates the two-allocation last-use path and a
failure after stage two, for 100 total requests at 65,536 I64 cells. Its peak is
1,048,576 payload bytes and live bytes return to zero after every request.
This matches the two-buffer reuse rows in
[`performance/native-ir/research/storage.txt`](../../performance/native-ir/research/storage.txt)
(`case-1ya`, `obs-257`). The eager three-buffer region used 1,572,864 bytes
even on failure, before adding any copy-out for escape. `Budget::usage`
counts requested payload bytes and successful payload allocations; the
allocation experiment's global allocator instrumentation includes metadata.
The byte comparison is about these payload cases, not allocator latency,
RSS, or a claim that every graph can reduce to two buffers. There is no
long-lived scratch arena or cache to reset.

CPU-only verification:

```sh
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features -j4 \
  --test native_cpu_owners --test native_cpu_scratch --test array_view --test memory
```
