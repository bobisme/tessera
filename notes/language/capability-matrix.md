# Language capability matrix

`tessera/viewDelta` works in `serve` and `lsp` for the same integer graphs
as [`tessera/view`](../../verification/session.md#incremental-views).
Run `cargo test --locked --offline --test service view_delta` to check
reconstruction, stale handles and bounded replies. No execution backend
or provider is invoked by this query.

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

## Native dependency inventory

| Build path | Tessera components | Deployment inventory |
|---|---|---|
| CPU numerical vector/report | Checked stdin/stdout protocol; vector helpers selected by the lowered operations and checked fallbacks | Linux ELF: selected components, loader path and direct system libraries; no external service or persistent storage |
| CPU scalar and ranked array | Scalar or array runtime as needed, with conditional text input, scalar-to-array bridge and reverse-mode support | Same Linux ELF inventory |
| CPU provider-backed entry | Unsupported by standalone `build`; run with interpreter and explicit grants | No native artifact or inventory |
| `cuda`, `cuda-tree`, `cublas` | Existing GPU build paths | `--dependency-inventory` is unsupported |
| CPU outside Linux | Existing host build behavior | `--dependency-inventory` is unsupported |

Run `cargo test --locked --test native_deployment` on x86-64 GNU/Linux with
binutils. The gate checks entry-specific selection, inspects the resulting ELF,
and runs the numerical executable with an empty environment and path in a
directory containing only the binary, after removing its build sources.
It compares success and checked failures against the interpreter and checks
rejected entries and targets publish no artifact. This uses the test host's
loader and libraries. See the [command guide](../../GUIDE.md#inventory-a-standalone-cpu-binary)
for inventory scope and deployment requirements.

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

## State-machine probes

These fixtures exercise the interpreter prototype for
[`std.machine`](../../GUIDE.md#model-state-machines-with-stdmachine).

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `order_machine` | A | A | A | A | U | U | A |
| `http_queue_machine` | A | A | A | A | U | U | A |
| `machine_effect_bound` | R | R | R | R | R | R | R |

The positive rows use ordered repetition, which requires the CPU
interpreter. The negative row reports an `io.stdout` capability outside
the concrete caller's empty `effects` bound before execution or lowering.
`check` acceptance does not establish transition coverage or other
machine properties.

## Held-out package repair workloads

The [repair harness](../../performance/authoring/repairs/README.md) verifies
the repaired packages with the CPU interpreter and `check --no-lean`. The
table distinguishes successful CPU builds from the checked result on the
public example. GPU lowering and device execution were not exercised.

| Task | Starter: run / check | Repaired: run / check | Native CPU, starter → repaired | Derived editor views |
|---|---|---|---|---|
| `shape` | Shape error / rejected | Accepted / accepted | Shape error → composite contracts unsupported | Library only |
| `contract` | Unmet helper contract / rejected | Accepted / accepted | Unmet helper contract → composite contracts unsupported | Library only |
| `sharing` | Correct values, duplicate sort / accepted | Correct values, one sort / accepted | Builds and runs → builds and runs | Library only |
| `numerical` | Checked sum overflow / accepted | Public example succeeds / accepted | Builds, checked sum overflow → builds and runs | F32 falls back in both buffers |
| `multi` | Old quotas / accepted | Both quotas updated / accepted | Builds, old quotas → builds, updated quotas | Library only |

In the three derived arms the importing application buffer always falls back
to source. The view probe is buffer-scoped; it neither resolves packages nor
tests the complete LSP diagnostics. The benchmark's judge uses package-aware
CLI commands instead.

## Symbolic helper signatures

| Feature | Scalar CPU interpreter | Native CPU | CUDA lowering |
|---|---|---|---|
| Ranked helper `Nat` extents | Supported, with runtime shape checks where needed | Supported | Existing ranked-target restrictions apply |
| Scalar module `Type`, `Identity` (`Nominal`) and known `Nat` extents | Supported at reached calls from a concrete entry | Specialized types on the existing native scalar subset | Scalar module helpers are unsupported |

`tessera type` checks the same call substitutions as `run`. The
[`polymorphism` tests](../../tests/polymorphism.rs) cover fresh mixed-kind
instantiations and rejection of incompatible types, extents, and identities.
`check` validates symbolic declaration signatures and checks their bodies at
concrete call sites; this path does not generate proofs for scalar graphs.
The table above describes feature scope; the measured baseline predates these
scalar signatures.

## Higher-order effects

| Feature | Scalar CPU interpreter | Native CPU | CUDA lowering |
|---|---|---|---|
| Ordered scalar `map` and `fold` through module helpers | Pure and effectful callbacks; checked calls in input order | Effectful callbacks are unsupported; existing pure array lowering is separate | Effectful callbacks are unsupported |
| `mapStream` producer effects and `takeUpTo` consumption | Latent effects propagate through module calls and become immediate on pull | Higher-order provider-backed streams are unsupported | Higher-order provider-backed streams are unsupported |
| Definition effect parameters | `effects` and `exports` report immediate and latent uses; bounds are checked during module resolution | Same source checks before backend eligibility | Same source checks before backend eligibility |

The [effect-parameter fixtures](../../tests/fixtures/effect-parameters) run
under `ordered_effects` and `streams`. They compare interpreter modes and
cover rejected effect bounds, denied grants without provider dispatch, and
latent effects of a producer returned by a supplied factory. This source
inference does not extend the scalar interpreter's type or callable
representation restrictions.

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

## Source context

[`context`](../../GUIDE.md#retrieve-source-linked-context) is a source-side
CLI; it does not measure whether a target can execute a program.

| Query | CPU-hosted CLI | Native artifact | CUDA |
|---|---|---|---|
| Visible symbol or expression position | Source-linked declarations, supported type and checked-failure facts, package references and named tests | Not required | Not required |
| Static failure ID | Reopens a cause on the same source snapshot; a broken resolver can report an entry-only snapshot | Not required | Not required |
| Runtime failure, provider-backed body, or proof | No runtime incident lookup, provider execution, or proof checking | Not run | Not run |

Run `cargo test --locked --offline --test context_cli` for the positive
[`summary.tes`](../../tests/fixtures/context/summary.tes), negative
[`bad-shape.tes`](../../tests/fixtures/backends/bad-shape.tes) and
[`bad-import.tes`](../../tests/fixtures/backends/bad-import.tes) cases,
and checks for pagination, stale cursors, visibility and Secret omissions.

Two fixed three-element F32 sums in `sum-f32.tes` pin the effects of the
different accumulation order. For `1e20 -1e20 1`, ordered execution
returns `1` and `cuda-tree` returns `0` (expected numerical difference).
For `3e38 3e38 -3e38`, ordered execution fails with arithmetic overflow
and `cuda-tree` returns about `3e38` (checked-outcome difference, never
accepted by numeric tolerance). See the [investigation report](../investigations/bn-3701.md).

## Billing recovery simulation

Rerun with `python3 tests/capability_matrix.py --fixture billing_recovery`.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `billing_recovery` | A | A | A | A | U | U | A |

The [billing fixtures](../../examples/packages/billing-recovery/src/scenarios.tes)
run in the CPU interpreter. Native CPU build reports that ordered repetition
requires the interpreter; `cuda-tree` lowering rejects the map used by the
fake provider. The successful check is static (`--no-lean`). The probe's run
cell records interpreter acceptance; `cargo test --test billing_recovery`
asserts the individual scenario outcomes.

## Embedded SQLite journal

| Entry point | Support |
|---|---|
| Rust CPU host, `--features durable-sqlite` | Single writer, local bundled SQLite; atomic state, event and ordered intent commit; recovery reads. Tested on Linux. |
| Default CPU build | SQLite feature disabled; no SQLite build or linkage. |
| Tessera interpreter, standalone CPU build, and CUDA targets | No language or target integration for the journal. |

Run `cargo test --locked --offline --lib --features durable-sqlite -j2 journal::tests`
with the [guide's build environment](../../GUIDE.md#store-workflow-transitions-in-sqlite).
The Rust fixtures cover restart after a process kill, duplicate inputs,
writer exclusion, corruption, incompatible versions, and SQLite disk-full
behavior at a page limit. Provider attempt/result recovery and native
frame resumption are separate from these storage tests.
