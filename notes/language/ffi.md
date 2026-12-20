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
types. The four validation functions return `TESSERA_ABI_OK` or a
`TESSERA_BAD_*` / `TESSERA_NONFINITE` code; these transport results are
separate from the tags of `TesseraAbiStatus`.

- **Negotiate:** Initialize a `TesseraAbiDescriptor` using
  `TESSERA_ABI_DESCRIPTOR_INIT(required_features)` and pass the actual
  accessible byte size. Pass the feature bit for each validator you use,
  or `TESSERA_FEATURES` for all v1 validators. Unsupported required bits,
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

This is a synchronous, trusted-native boundary: the caller supplies
readable initialized storage for each descriptor and nonempty payload,
keeps it stable until return, and provides the actual byte extent.
Negotiation and validation cannot establish that a native address is
safe. No payload is retained. Array descriptors, owned and borrowed
buffer calls, execution of Tessera entries, and native provider loading
are follow-up work. V1 has no callbacks.
