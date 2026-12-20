# C ABI v1

The prototype supports C11 consumers on little-endian x86-64 GNU/Linux
with 64-bit pointers and `size_t`. From the repository root:

```sh
cargo build --offline
target/debug/tessera abi header > target/debug/tessera_abi.h
cc -std=c11 -Wall -Wextra -Werror -pedantic -Itarget/debug \
  tests/fixtures/abi/consumer.c -Ltarget/debug -ltessera \
  -Wl,-rpath,"$PWD/target/debug" -o target/debug/abi-consumer
target/debug/abi-consumer
```

Use the CLI and shared library from the same build. Rust and C wire
records share a schema; the C header asserts the build's sizes, alignments
and offsets. Rust enums, strings, references and ownership are not wire
types. Negotiation and validation return `TESSERA_ABI_OK` or a transport
error code. Execution, copy-out, and release return `TesseraAbiStatus` by value.

- **Negotiate:** Initialize a `TesseraAbiDescriptor` using
  `TESSERA_ABI_DESCRIPTOR_INIT(required_features)` and pass the actual
  accessible byte size. Pass the feature bit for each validator you use,
  or `TESSERA_FEATURES` for all features in the current header. Unsupported required bits,
  nonzero reserved bytes, and a mismatched major, byte order or width
  are rejected. Larger descriptors can append fields; v1 checks the
  declared size against the accessible size and reads only its prefix.
  Each validator negotiates again before reading pointed-to payloads.
- **Scalars:** Use the declared `TESSERA_KIND_*` and clear `reserved`.
  Signed integers are sign-extended to 64 bits; unsigned integers are
  zero-extended. `Bool` is exactly 0 or 1. The validator checks these
  ranges and the kind against the signature's expected kind. `F32` uses
  the low 32 bits with the upper bits clear; `F64` uses all 64 bits.
  Obtain IEEE binary bits by copying the representation (for example,
  with `memcpy` in C). Integers and Bool use `TESSERA_POLICY_NONE`;
  Tessera's `F32` and `F64` use `TESSERA_POLICY_FINITE`.
  `TESSERA_POLICY_IEEE` also admits infinities and NaNs when explicitly
  permitted by the boundary's signature. Apply the same checks before
  accepting input and before handing off output.
- **Text:** Pass a pointer and an explicit byte length. UTF-8 must be
  well-formed; embedded NULs are legal. For empty text the pointer can
  be null. `TesseraAbiDiagnostic` similarly stores a length, with up to
  192 UTF-8 bytes. If truncated, set `truncated` to 1 and stop at the
  last complete code point that fits. Only the declared bytes are used.
- **Status:** `STATUS_OK` requires code zero and empty diagnostics and
  origins. `STATUS_ABI_ERROR` uses a transport error code.
  `STATUS_CHECKED_FAILURE` uses `TESSERA_FAILURE_*` codes mapped from
  `ExecutionFailure`; `STATUS_ERR` carries a binding-defined language
  error code. `declaration` and `call` each use a one-based line and
  zero-based half-open UTF-8 byte columns. Line zero means absent
  and requires zero columns and an empty file. Rust converts non-UTF-8
  file paths lossily before fitting them into the diagnostic field.

## Synchronous matrix entry

Request `TESSERA_FEATURE_ARRAY` for the array functions. `TesseraAbiArray`
contains a read-only data pointer, its accessible byte extent, an element
kind, rank, shape, and strides in elements. Rank can be at most
`TESSERA_ARRAY_RANK_MAX`; only the first `rank` entries in each array
are used. Rank zero describes one scalar. Use canonical row-major
strides: the last axis has stride one, and each preceding stride is the
product of the extents to its right. A `2 × 3` `F32` matrix needs strides
`[3, 1]` and at least 24 bytes; 20 bytes is rejected. A `2 × 0` matrix
uses `[0, 1]` and can pass a null pointer with zero bytes.
`tessera_abi_validate_array` validates descriptor metadata and bounds
without reading payload values. Use an explicit contiguous copy for a
transposed or strided input.

