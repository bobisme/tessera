# Native executable conformance fixture

`native_conformance.json` contains authored sources, command-line shapes,
frozen failure traces, and explicit build refusals. Each admitted case runs
from identical source and input in the interpreter, production Rust, Cranelift
and LLVM. The gate compares exit codes, exact stdout and full structured
diagnostics (JSON object key order is immaterial). Already-tracked stock Rust
diagnostic differences are exact expected JSON under `bn-2sq4`; a change or
resolution fails the gate.

Seed 734 generates the original scalar, vector, array and matrix inputs,
plus varied array lengths and rectangular and empty matrix dimensions. Text
covers the eight original `text.tes` rows, embedded NUL, malformed UTF-8 and
JSON, owned Unicode slices, checked byte boundaries, and split counts.
Frozen failure traces assert the selected
operation, source span and any reported logical index when failures compete.
The interpreter and stock Rust additionally verify exact effect output up
to the first failure, including the call span and missing-provider case.
The explicit Cranelift and LLVM builds must refuse these same effectful
sources and the separate `toByte` control without publishing an executable.

Run on x86-64 GNU/Linux with Rust, C toolchain, clang 23 and the Cranelift
feature installed. Both emitters are required; a missing clang is a failure:

```sh
CARGO_PROFILE_DEV_DEBUG=0 CUDA_VISIBLE_DEVICES= \
  TESSERA_CONFORMANCE_TOOL_RECORD="$PWD/native-conformance-tools.json" \
  TESSERA_CONFORMANCE_FIXTURE_RECORD="$PWD/native-conformance-fixtures.json" \
  taskset -c 0-5,7-37,39-63 cargo test --locked \
  --no-default-features --features native-cranelift -j4 \
  --test native_conformance -- --nocapture
```

Adjust the affinity mask for other hosts. To replay the expanded inputs
without regenerating them, set `TESSERA_CONFORMANCE_REPLAY` to the recorded
fixture file on a rerun of the same test. The record includes source,
arguments, raw bytes (as arrays where necessary), generator seed, exact
failure traces and refusal reasons.

The [GitHub Actions job](../../.github/workflows/native-conformance.yml) uses
Ubuntu 24.04, Rust 1.100.1, clang 23 and the locked Cargo dependencies. It
uploads expanded fixtures, exact local tool versions and the test log,
including on test failure. The gate qualifies the admitted cases in that
record; native ordered effects remain outside its admitted set.
