# Native CPU call and data ABI v1 (bn-3xtz)

Adopt this internal profile for synchronous, first-order CPU bindings.
Apply the [lifetime rules](native-lifetimes.md) and the
[call-boundary measurements](../investigations/bn-2hn8.md).
It adapts the [foreign-interface design](expansion.md#foreign-interfaces)
and the [public C ABI prototype](ffi.md), with separate symbols and records.
The native ABI connects a generated CPU entry or approved runtime
helper to its synchronous caller. The production Rust interpreter remains the
behavioral reference. The fixture does not register an entry in Tessera.

## Target and negotiation

- V1 targets little-endian x86-64 GNU/Linux with the SysV C calling convention,
  64-bit pointers and `size_t`, 8-bit bytes, two's-complement `Int`, and IEEE
  binary32/binary64. No CUDA dependency, GPU pointers, Rust layout, C bitfields,
  Rust allocator handles, references, unwinding or serialization of addresses.
  Headers use fixed-width C integer fields; Rust mirrors them with `#[repr(C)]`
  and primitive fields. Layout assertions alone do not extend support to other
  ABIs. Call functions through matching C prototypes, including by-value
  `NcReply` return. On this target the 40-byte aggregate uses a hidden
  result pointer. Object emitters must account for that parameter or use
  a C adapter. Internal SSA functions may use a private calling convention
  behind that adapter. Keep reply storage disjoint from inputs and output.
- Resolve versioned symbols (suffix `_v1`) from one admitted loaded runtime.
  `nc_negotiate_v1(request, accessible)` returns zero or a transport detail;
  each generated entry also checks the prefix **before** reading argument or
  destination records. `accessible` is the size of actual readable request
  storage, separate from the request's claimed `size`. Require an aligned,
  readable 24-byte prefix. Accept `24 <= size <= accessible` and ignore the
  tail unless an admitted feature requires it in a later minor.
- Require `major == 1`, `minimum_minor <= supported_minor` (initially 0), and
  the declared endian and widths. A future minor can append fields; it must
  retain the meaning of the prefix and all existing required bits. The caller
  may offer a lower minimum only if it can use that older behavior. Require
  `NC_BASE`; reject unknown required bits, absent binding-required bits and
  nonzero reserved prefix bytes. `NC_ARRAY`, `NC_TEXT`, `NC_SCALAR` and
  `NC_OWNED_RESULT` are separate bits. Owned result mode requires its bit;
  base diagnostics may own a blob even without that bit. No implicit fallback
  or retry of a call that has already entered execution.
- The request prefix is 24 bytes (`required_features` at byte 16).
  Fixture wire layouts are published independently in
  [`native_call_v1.h`](../../tests/fixtures/native_cpu_abi/native_call_v1.h)
  and [`wire.rs`](../../tests/fixtures/native_cpu_abi/wire.rs). Entry argument
  records are fixed per checked signature, as shown by `NcFixtureArgs`.
  A future incompatible argument/layout change needs a distinct binding
  symbol; extending a request does not extend an entry's arguments.

## Call and data

The fixture demonstrates a generated call shape:

```c
NcReply nc_fixture_abs_v1(const void *request, uint64_t accessible,
                         const NcFixtureArgs *args, const NcDestination *destination);
```

One call passes the **whole typed buffer** or text span. Do not dispatch a
foreign call per element, perform implicit flattening/repacking, or expose an
inner-loop callback. Binding code may inline or dispatch prebuilt whole-buffer
helpers internally. Supported
initial bindings are synchronous with one flat result and a result layout
known from checked admission. Multiple independently owned results, ragged
layouts, resumable calls and dynamically sized output negotiation are separate
designs. An end-to-end binding that cannot represent a necessary value must
reject it before effects or use the Rust path at capability checking.

| Record | V1 rules |
|---|---|
| `NcScalar` (16 B) | `Int` is signed `i64` in all 64 bits; Boolean is exactly 0 or 1. F32 uses the low 32 bits with high bits zero; F64 uses all 64. Floating payloads are bit representations (use `memcpy` in C), including signed zero, with nonfinite values rejected at admission and publication under Tessera's finite policy. Other kinds reject. Reserved words are zero. |
| `NcArray` (160 B) | One backing pointer and initialized byte extent plus element kind, element offset, rank up to 8, extents and strides **in elements**. Element sizes/alignment are `Int` 8/8, `F32` 4/4, `F64` 8/8, Boolean 1/1 (each byte 0 or 1). Generated bindings constrain kind and required extents. The fixture admits I64. Unused extent/stride lanes are zero. |
| `NcText` (24 B) | Pointer, byte length and tag: `NC_UTF8` validates UTF-8, `NC_BYTES` does not. No implicit NUL; NUL is a valid interior byte in both. The caller must not use character count as byte extent. Ignore the pointer when length is zero. Reserved word is zero. |
| `NcDestination` (24 B) | `NC_INTO`: caller supplies writable capacity in bytes, aligned for the result element (scalar canonical bits use alignment 8; text/bytes use 1). Write only `result_len` bytes, leave the tail untouched. Zero capacity permits null only for a zero-byte result. `NC_OWNED`: caller supplies null and zero capacity; a successful reply hands back one opaque owner, including for a zero-byte result. Reserved word is zero. |

The ABI layout profile is **canonical row-major only**, narrower than Rust's
`ArrayView`. Check these conditions before dereferencing any array payload:

1. Validate kind, rank, zero unused lanes and width divisibility of the
   claimed backing byte extent. Check the product of `max(1, extent)`
   against the current CPU element limit (16,777,216), even on empty inputs.
2. Check canonical stride equality going right to left, starting with stride
   one; the stride to the left of a zero extent is zero. Rank zero describes
   one scalar. Empty layouts have no logical elements.
3. Check `offset + element_count <= backing_bytes / width` without overflow.
   Bound payload/capacity and address arithmetic by the applicable
   `isize::MAX`, check address interval end for wrap, and validate type
   alignment for nonempty byte ranges. Empty layouts allow offsets through
   one-past-end and do not dereference payloads. Canonical dense subviews may
   retain a nonzero offset. Noncanonical strides (including transposed,
   overlapping/broadcast or negative-stride layouts) require explicit
   logical-order materialization outside this ABI, or a transport rejection.
   Never reinterpret such backing as dense in physical order.
4. Check destination capacity and disallow overlaps of the **declared writable
   interval**, including its tail, with the request, argument records,
   destination record, and all borrowed backing intervals. Read-only inputs may
   alias. Then admit payload values and execute in production failure order.
   The static C type is not a substitute for checking numeric policies.

Illustrative vectors: a `2×3` I64 input needs `[3,1]`, 48 bytes, and
8-byte alignment; `[1,3]` for its transposed `3×2` view is rejected. An
offset-one view needs at least 56 initialized backing bytes. `2×0` has
canonical `[0,1]` and can use a null/zero backing. `rank=0` is **not** an
empty layout; it reads one aligned element. These are host pointers under a
trusted caller contract. Metadata validation cannot establish address
provenance, accessibility or initialization. The caller supplies real,
stable single-allocation extents and exclusive writable storage where used.
Neither reading a forged address nor passing a concurrent mutable alias is
supported. Use isolation at an untrusted boundary.

## Lifetime and publication

Arguments and metadata are read-only loans ending before the synchronous
return. No retention of their addresses by the entry, callbacks, registries
or background work. An owned result is independent of caller input; returning
a dense slice of borrowed input requires a materialized owned copy for this
boundary. Local unique staging and diagnostic data may use implementation
internals, but no scratch/borrowed pointer crosses the boundary. Where output
layout is derived from arguments, the caller already knows the shape/kind;
`result_len` gives the committed byte count. Stage privately and record
initialized members and release obligations. Validate final values, run
postconditions and finish mandatory cleanup before copying user bytes or
transferring a result handle. After the first caller-visible result store,
there must be no fallible operation that can change it to a failure.

`nc_blob_copy_v1(owner, data, capacity)` copies a live immutable result or
diagnostic without consuming the token, using the same size/alignment rules
(diagnostic alignment 1). `nc_blob_release_v1(owner)` consumes one token,
including empty owned results. Both are versioned symbol calls on the issuing
instance; use only nonzero tokens emitted by a successful negotiation plus
call. Zero, wrong-instance, unknown and released tokens are invalid. V1
tokens are opaque, not pointers or allocation credentials. Runtime-side
tokens must not be recycled while their instance can still be called. Each
instance owns and releases blobs using its own allocator. The host must not
mix tokens across instances or unload an instance with outstanding tokens.
The fixture uses one registry in one loaded instance; it detects unknown or
stale tokens there, not cross-instance misuse. Copy and release are serialized
with respect to the same owner; callers synchronize their output memory.

## Explicit status and no callback table

The 40-byte `NcReply` returns `code`, `detail`, `result_len`,
`result_owner`, `diagnostic_len`, and `diagnostic_owner`. Fields not listed
for a row are zero. Invalid combinations are protocol errors.

| `code` | Nonzero fields permitted |
|---|---|
| `NC_OK` (0) | `result_len` (can be zero), `result_owner` only for owned mode. |
| `NC_CHECKED` (1) | Nonempty `diagnostic_len` and nonzero `diagnostic_owner`. The blob owns one complete failure record, including cleanup. |
| `NC_ABI_ERROR` (2) | Nonzero `detail`: bad size, version, target, features, pointer metadata, layout, scalar/text value, overlap, or destination capacity. No result bytes or handles are published. |
| `NC_ABORT` (3) | `detail == NC_INTERNAL`: contained infrastructure failure or inability to publish a complete diagnostic. No result or diagnostic owner is published. Process death is a supervisor observation, not a returned reply. |

Fallible reservation denial for execution is a checked `host_abort`
diagnostic if a complete record can still be issued; a policy quota denial
is a checked `resource_limit`, with its original counts. Keep enough
diagnostic capacity to report those failures without making the denied
allocation a prerequisite for the diagnostic. The fixture injects refusal
only on the next reservation for the private output stage; it does not
exercise a process-wide out-of-memory condition.

Diagnostics are length-delimited UTF-8 JSON using the
[failure contract](native-cpu-failure-contract.md). Serialize the
`ExecutionFailure` object, preserving optional fields, exact counts,
declaration/call spans, ordered related spans and recursively ordered
cleanup. Decode counts as integers, not floating-point numbers. For an
original non-UTF-8 Unix source path, encode the span `file` field as
`{"unix_bytes":[...]}` with exact bytes; UTF-8 paths use a JSON string.
Do not silently truncate a diagnostic to fit an inline buffer. A consumer
can copy the diagnostics after the invocation and before releasing the token.
`NC_CHECKED` does not represent an ordinary language `Err` value. Initial
fixture result kinds do not include `Result`; a later generated binding
that supports it needs its own value encoding independent of transport status.
Blob operations return zero or a detail code directly; they do not create
another owned diagnostic on copy/release error.

There is **no callback table in v1**. A request has no callback pointer or
context, no callback bit is supported, and a binding requiring arbitrary
callbacks, asynchronous loans, provider grants or effectful cleanup across
an unknown foreign stack is not admitted under this ABI. Helpers exposed as
static, versioned runtime symbols are regular synchronous calls with their
own signature checks and lifetime rules. A future callback table needs a
separately negotiated feature and size/version prefix, explicit context owner,
thread/reentrancy rules, cancellation/join and close ordering, a status
mapping and a callback-after-close test. Do not put an unversioned function
pointer in a reserved byte field.

Catch Rust panics before returning over the foreign boundary when unwind is
enabled; foreign languages must similarly contain exceptions originating on
their side. The exported function signatures use the non-unwinding C
convention. No allocator or provider is assumed to survive arbitrary process
termination. Call precedence and effect-prefix behavior follow the failure
contract; all fixture entries are pure.

## Private object convention for both emitters

After admission, the launcher invokes a module-local kernel by dense
function ID. Use the same SysV signature for each defined function:

```c
uint32_t tessera_fn_0(const uint64_t *args, uint64_t *results,
                      uint64_t *failure);
```

Replace `0` with the decimal ID. External declarations use the admitted
runtime symbol with this signature. Only link one generated module per
executable in this profile. Word arrays are disjoint, aligned and sized
by the verified signature. Empty argument or result lists permit null.
Flatten in signature order: one canonical `NcScalar.bits` word per scalar,
two words per buffer (address of logical element zero, logical count).
Admission must reject counts above `i64::MAX` before publishing buffer
arguments or results, including helper-returned buffers. This keeps the
count nonnegative when decoded as the SSA `len` result; the profile's
backing-byte and element limits may be stricter.
Zero-length buffers permit address zero. Only pass validated, initialized
dense buffers. Stores require private writable staging. Keep roots live
through all uses; these words alone transfer no ownership.

Return 0 for success, writing all result words; return 1 for a checked
failure, writing three failure words `[site_id, has_lane, lane_bits]`.
Use zero-based module site IDs, `has_lane` 0 or 1 and signed i64 lane
bits (zero when absent). Failure storage is always provided. The caller
reads only the selected record. The launcher expands the site using module
metadata before publishing a diagnostic. Reject bindings that cannot
reconstruct the full failure contract. This private interface bypasses
neither admission nor output validation and has no external stability
guarantee.

## Independent fixture

`tests/native_cpu_call_abi.rs` builds the standalone
[`producer.rs`](../../tests/fixtures/native_cpu_abi/producer.rs) as a Rust
shared object, and independently compiles [`consumer.c`](../../tests/fixtures/native_cpu_abi/consumer.c)
with only the C header. The consumer asserts negotiation before
payload access, bad versions and sizes, layout vectors and alias rejection,
text/scalar validation, exact write ranges, stale tokens, and diagnostic
ownership. Its failure vectors force nonzero private initialization and
verify the stage is cleaned, caller bytes are untouched, and a second failure
does not overwrite the first diagnostic. It also injects staging reservation
refusal before computation and checks the independently owned diagnostic.
The Rust harness compares the copied arithmetic diagnostic to the production
interpreter's full record.

```sh
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features --test native_cpu_call_abi
```

The fixture is evidence for the declared target and exercised
features; it does not test newly generated backends, a distributed loader,
callback support, or untrusted native callers.