The library embeds one Tessera entry, `double(x) ← x + x`. It accepts
one finite `F32` matrix and runs the checked CPU array evaluator. Each
successful call produces an `F32` matrix with the input shape, in
row-major order.

- `tessera_abi_double_into` copies the result into a caller-owned,
  `float`-aligned output buffer. Pass the actual writable byte capacity;
  the function writes only the result bytes. For an empty result, a null
  pointer with zero capacity is accepted.
- `tessera_abi_double_owned` writes an opaque handle to a writable,
  `uint64_t`-aligned slot. `tessera_abi_owned_copy` copies its result
  into caller-owned storage using the same byte and alignment rules.
  Copying leaves the handle live. `tessera_abi_owned_release` frees
  the result with Tessera's allocator. Release once per successful call,
  including empty results. Released and unknown handles return
  `TESSERA_BAD_HANDLE`; stale handles are never recycled during a loaded
  library instance. Concurrent copies and releases of a handle are
  serialized. The caller synchronizes its own buffers and handle slots.
- A destination must not overlap the descriptor, array record, or input
  buffer for that call. On failure the caller's destination is untouched.
  Checked arithmetic errors retain their diagnostic status. Unwinding
  Rust panics are mapped to `TESSERA_FAILURE_HOST_ABORT`; process aborts,
  including an aborting allocator or panic configuration, cannot be
  caught. The ABI's output and handle reservations are fallible.

This is a synchronous, trusted-native boundary: the caller supplies
readable initialized metadata and input values, keeps them stable until
return, and provides the actual byte extent. Accepted writable ranges
must be valid for the declared capacity and belong to a single allocation.
Negotiation and validation cannot establish that a native address is
safe. No input payload or address is retained. General entry selection is
follow-up work. V1 has no callbacks.

## Imported wall-clock provider

Rust embedders can substitute one reviewed C provider for the ordered
interpreter's `std.time.wallNow`. Compile an x86-64 GNU/Linux shared
library against the generated header, exporting
`tessera_provider_wall_now_v1`. The adapter passes the ABI descriptor
with the scalar and status feature bits. Validate it before serving the
call. On success write one `TESSERA_KIND_I64` scalar containing Unix
nanoseconds, with zero reserved bits, and return `TESSERA_STATUS_OK`.
An invalid status or timestamp is a checked host failure. This operation
returns a `Timestamp` and has no language-level `Err` result.

Parse a TOML declaration with `tessera::abi::providers::WallImport::parse`:

```toml
abi_major = 1
symbol = "tessera_provider_wall_now_v1"
library_digest = "<64 hex digits: BLAKE3 of the shared library>"
effects = ["time.wall"]
lifetime = "call"
threading = "same_thread"
numeric = "unix_nanos_i64"
trust = "reviewed_native"
callbacks = false
simulation = "virtual_wall_v1" # or "unmodeled"
```

All fields are required. V1 admits only the contract above. The declaration
does not make the provider pure, and `time.wall` must still be allowed by
the operator, package and delegated grants at dispatch. The native loader
is an explicit, unsafe Rust embedding API. `NativeWallClock::load` takes
the parsed manifest, a host-selected library path and an independently
approved build key, which covers the adapter, Tessera build, manifest and
library digest. The host must review and trust the immutable library and
its loader dependencies; declaration and digest checks do not sandbox
native code. The library must not retain arguments or unwind through
the adapter. Loading and unloading must not perform application effects.
Tessera admits one live instance per library digest to
keep shared native state on the owning thread; the host must not call the
library outside this admission path. Packages, the standalone CLI and
restricted runs do not automatically load native providers.

To simulate the import, set `simulation::Config::wall_import` to the
validated declaration. `virtual_wall_v1` reads the world's virtual Unix
epoch plus its current tick and honors virtual wall corrections. An
unmodeled import fails preflight, even if a branch would skip its call.
Neither case opens the shared library. `World::wall_replay_key` extends an
embedder-supplied replay context (including source, input and world
configuration) with the admitted model and provider identity.

Run `cargo test --offline --test native_provider` to compile and load the
C fixture, exercise grant denial and ordered calls, and run the virtual
and unmodeled cases.
