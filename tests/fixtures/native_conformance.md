# Native executable conformance fixture

`native_conformance.json` contains authored sources, command-line shapes,
frozen failure traces, and explicit build refusals. Each admitted case runs
from identical source and input in the interpreter, Cranelift and LLVM, and in
production Rust if `TESSERA_TEST_RUST` is set. The gate compares exit codes,
exact stdout and full structured diagnostics (JSON object key order is
immaterial). All executables use the same comparison; there are no stock Rust
diagnostic exceptions.

### Stock Rust compatibility (`bn-2sq4`)

Rebuild a stock executable to get the aligned `--json` diagnostics. Tools
that consume the earlier JSON may see different messages and source fields:
vector sum, vector `take` bounds failures and array arithmetic now report
authored locations; invalid
vector words report the input line without a source declaration; unescaped
string controls and invalid surrogate pairs include a reason and byte
location; invalid UTF-8 in scalar stdin is a diagnostic
with no `operation`. The ordinary stderr text is unchanged for these cases.

Stock standalone scalar builds keep their existing rustc-only path and
runtime inventory. The standalone JSON lexer supplies the reason and
position itself. Other rejected JSON syntax can still produce the generic
argument-array diagnostic when the standalone parser has no matching detail.

### Run and replay

Seed 734 generates the original scalar, vector, array and matrix inputs,
plus varied array lengths and rectangular and empty matrix dimensions. Text
covers the eight original `text.tes` rows, embedded NUL, malformed UTF-8 and
JSON, owned Unicode slices, checked byte boundaries, and split counts.
The `vector-take` rows use the deployment fixture: an unselected
`frequencies` helper beside `take 3 → sum`. They cover short and empty
inputs, an exact-length prefix, overflow inside the prefix and ignored
overflowing elements after it. Chained, shared and zero-length takes cover
the prefix view. Reaching `frequencies` from `main` is a refusal control.
Frozen failure traces assert the selected
operation, source span and any reported logical index when failures compete.
The interpreter and stock Rust additionally verify exact effect output up
to the first failure, including the call span and missing-provider case.
The explicit Cranelift and LLVM builds must refuse these same effectful
sources and the separate `toU8` control without publishing an executable.

Run on x86-64 GNU/Linux with Rust, C toolchain, the
[LLVM helper](../../notes/language/native-backend-guide.md#build-the-llvm-helper)
and the Cranelift feature. `TESSERA_REQUIRE_LLVM=1` makes a missing helper a
failure, as it always is in CI:

```sh
TESSERA_REQUIRE_LLVM=1 CARGO_PROFILE_DEV_DEBUG=0 CUDA_VISIBLE_DEVICES= \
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
Ubuntu 24.04, Rust 1.100.1, the pinned LLVM helper and the locked Cargo dependencies. It
uploads expanded fixtures, exact local tool versions and the test log,
including on test failure. The gate qualifies the admitted cases in that
record; native ordered effects remain outside its admitted set.
