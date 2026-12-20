# Language capability matrix

The [seven-workload gate](programs.md#what-to-build-and-measure) uses this
probe with application fixtures and enforces expectations alongside the
runtime, proof and editor tests.

Run from the repository root with Python 3.11+ and a native Rust compiler:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2
cargo build --locked
python3 tests/capability_matrix.py > target/capability-matrix.json
```

Use `--fixture NAME` to rerun one row, `--manifest PATH` to supply another
fixture manifest (same schema as [`matrix.json`](../../tests/fixtures/backends/matrix.json)),
or `--bin PATH` to select a Tessera executable. Each row includes the entry
source and listed dependencies with their SHA-256 digests, input and dimensions,
and a cell for each tool, target and policy. The report identifies the Tessera
binary and native compiler. The runner measures diagnostics; it does not gate
the build on parity. A negative fixture matches only when both its first
reported line and its expected reason match.

`type` measures parsing and typing; the interpreter runs the provided input.
`check --no-lean` measures static checking without asking Lean for a proof.
The editor column measures error diagnostics for the same saved module opened
through LSP. The CPU column measures artifact creation. The `cuda-tree` column
measures lowering through `build --target cuda-tree --json`, including the
host compiler on successful lowering. It does not require a GPU;
device execution is `unrun` in this report, whether or not a GPU is installed.

## Measured baseline

Tessera epoch `57db128`, Rust `1.100.1`, Linux. A = accepted, R = rejected,
U = unsupported fragment or target. `*` marks an unmatched expected rejection.
There were no internal errors in this run.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `helpers` | A | A | A | A | A | U | A |
| `helpers_bad_arity` | R | R | R | R* | R | R | R* |
| `record` | A | A | A | A | A | U | A |
| `record_bad_field` | R | R | R | R | R | R | R |
| `indexed` | A | A | A | U | A | U | A |
| `indexed_free_axis` | R | R | R | U* | R | R | R* |
| `contract` | A | A | A | A | U | U | A |
| `contract_precondition` | A | R | A | A | U | U | A |
| `symbolic_matrix` | A | A | A | R | A | U | A |
| `symbolic_bad_inner` | R | R | R | R | R | R | R |
| `f32` | A | A | A | R | A | A | A |
| `f64` | A | A | A | A | A | A | A |
| `precision_mismatch` | R* | R* | R* | R* | R* | R* | R |
| `gradient` | A | A | A | R | A | A | A |
| `gradient_nonscalar_loss` | R | R | R | R | R | R | R |
| `import_cross_package` | A | A | A | A | A | U | A |
| `import_missing_export` | R | R | R | R | R | R | R |

The smallest disagreements to rerun are `f32` (valid separate signature,
rejected by `check`), `helpers_bad_arity` (`check` reports an earlier helper
body error; LSP describes the extra argument but its range starts on line 1),
`indexed_free_axis` (unsupported by `check`, wrong reason in the editor),
and `precision_mismatch` (correct reason, missing line outside the editor).
See the [investigation report](../investigations/bn-39oa.md) for
evidence from the original epoch (`1a6b8a0`) and the paired signature
controls. An unsupported `check` fragment
does not report a failed runtime test or disprove a contract.

## Seeded execution comparisons

With the same build environment:

```sh
cargo test --locked --test backend_differential
cargo test --locked --test backend_differential gpu_agrees_under_documented_policy -- --ignored --nocapture
```

The CPU suite runs 96 comparisons over seven fixed programs and four seeds
(`0`, `1`, `42`, `11400714819323198485`). Set `TESSERA_DIFF_SEED` to a
decimal `u64` to replay one seed. On a mismatch the test prints the source,
target, seed, dimensions and exact input. Cases cover repeated helper calls
with fresh dimensions, zero extents, repeated and invalid IDs, integer
and F32 overflow, a derivative at zero, and which failure wins when bad
IDs precede overflow. It compares the ordered printed results, including
visible array structure, or the first checked failure. An empty printed
array does not necessarily expose every extent. The interpreter and CPU
binary both emit JSON with `--json`. The tests compare the typed `class`
and `operation` fields against each case's expected first error. Neither
failure source spans nor preceding effects are compared.

The ignored GPU test runs the same inputs on supported `cuda` and
`cuda-tree` builds without TF32. It reports unsupported lowering separately
from a missing driver or absent device. GPU execution has no typed failure
protocol; these tests check return versus failure on the device without
inferring an error class from its message. On the RTX 3090, 32 comparisons ran
per target; four programs did not lower for either target. Ordered `cuda`
uses exact printed results. For the moderate seeded values on `cuda-tree`,
names, order and visible shape still match and each finite number uses
`abs(actual - expected) ≤ 2e-6 + 2e-6 × abs(expected)`. This is a test
threshold for these inputs, not an error bound for the backend.

Two fixed three-element F32 sums in `sum-f32.tes` pin the effects of the
different accumulation order. For `1e20 -1e20 1`, ordered execution
returns `1` and `cuda-tree` returns `0` (expected numerical difference).
For `3e38 3e38 -3e38`, ordered execution fails with arithmetic overflow
and `cuda-tree` returns about `3e38` (checked-outcome difference, never
accepted by numeric tolerance). See the [investigation report](../investigations/bn-3701.md).
