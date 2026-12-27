# Native CPU backends

On x86-64 GNU/Linux, `tessera build` compiles with Cranelift, and `--release`
compiles with LLVM. Neither needs a Rust toolchain. A program that they cannot
compile, or an incompatible runtime package, fails the build; `tessera` never
changes to another backend by itself. `--backend rust` selects the older backend,
which writes Rust and runs `rustc`. On other platforms, such as ARM and macOS, a
plain build uses it until native builds are ported to them.

A package can name its backend in [`tessera.toml`](../../GUIDE.md#build-a-pure-application-for-the-cpu).
`--profile durable`, `simulation` and `replay`, training and CUDA targets always
use Rust.

## Release policy

Rust stays the reference implementation and the way to build what native
backends refuse. Retiring it is a separate decision. `bn-2wla1` lists what has to
work first.

Before a release, compiler maintainers must rerun the
[packaged coverage gate](../../tests/native_acceptance_inventory.md#per-row-cpu-backend-gate),
four-way conformance, and two [performance grids](../../performance/native-ir/protocol.md)
on the same candidate. The [first rollout report](../investigations/bn-5smc.md)
measured LLVM regressions on filtering and matrix multiplication. Distribution
maintainers must verify isolated build and execution, package skew, dependency
inventory and rollback on every platform with native builds.

Release maintainers should withdraw a native build if it changes
output, effect order, cleanup or failure provenance, admits an incompatible
package, or needs undeclared tools. Preserve the last verified executable
and rebuild explicitly with Rust. Keep Rust in CI as the reference.

## Scope and prerequisites

This workflow targets **x86-64 GNU/Linux**, with a baseline x86-64 CPU target.
The [capability matrix](capability-matrix.md) describes wider
language coverage; a program that the Rust backend accepts need not be accepted
by either native backend. The guide lists [what they refuse](../../GUIDE.md#what-native-builds-refuse),
and a test tries each example. The [clean deployment gate](native-clean-deployment-gate.md)
describes tested cases and limitations.

Build the compiler and runtime distribution with a current stable Rust/Cargo
toolchain, `cc`, `nm`, and the system linker and binutils. The Cranelift
emitter requires the Cargo feature `native-cranelift`; the LLVM emitter requires
a runtime package that includes the [LLVM helper](#build-the-llvm-helper).
Application builds with either backend need only `cc` and
a linker, or neither with [`--linker builtin`](#choose-the-linker): Tessera
writes the metadata object and checks the linked file itself, so they run
neither an assembler nor `readelf`. No CUDA toolkit is needed for
this CPU workflow. Cargo may need network access to fetch dependencies when
preparing the compiler; `--locked` uses the checked-in lockfile.

## Build the LLVM helper

`tessera build --release` compiles with LLVM. It takes longer to build than
Cranelift and gives faster programs, with the same results and failures.
`--backend llvm` is the same choice. Both write LLVM IR and run `tessera-llvm`, a
small program linked to one pinned LLVM release.

Tessera runs only the helper that belongs to it. It checks the SHA-256 that was
compiled in, and looks in these places, relative to its own file:

1. `tessera-llvm` in the same directory.
2. `../lib/tessera/KEY/tessera-llvm`, for an installation with `bin` and `lib`.
3. `target/tessera-llvm/KEY/tessera-llvm` in the checkout that it is in.

With `--runtime-dir` it uses the helper of that package instead. It does not
search `PATH`, and a helper that is missing, altered, killed or too slow fails
the build. It never falls back to clang or to Cranelift.

In a source checkout, build the helper once:

```sh
python3 runtime/native_llvm/build.py
```

This downloads an official LLVM release (1.2 GB) and some Ubuntu packages,
checks their SHA-256 digests, and links the helper into
`target/tessera-llvm/KEY/`. It needs Python 3, `tar` and `zstd`, but no LLVM or
clang. The key covers the script and the helper's source, so the helper is
rebuilt only when they change. A maw workspace uses the helper of the checkout
that contains it.

`cargo install` installs `tessera` alone. To use `--release` with it, copy the
helper beside it:

```sh
cp "$(python3 runtime/native_llvm/build.py)" ~/.cargo/bin/
```

The helper is made from pinned tools, so its digest is the same everywhere.
`runtime/native_llvm/helper.sha256` has it. Whoever changes the helper or its
build script writes the new digest there; a test compares them.

Tests and package writers also accept a helper from `TESSERA_LLVM_HELPER`.
Without a helper:

- `native-runtime-distribution` prints a note and writes a package without
  LLVM. `--backend llvm` with that package explains what is missing.
- Tests that need LLVM print `skipping LLVM` and the command above, then test
  the other backends.
- In CI, or with `TESSERA_REQUIRE_LLVM=1`, both are errors instead.

The helper needs glibc 2.34 or later, no more than the executables do. It always verifies the module that
Tessera wrote. Set `TESSERA_LLVM_VERIFY_EACH=1` on a build to verify it after
every LLVM pass as well; this looks for bugs in LLVM, does not change the
program and is much slower.

To check the helper against clang, build with `--clang`, which keeps the clang
of the same release. Set `TESSERA_LLVM_PARITY` to its path and run the library
tests: each object that they compile must equal the one from clang.

## Build with the runtime inside `tessera`

On x86-64 GNU/Linux, `tessera` contains the launchers. A native build needs
nothing else: no runtime package, C compiler, linker or Rust.

```sh
tessera build main.tes -o app
```

It always uses the [builtin linker](#choose-the-linker). `--release` also needs
the [LLVM helper](#build-the-llvm-helper). Only `--linker mold` and `system` need
a runtime package, named with `--runtime-dir` and `--runtime-requirement`. The
next section makes one.

To compile `tessera` itself, Cargo builds the launchers too. That needs `cc` and
GNU binutils, and access to crates.io the first time. It happens again only if
one of their sources changes. For quick work on other parts of the compiler,
`cargo build --no-default-features` leaves out native builds with Cranelift and
the launchers; `--no-default-features --features native-cranelift` leaves out
only the launchers, and native builds then need a package.

## Prepare a fresh local distribution

Run from the repository root. This creates a new temporary directory and does
not overwrite an existing runtime package or application. Retain the printed
path for later commands.

```sh
export WORK="$(mktemp -d)"
export CARGO_TARGET_DIR="$WORK/target"
CARGO_PROFILE_DEV_DEBUG=0 CUDA_VISIBLE_DEVICES= \
  cargo build --locked --no-default-features --features native-cranelift -j4 \
  --bin tessera --example native-runtime-distribution --example native-runtime-package
mkdir "$WORK/runtime"
"$CARGO_TARGET_DIR/debug/examples/native-runtime-distribution" \
  "$WORK/runtime" runtime/native_cpu/package_core_v1.c > "$WORK/requirement.json"
"$CARGO_TARGET_DIR/debug/examples/native-runtime-package" verify \
  "$WORK/runtime" "$WORK/requirement.json"
export TESSERA="$CARGO_TARGET_DIR/debug/tessera"
printf 'Work directory: %s\n' "$WORK"
```

This locally generated requirement is appropriate for this local demonstration,
where you trust the producer and directory. For a distributed package, obtain
the expected identity independently from the trusted distribution; copying it
from an untrusted manifest does not establish compatibility or authenticity.
Keep the package and requirement immutable while validating and linking. See
the [runtime package design](native-runtime-package.md) for identity, component
and trust limitations.

## Choose the linker

`--linker` selects what connects a program to its launcher:

- `builtin`, the default, runs no other program. The compiler finishes a
  [launcher image](native-runtime-package.md#launcher-images) itself, so a host
  needs no C compiler, linker, startup files or link libraries.
- `mold` requires [mold](https://github.com/rui314/mold). If `cc` cannot run it, the build fails and writes
  nothing.
- `system` uses the linker that `cc` uses by default.
- `auto` uses mold if `ld.mold` is on `PATH` and `cc` can run it, and otherwise
  the system linker. Without a runtime package it means `builtin`.

With `builtin`:

- The program runs with glibc 2.34 or later, whatever the build host has. It
  still needs `libc.so.6` and `libgcc_s.so.1`, and `libm.so.6` if it uses `exp`,
  `expf`, `logf` or `hypot`. The `hypot` of glibc 2.34 rounds some results differently from
  that of 2.36 and later, so the last digit of such an F64 may differ there.
- A program that calls C code other than Tessera's runtime is refused with a
  message that it needs `cc`. So is a package made before images existed. No
  other linker is tried.
- The file has the whole runtime and not only the functions that the program
  uses, so it is larger than with mold.

mold links a small program in about half the time. On a heavily overloaded
machine its slowest links can take longer than the system linker's.

The finished file appears at the output path all at once, and never replaces a
file there. A build that is killed leaves either nothing or the whole program
at that path. Like other compilers, a build does not wait for the disk: if the
machine loses power soon after it, the output can be missing, empty or
incomplete. A shell runs an empty one without an error. Delete it and build
again. Run `sync` after a build whose output must survive a power loss.

If mold runs but cannot link the program, the build fails with mold's message
in every mode; `auto` does not try the system linker. The success message and
the `linker` field of `--dependency-inventory` name the linker that was used.
Both give the same program behavior, but the files differ, and GNU ld lists
`ld-linux-x86-64.so.2` as a direct library where mold does not. Pass an explicit
choice where a build must be reproducible on another host.

## Look into a program with `--symbols`

A native program contains the runtime, but by default not what only debuggers and
profilers read about it. That saves 340 to 570 KB: a program that only computes is
about 330 KB instead of 720, one that prints 830 instead of 1,320, and one with
`http.get` 1,310 instead of 1,880 (`--linker builtin`).

| | Default | With `--symbols` |
|---|---|---|
| Names of the program's functions and of the runtime's interface (`nc_*`) | yes | yes |
| Names of the runtime's inner functions | no | yes |
| Unwind tables of the runtime | no | yes |
| Backtrace after a panic in the runtime | no | no |

**The program does the same either way:** output, failure messages, places, exit
status and `--json`. They come from the program's own metadata. Nothing in a
native program unwinds a stack.

```sh
tessera build main.tes -o app --release --symbols
perf record --call-graph=dwarf ./app
```

- `--symbols` works with both backends, with every `--linker`, with `--release`,
  and with or without a runtime package. The Rust backend refuses it.
- It covers the runtime. A program's own functions have names, but mostly no unwind
  tables: Cranelift writes none, and `--linker builtin` leaves out those of LLVM
  (`bn-3lop7`). So a debugger may not see past them.
- A panic in the runtime is a bug in Tessera. It prints its message and its place in
  the runtime's source, and ends the program with SIGABRT. `RUST_BACKTRACE=1` adds
  only the line that native programs print no backtrace.

## Build, inspect, compare

Create a small checked scalar program and compile it independently with both
backends. `--dependency-inventory` writes JSON to stdout; `--build-timings`
writes timing JSON to stderr. The SSA dump is a separate file. Do not mix these
paths with the output executable.

```sh
cat > "$WORK/main.tes" <<'TES'
main(x, y) : Int × Int → Int ← quotient(x, y)
TES
"$TESSERA" build "$WORK/main.tes" -o "$WORK/cranelift-app" \
  --backend cranelift --runtime-dir "$WORK/runtime" \
  --runtime-requirement "$WORK/requirement.json" \
  --dump-ssa "$WORK/program.ssa" --dependency-inventory --build-timings \
  > "$WORK/inventory.json" 2> "$WORK/timings.json"
"$TESSERA" build "$WORK/main.tes" -o "$WORK/llvm-app" \
  --backend llvm --runtime-dir "$WORK/runtime" \
  --runtime-requirement "$WORK/requirement.json"
printf '8 2\n' | "$WORK/cranelift-app"
printf '8 2\n' | "$WORK/llvm-app"
printf '8 2\n' | "$TESSERA" run "$WORK/main.tes"
cat "$WORK/inventory.json"
cat "$WORK/program.ssa"
```

The inventory reports the selected backend, target, launcher, runtime
components, ELF interpreter and direct system libraries observed on the build
host. It is not a recursive dependency closure or a guarantee of compatibility
with another machine. Runtime execution needs the artifact's loader and system
libraries; application builds need the compiler, runtime package and system
build tools. This example does not itself prove isolation; use the separate
clean deployment gate for that evidence.

A packaged executable that uses F64 `exp` dynamically imports glibc's
`exp` from `libm`, the same function the interpreter's `f64::exp` calls.
`softmax`, `attention` and `exp` use it; `layerNorm` imports `hypot` the same way,
and F32 `softmax`, `causalSoftmax` and `crossEntropy` import `expf` and `logf`.
Its results are bit-identical to the interpreter on the same host; no
host-independent `exp` is bundled in the runtime package. Only these
executables list `libm.so.6` in the dependency inventory.

On a failure, record the command, exit status, stderr (or use `--json` where
supported), source and input, backend, compiler revision, runtime requirement
and inventory. Avoid sharing sensitive input. Check the SSA dump and build
timings when generated; a failed build may not produce them. Compare with
`tessera run` and the Rust backend. For intermediate scalar values, see
[snapshot capture](../../runtime/native_cpu/launcher-v1.md#inspect-and-verify-a-scalar-artifact).

### Ordered stdout and stderr

A Cranelift or LLVM build of a program that performs effects or opens a task
scope uses the verified `native-provider-v1` launcher; every other program gets
the smaller `native-launcher-v1`. No option is needed. `--native-effects` still
asks for the first one, and refuses a program that does not need it. Grant `--stdout` and/or `--stderr`
when running the resulting executable; the flags do not override package
ceilings. For example, after staging the runtime above:

```sh
"$TESSERA" build tests/fixtures/first-failure-order.tes --only fields \
  --backend llvm --require-first-failure \
  --runtime-dir "$WORK/runtime" --runtime-requirement "$WORK/requirement.json" \
  --dependency-inventory -o "$WORK/ordered"
printf '9223372036854775807\n' | "$WORK/ordered" --stdout --json
```

This prints `committed`, reports the first overflow with its source and call
spans, and exits unsuccessfully. The later print does not run. The inventory
lists the required host effects. The CLI conformance test also runs the
fixture's `bindings`, `arguments`, and `pipeline` entries. File reads need
`--fs-root=DIR` and `--read=NAME`, `replaceFileAtomic` needs `--write=NAME`,
and command-line arguments need
`--args -- WORD...`, as with `tessera run`. Sockets need `--network` and a
`--net-listen` or `--net-connect` for each address, as in a stock program. See the
[provider profile](../../runtime/native_cpu/launcher-v1.md#ordered-streams-file-reads-and-arguments)
for other admitted operations and explicit refusals.

## Explicit rollback

Choose a **different output path** for the Rust build; do not replace a
deployed executable just to switch back. Neither the source nor already built
artifacts need to change:

```sh
sha256sum "$WORK/main.tes" "$WORK/cranelift-app" "$WORK/llvm-app" > "$WORK/before.sha256"
"$TESSERA" build "$WORK/main.tes" -o "$WORK/rust-app" --backend rust
printf '8 2\n' | "$WORK/rust-app"
sha256sum -c "$WORK/before.sha256"
```

When a native build refuses a program, the message has the line, the reason and,
if the Rust backend can translate the program, the command for it:

```text
app.tes:7: native builds do not support HTTP requests to a server ('get'). To build with Rust instead, which needs rustc: tessera build app.tes -o app --backend rust
```

To use Rust for every build of a package, write `backend = "rust"` under
`[build]` in its `tessera.toml`. Do not pass native-only runtime or SSA
options to this fallback. Returning to Rust requires `rustc` and its usual
toolchain; existing native executables remain separate artifacts with their
own runtime system-library requirements.
