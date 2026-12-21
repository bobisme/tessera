# Precompiled native CPU scalar launcher

This launcher runs pure primitive scalar kernels under the private
`tessera_fn_N` ABI on x86-64 GNU/Linux. The scalar plan and production Rust
interpreter remain the oracle.

## Distribution and application build

From the repository root, build the CLI and stage a matching runtime:

```sh
CUDA_VISIBLE_DEVICES= CARGO_PROFILE_DEV_DEBUG=0 cargo build -j4 --locked \
  --no-default-features --features native-cranelift \
  --bin tessera --example native-runtime-distribution
stage=$(mktemp -d)
mkdir "$stage/runtime"
target/debug/examples/native-runtime-distribution \
  "$stage/runtime" runtime/native_cpu/package_core_v1.c > "$stage/requirement.json"
printf 'main(x) : Int → Int ← x + 1\n' > "$stage/main.tes"
```

Keep the requirement as trusted distribution configuration and pass it
separately from the runtime manifest. Use that same CLI and requirement for
application builds. Rust is the default backend. On GNU/Linux, the explicit
`cranelift` and `llvm` backends compile admitted scalar programs using the
prebuilt launcher. They require the system C toolchain and binutils; LLVM
also requires `clang-23`. Application builds do not need Rust or Cargo.

```sh
for backend in cranelift llvm; do
  target/debug/tessera build "$stage/main.tes" --backend "$backend" \
    --runtime-dir "$stage/runtime" --runtime-requirement "$stage/requirement.json" \
    --dump-ssa "$stage/$backend.ssa" --build-timings -o "$stage/$backend"
  printf '41\n' | "$stage/$backend"
done
target/debug/tessera build "$stage/main.tes" --backend rust \
  --build-timings -o "$stage/rust"
```

`--build-timings` emits a JSON record with stage durations in nanoseconds to
stderr on success. `--dump-ssa` creates a new file with the common verified
SSA. Use fresh dump and executable paths for each build. An unsupported plan
or unavailable selected backend fails without falling back to Rust.

The distribution builder uses these equivalent launcher build steps
(from `runtime/native_cpu`):

```sh
rustc --edition 2024 --crate-type staticlib \
  --target=x86_64-unknown-linux-gnu \
  -C panic=abort -C relocation-model=pic -C target-cpu=x86-64 -C lto=fat -O \
  launcher_v1.rs -o liblauncher-v1.a
cc -r -Wl,--gc-sections,-u,main -o launcher-v1.o liblauncher-v1.a
strip --strip-debug launcher-v1.o
```

Ship the relocatable object, not the intermediate archive. It contains the
Rust code and the needed standard-library objects, but uses the normal Linux
C startup, libc and toolchain unwind libraries when linked by `cc`. Associate
the launcher with its distribution compiler/runtime identity like other
runtime objects. It has no CUDA, Rust compiler or Cargo dependency at
application build or runtime.

Call `Linked::with_native_ssa_launcher` from the native build driver. The
callback receives the **same** verified module for object emission plus
`Launcher::assembly()`. Assemble that text with the ordinary system
assembler (`cc -c metadata.s -o metadata.o`); link the kernel, `metadata.o`,
and the distributed `launcher-v1.o` with the existing object linker.
There is no generated Rust/C code at application build:

```sh
cc -c metadata.s -o metadata.o
cc kernel.o metadata.o launcher-v1.o -o application
```

The metadata object defines a shim that tail-jumps to the verified dense
entry ID, plus an immutable table and its actual size. Use one generated
module and exactly one metadata object per executable. The private
`TSLAUN01` table includes argument and result kinds, stock scalar slot
counts, admission location and message prefix, and the complete structured
and plain diagnostics for every static site. It contains no assumptions
about Rust layout. The launcher validates its bounds, format and tags before
dispatch, checks the result word, and expands a valid checked failure using
the exact site record. Invalid status, lane or site values are infrastructure
failures. Code and metadata objects are trusted compiler outputs; table
validation is not a sandbox for arbitrary objects.

## Execution profile

`application [INPUT|-] [--max-memory=N] [--json]` accepts stock UTF-8
whitespace-separated scalar words, either from a file or stdin. Admission
checks arity before values and preserves stock parsing, finite-value checks,
signed zero, and Unicode whitespace behavior. The launcher formats one
scalar result using Rust's ordinary `Display`, adds the stock result wrapper
and newline, and only writes stdout after success. Failure exits 1, with
plain diagnostics or one structured failure on stderr. An optional
`--max-memory=N` charges the stock scalar slot table and argument vector
in `memory_units`, after parsing and before execution. Only the supported
allocation-free scalar plan subset can use this admission rule.

Limits of this implementation:

- Only linked pure plans with zero or more unrefined `Int`, `F32`, `Real`
  or `Bool` arguments and one primitive scalar result. The current typed
  native entry boundary rejects vectors, ranked arrays (including zero
  axes), text, JSON argument values, records, stream/task/effect calls and
  unsupported scalar operations before metadata emission. Empty stdin
  succeeds for zero-argument entries; a NUL in a numeric word is preserved
  and rejected by the stock scalar parser.
- Buffer signatures, foreign call tables, dynamic lanes/diagnostics and
  plans requiring warnings are not admitted. The runtime does not claim
  to replay stock source-step fuel, so `--max-work` and
  `--require-termination` are rejected before reading input.
- There is a launcher-specific **1 MiB** input byte cap, reported as an
  `input` resource failure on the first excess byte. Stock has no
  equivalent ingress cap for these entries. The private metadata size cap
  is 4 MiB. Ordinary backing reservation failure reports infrastructure
  failure; process-wide allocator abort is outside the checked contract.
- The executable is not the Tessera CLI: provider grants, inspection,
  tracing and the CLI's terminal decoration are outside the profile.

## Verification

Both emitters can be tested against real stock executables on a CPU-only
machine with clang 23 and a GNU/Linux assembler/linker:

```sh
CUDA_VISIBLE_DEVICES= cargo build --locked --no-default-features \
  --features native-cranelift -j4 --bin tessera
TESSERA_STOCK_EXE="$PWD/target/debug/tessera" CUDA_VISIBLE_DEVICES= \
  cargo test --locked --no-default-features --features native-cranelift -j4 \
  --lib native_ssa::launcher::tests
```

The test compiles the distribution launcher once before any application
build and then assembles metadata and links each kernel. It checks that the
stock `Matrix Int 2 0` identity succeeds on empty input while native
metadata generation refuses the array plan. Without `TESSERA_STOCK_EXE`,
it still compares the linked scalar executables against the production
Rust interpreter in-process.
