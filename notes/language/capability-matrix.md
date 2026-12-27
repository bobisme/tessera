# Language capability matrix

For `tessera build --backend cranelift` and `--backend llvm`, use the
[packaged CPU inventory](../../tests/native_acceptance_inventory.md#per-row-cpu-backend-gate).
In the wider matrix below, a Rust CPU build does not establish support on
either SSA emitter. The inventory runs each packaged application against
the interpreter and Rust, reports missing evidence, and exits unsuccessfully
on unresolved required rows. The [backend guide](native-backend-guide.md)
describes the supported platform and rollback procedure.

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

## CI proof evidence

| CI policy | Supported target and tools | Imported evidence |
|---|---|---|
| `--ci` | Checked CPU native test graph; no Lean or CUDA required | None |
| `--ci --prove` | CPU tests and eligible local integer-vector/list claims; Lean 4.36.0 | Fresh evidence for all eligible claims |
| `--ci --require-proof REPORT` | Same CPU and proof boundary; identifies the local Lean installation without elaborating proofs | Every current application requires a matching receipt |
| `--ci --reuse-proof REPORT` | Same CPU and proof boundary; Lean checks uncovered applications | Matching applications survive unrelated edits |

These modes do not certify the executable, scalar/composite programs or GPU
execution. Run the positive and negative import fixtures with
`mise x lean@4.36.0 -- cargo test --locked --test ci_evidence -- --include-ignored`.
See [CI evidence and proof gates](../../GUIDE.md#ci-evidence-and-proof-gates)
for the report, dependency keys and trust boundary.

## Assurance queries

| Evidence | CPU | CUDA / CUDA Tree / cuBLAS |
|---|---|---|
| Resolved subject, source clauses, possible effects and host declarations | `assurance manifest` and `assurance assumptions`; no providers or Lean needed by default | No device analysis or execution |
| Local list-model proof applications and receipts | Same proof scope as `test --ci`; proof flags require Lean 4.36.0 for checker identification or elaboration | No GPU proof coverage |
| Specification adequacy | Pure scalar `Result` probe with explicit finite bounds, observations and negative/inconclusive cases; static authority comparison | No GPU probe |
| Specification owner and promotion authority | Standalone queries report `specification_authority: not_checked`; [source review](#package-semantic-review) verifies the protected policy and separate attestations | Not required |
| Deployment, native executable correctness and temporal guarantees | Unverified by these queries | Unverified |

Run `cargo test --locked --offline --test assurance` for the CPU-only
fixtures. With Lean 4.36.0, add `-- --include-ignored` to exercise fresh
proofs and compatible, stale and selectively reused CI receipts. See
[assurance manifests and assumptions](../../GUIDE.md#inspect-assurance-manifests-and-assumptions).

## Optimization assurance

| Transform | Default CPU scalar interpreter | Strict CPU scalar interpreter | Native CPU / CUDA |
|---|---|---|---|
| Speculative folding across control | Folds known checked scalar steps; selected region must be safe to elide | Retains source dispatch | Strict policy unsupported |
| Buffer and ranked-call reuse | Can recycle unique map buffers and use optional ranked helper fast paths | No optional reuse or ranked-call fast paths | Strict policy unsupported |
| Segmented arithmetic fusion, predicate pushdown and dense join indexes | Uses checked candidate guards, including ordered callbacks and single-use masks | Materializes the source stages; ordinary hash join index | Strict policy unsupported |
| `parMap`, `parSum` | Pure workers with ordered outcomes or checked prefixes | Ordered serial evaluation; purity and affine checks still apply | These primitives do not lower natively |

Use `--strict-opt` with scalar `run`, `inspect`, or `plan --explain`.
Execution contracts and embedded information-flow policies also require
source execution. This is a conservative fallback, with no transform
certification, primitive internals audit, timing assurance, or change to
backend support. See the [guide](../../GUIDE.md#refuse-unverified-scalar-optimizations).

Run `cargo test --offline --locked -j2 --test optimization_policy --test execution_limits`
for default, strict and source comparisons. The fixtures cover committed
effects, grant-layer denial, untaken reads, repeated reads, protected
outputs, untrusted control, first checked failures with declaration spans
and exact work exhaustion. `cargo test --offline --locked -j2 --lib
mapped_accumulators_reuse_only_unretained_states` checks buffer reuse and
retained aliases directly. No CUDA dependency is required.

## Native dependency inventory

| Build path | Tessera components | Deployment inventory |
|---|---|---|
| CPU numerical vector/report | Checked stdin/stdout protocol; vector helpers selected by the lowered operations and checked fallbacks | Linux ELF: selected components, loader path and direct system libraries; no external service or persistent storage |
| CPU scalar and ranked array | Scalar or array runtime as needed, with conditional text input, scalar-to-array bridge and reverse-mode support | Same Linux ELF inventory |
| CPU grouped training | Native forward and reverse code, grouped shape admission, AdamW, and JSON launcher | Same Linux ELF inventory, plus `cpu-grouped-v1` and `json_stdio`; checkpoints are stored by the caller |
| CPU Shakespeare corpus and batches | Bounded directory read, statically linked SHA-256 and seeded Philox integer draws, scalar text and batch assembly | x86-64 GNU/Linux ELF with an explicitly read-granted corpus directory |
| CPU pure scalar application | Native branches, guarded matches, ordered loops, lexical callbacks and scalar `Result` contracts; conditional JSON input, ordered maps/sets, Unicode lowercase, `std.json` primitives and scoped row operations | Same Linux ELF inventory |
| CPU whole-file word count | Bounded directory text read, pinned Unicode lowercase, word splitting, sorted JSON report, ordered arguments and stdout | x86-64 GNU/Linux ELF with an explicitly read-granted directory |
| CPU streaming word count | File-backed byte stream, bounded word counter with the same Unicode lowercase mapping and JSON report, ordered arguments and stdout | x86-64 GNU/Linux ELF with an explicitly read-granted directory |
| CPU heterogeneous report | Bounded file cursor, typed validation and migration, batched table join and segmented reduction | x86-64 GNU/Linux ELF with exact read grants for the registry and event stream |
| CPU single-writer store | Bounded directory read, JSON validation/encoding, atomic file replacement | x86-64 GNU/Linux ELF with explicit read/write grants and a supported local filesystem |
| CPU loopback HTTP | Shared HTTP framing and explicit loopback bindings; can combine with SHA-256 and seeded sampling | x86-64 GNU/Linux ELF with the selected network binding and exact grants |
| CPU other provider-backed entries | Host operations outside the ordered subset are rejected at build time | Unsupported operations publish no native artifact or inventory |
| CPU `--profile simulation` / `--profile replay` | Generated scalar entry and structured task scheduler, virtual time, exact-key in-memory files, arguments and stdout; seeded runnable choice and optional pre-replacement `DiskFull`; strict, build-bound causal replay | x86-64 GNU/Linux ELF, no source or live application providers. The inventory lists explicit transcript read and optional create bindings; replay requires a transcript. Networking, GPU, training, restart and durable storage are unsupported. |
| `cuda`, `cuda-tree`, `cublas` | Existing GPU build paths | `--dependency-inventory` is unsupported |
| CPU outside Linux | Existing host build behavior | `--dependency-inventory` is unsupported |

Run `cargo test --locked --test native_deployment` on x86-64 GNU/Linux with
binutils. The gate checks entry-specific selection, inspects the resulting ELF,
and runs the numerical executable with an empty environment and path in a
directory containing only the binary, after removing its build sources.
It compares success and checked failures against the interpreter and checks
rejected entries and targets publish no artifact. The application comparison
runs the actual `std.json` example, the HTTP queue package's `oversized`
entry, refinements and an error-set fixture. It checks first failures and
declaration/call spans in an imported arithmetic helper. The ignored
`clean_cpu_namespace` gate also isolates the numerical executable with
bubblewrap on a host that enables unprivileged namespaces.
The `native_ingestion_clean_cpu_namespace` gate compares ingestion
results and checked failures in the same isolation.
`native_contracts_clean_cpu_namespace` compares the replicated register and
scalar contract fixtures after removing their sources. These gates use the
test host's loader and libraries.
The `heterogeneous_report_clean_cpu_namespace` gate mounts the report binary,
declared loader/libraries and read-only data only. The normal and isolated
gates compare successful and malformed inputs with the interpreter and run
a larger-than-memory event stream under a 32 MiB address-space cap. See
the [runnable report](../../GUIDE.md#deploy-a-streaming-ingestion-report)
and [measured scope](../investigations/bn-1gvi/report.md).
`cargo test --locked --offline --test native_ordered` checks the executable
whole-file and streaming counters and the store after removing their build
sources. It compares reference results and failure spans, checks exact-key and package grants,
and tests short reads, failure priority, staging cleanup after a partial
write, and release when stopping a pull early. The optional
`ordered_apps_in_clean_cpu_namespace` gate mounts only the executables,
declared loader/libraries, and their data directory.
See the [command guide](../../GUIDE.md#inventory-a-standalone-cpu-binary)
for inventory scope and deployment requirements. The
[clean CPU release gate](../../GUIDE.md#run-the-clean-cpu-release-gate)
runs the isolated matrix together, including mixed HTTP and the pinned corpus.

Run `cargo test --locked --offline --test native_simulation_profiles` for
standalone seed and transcript parity, causal divergence, checked failure
replay, grant denial, and production control exclusion. Add `-- --include-ignored`
on a bubblewrap host to run exploration and replay with only the executable,
ELF loader and libraries, and an explicit transcript directory in a private
network. See [standalone simulation and replay](../../GUIDE.md#run-standalone-simulation-and-replay).

| Application fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|
| `json_roundtrip` | A | A | A | A | A | U | A |
| `application_checked_bounds` | A | R | A | A | A | U | A |
| `replicated_register` | A | A | A | A | A | U | A |
| `scalar_contract_false_precondition` | A | R | A | A | A | U | A |
| `scalar_contract_false_postcondition` | A | R | A | A | A | U | A |
| `scalar_contract_predicate_failure` | A | R | A | A | A | U | A |

The bounds fixture builds successfully and fails at its checked index during
execution. Run the native deployment test to compare the actual binary's
outcome and spans with `run`; the matrix's CPU build column only checks
artifact creation.
Scalar `Result` contracts run in pure and supported ordered CPU executables.
The deployment fixtures compare the first failure and source/call spans,
including the related clause for a predicate evaluation error, and verify
that later effects are skipped. Top-level vector `requires`/`ensures`
clauses, including promises on fields of a flat named record, now build with
stock Rust and both packaged emitters (bn-3bnx), so the `contract` and
`contract_precondition` CPU build cells in the baseline below are superseded.
The per-row coverage gate compares all four paths on a failing precondition,
postcondition and predicate evaluation. Helper-scoped clauses, rank
properties, real-valued targets and predicates using interpreter-only
operations remain unsupported.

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

The smallest disagreements to rerun are `helpers_bad_arity` (`check` reports an earlier helper
body error; LSP describes the extra argument but its range starts on line 1),
`indexed_free_axis` (unsupported by `check`, wrong reason in the editor),
and `precision_mismatch` (correct reason, missing line outside the editor).
The original run also listed `f32`, which used a separate signature line;
that form has since been removed (`bn-12se`).
See the [investigation report](../investigations/bn-39oa.md) for
evidence from the original epoch (`1a6b8a0`) and the paired signature
controls. An unsupported `check` fragment
does not report a failed runtime test or disprove a contract.

## Size of an Int

An `Int` has any size in `run`, `inspect` and `test`, up to 16777216 bits. An
executable, and so `bench`, holds 64 bits. It gives the same result, or it
stops at the step whose number does not fit, with class `resource_limit`:

> this Int needs more than 64 bits, the limit of native builds; tessera run has no such limit

This holds for Cranelift, LLVM and generated Rust. The release gate accepts it
only in rows with `int_limit`, which name the exact result of `run` and the step
where a build stops (`tests/native_cpu_coverage.json`). A test that passes can still stop as an executable. `check` lists the sums and
products that must stay within 64 bits in one. An `I64` has 64 bits everywhere.

## Sequence and collection transforms

These fixtures use [`std.seq` and `std.collections`](../../GUIDE.md#transform-sequences-and-ordered-collections).
Rerun with:

```sh
python3 tests/capability_matrix.py --fixture seq_transforms \
  --fixture ordered_collections --fixture nonhashable_group_key
```

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `seq_transforms` | A | A | A | A | A | U | A |
| `ordered_collections` | A | A | A | A | A | U | A |
| `nonhashable_group_key` | R | R | R | R | R | R | R |

The positive fixtures compile ordered repetition and ordered map operations on CPU.
`cuda-tree` rejects sequence scans and map operations before device
execution. The negative fixture rejects `F64` keys during static checking
even when given an empty sequence. The CLI attributes the error to the
stdlib primitive call; the editor attaches it to the entry module's first
line. `cargo test --test data_libraries` checks exact outputs, including
zip mismatches, invalid indexes and widths, empty inputs, repeated map
keys and the first scan overflow.

## Segmented sequences

These fixtures exercise [`std.segmented`](../../GUIDE.md#store-ragged-sequences-with-stdsegmented).
Rerun with:

```sh
python3 tests/capability_matrix.py --fixture segmented \
  --fixture segmented_invalid_offsets --fixture segmented_unfused_pipeline --fixture segmented_private
```

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `segmented` | A | A | A | A | A | U | A |
| `segmented_invalid_offsets` | A | A | A | A | A | U | A |
| `segmented_unfused_pipeline` | A | A | A | A | A | U | A |
| `segmented_private` | R | R | R | R | R | R | R |

Invalid input offsets produce a typed `Err` inside the successful CLI
run. Attempting to import the opaque constructor is rejected at the import.
The interpreter and standalone CPU binaries do not require CUDA.
`cuda-tree` does not support these fixtures. `tessera plan` shows
segment offsets, output cardinality and any checked `Int` callback
fused into the segment traversal. Runtime `inspect` retains its
existing restriction on programs that construct opaque values.

`cargo test --test data_libraries` checks validation, empty segments,
nested strings, ragged histories and first checked failures against nested
loops and `--no-data-opt`. `cargo test --test native_deployment` compares
the standalone executables with the interpreter, including typed offset
errors and checked failures. The unfused probe also checks that a mapper's
failure wins over a reducer that would fail on an earlier item. See the
[original segmented layout comparison](../investigations/bn-cma3-case/report.md).

## Typed tables

These probes use [`std.table`](../../GUIDE.md#project-filter-join-and-aggregate-tables)
with typed records, optional payloads, inner and left joins, and grouped
folds. Rerun with:

```sh
python3 tests/capability_matrix.py --fixture ingest_events --fixture relational_table \
  --fixture table_optimization_guards \
  --fixture table_key_mismatch --fixture table_null_key \
  --fixture table_stale_mask --fixture table_stale_join_mask
```

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `ingest_events` | A | A | A | A | A | U | A |
| `relational_table` | A | A | A | A | A | U | A |
| `table_optimization_guards` | A | A | A | A | A | U | A |
| `table_key_mismatch` | R | R | R | R | R | R | R |
| `table_null_key` | R | R | R | R | R | R | R |
| `table_stale_mask` | R | R | R | R | R | R | R |
| `table_stale_join_mask` | R | R | R | R | R | R | R |

`cargo test --test relational_tables`
compares projection, filtering, both joins and aggregation against a nested-loop
Rust reference, including empty inputs, duplicate matches, optional payloads and
noncommutative folds. The negative probes reject incompatible or nullable keys and
reject applying an input mask to regrouped or joined rows, even at equal lengths.
Interpreter plans report single-use predicate pushdown, cardinality bounds and
the bounded dense right index with hash fallback. The suite also compares
against data rewrites disabled and checks that separate aligned projections
and shared masks retain their original order. Native CPU builds share the
stable join implementation and its index choices, and retain runtime
witness and length checks for aligned rows. In native builds predicate
masks are materialized. `cargo test --test native_deployment`
compares the binaries with interpreted runs, including the combined
[ingestion example](../../examples/ingest-events.tes), duplicate matches,
missing rows, typed offset errors and the first checked failure with
source spans.

## Restricted record rows

These probes use typed scalar entries and check each helper call against its
concrete record. The [positive example](../../examples/record-update.tes)
preserves field order and types across two shapes.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `record_update` | A | A | A | A | A | U | A |
| `record_update_missing` | R | R | R | R | R | R | R |
| `record_update_duplicate` | R | R | R | R | R | R | R |

The GPU target cannot lower scalar record updates. The interpreted path can
preserve dense fields and opaque values; CPU builds apply the existing scalar
native input and value restrictions. `check` checks the specialized bodies
without generating a proof. `cargo test --test record_rows` compares the CPU
binary with the interpreter and exercises dense fields and module boundaries.

## State-machine probes

These fixtures exercise the interpreter prototype for
[`std.machine`](../../GUIDE.md#model-state-machines-with-stdmachine).

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `order_machine` | A | A | A | A | A | U | A |
| `http_queue_machine` | A | A | A | A | A† | U | A |
| `machine_effect_bound` | R | R | R | R | R | R | R |
| `parcel_history` | A | A | A | A | U | U | A |
| `machine_batch` | A | A | A | A | U | U | A |
| `machine_effectful_prefix` | R | R | R | R | R | R | R |

The positive rows use ordered repetition, which compiles to native CPU loops.
† The complete HTTP queue entry builds and runs, but can exceed the matrix
runner's 120-second timeout. The focused deployment test selects the
package's smaller `oversized` entry.
`machine_effect_bound` reports an `io.stdout` capability outside
the concrete caller's empty `effects` bound before execution or lowering.
`check` acceptance does not establish transition coverage or other
machine properties.

`parcel_history` exercises seeded generation, explicit replay, and
invariant-preserving reduction in `std.test`. `cargo test --locked --test
machine_history` runs the positive reference comparison and the defective
implementations, including the explicit replay of the reduced event list.
CUDA lowering also rejects the numerical key operation used by this fixture.

### Explicit loop progress

| Probe | CPU scalar interpreter and obligations | Native CPU | CUDA lowering |
|---|---|---|---|
| [`loop-progress.tes`](../../examples/loop-progress.tes), `retries` | Guarded countdown reaches zero; source-linked termination proof for admitted inputs | Unsupported | Unsupported |
| `loop-progress.tes`, `main` | `loopFuel` returns completion, a tagged input handoff, or fuel exhaustion on the sample inputs; termination unresolved | `loopFuel` lowers for otherwise supported scalar state and callbacks | Unsupported |
| [`zero-progress.tes`](../../tests/fixtures/machine/zero-progress.tes) | Types successfully; runtime rejects an unchanged measure on `Continue`; termination unresolved | Unsupported | Unsupported |

Run `cargo test --locked --offline -j2 --test loop_progress` and
`python3 tests/capability_matrix.py --fixture loop_progress --fixture zero_progress`.
For both matrix fixtures, `type`, `plan`, `check --no-lean` and the editor
accept the source. Only running the negative fixture exposes its progress
violation. The interpreter and obligations report require no CUDA or Lean.
The wait fixture hands control back with a request and a resume position;
it does not bind a provider or establish availability.

### Machine batches

[`machine_batch`](../../examples/machine-batch.tes) checks independent packed
histories and edits against full sequential scans. `machine_effectful_prefix`
rejects an effectful transition through `parMap`, before the original history
can run. The CPU interpreter requires no CUDA; standalone CPU builds cannot
lower `parMap`, and CUDA Tree rejects the ordered sequence graph. The
`machine_history` tests also compare the first checked failure against
sequential scans with competing overflows and division by zero.

```sh
python3 tests/capability_matrix.py --fixture machine_batch --fixture machine_effectful_prefix
```

### Execution contracts

| Contract | CPU scalar interpreter | Native CPU / CUDA |
|---|---|---|
| `--max-work=N` | Source dispatch and ordered iteration meter, shared with child tasks | No contract support |
| `--max-memory=N` | Cumulative logical payload with shared backing and reservations spanning queued and parked frames | No contract support |
| `--require-termination` | Static explicit-loop admission; rejects unresolved progress and task scheduling | No contract support |

`cargo test --offline --locked -j2 --test execution_limits` checks exact
limits, aliasing, resumed callbacks, pending and cancelled children,
unfused segmented dispatch, unsupported provider waits and parser primitives,
and acceptance/rejection of static termination. The `execution_limits`
and `execution_exhaustion` matrix rows apply their flags to the interpreter
column only; a build of the underlying source carries no contract.
See [Bound scalar interpreter execution](../../GUIDE.md#bound-scalar-interpreter-execution)
for units, exclusions, and runnable commands.

## Bounded byte data probes

These fixtures exercise [`std.bytes`](../../GUIDE.md#read-bounded-binary-data-with-stdbytes)
on the CPU interpreter. The private view constructor is rejected at its
import before execution or lowering.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `byte_cursor` | A | A | A | A | U | U | A |
| `byte_builder` | A | A | A | A | U | U | A |
| `byte_utf8` | A | A | A | A | U | U | A |
| `byte_private_view` | R | R | R | R | R | R | R |

The cursor fixture reads a bounded payload after a big-endian length, and
the builder fixture branches from a shared byte prefix.
The UTF-8 fixture decodes a scalar split across chunks. The tests in
[`std_bytes.rs`](../../tests/std_bytes.rs) also cover truncation,
capacity overflow, view spans and search, signed and unsigned reads,
and builder snapshots.

## Unicode text probes

These fixtures exercise
[`std.text`](../../GUIDE.md#search-edit-and-build-unicode-text-with-stdtext).
Trim, scalar byte offsets, checked byte slicing and literal splitting compile
for standalone CPU. The combined fixtures also use interpreter-only
grapheme segmentation, normalization, byte search or chunk storage.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `text_search` | A | A | A | A | U | U | A |
| `text_edit` | A | A | A | A | U | U | A |
| `text_builder` | A | A | A | A | U | U | A |
| `text_utf8_builder` | A | A | A | A | U | U | A |
| `text_private_builder` | R | R | R | R | R | R | R |

[`std_text.rs`](../../tests/std_text.rs) also checks mid-scalar slices,
trim boundaries, canonical and compatibility normalization, capacity
failures, and malformed or truncated UTF-8 across multiple chunks.

## Typed streaming parser probes

These fixtures exercise [`std.parse`](../../GUIDE.md#compose-streaming-grammars-with-stdparse)
on the CPU interpreter and in standalone CPU builds.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `parse_stream` | A | A | A | A | A | U | A |
| `parse_no_progress` | A | A | A | A | A | U | A |
| `parse_type_error` | R | R | R | R | R | R | R |
| `parse_frame` | A | A | A | A | A | U | A |
| `parse_frame_invalid` | A | A | A | A | A | U | A |

`parse_stream` composes typed alternatives, sequencing, bounded repetition,
and absolute byte spans across chunks. `parse_no_progress` returns a
structured `noProgress` error from a well-typed grammar; `parse_type_error`
rejects alternatives with different result types before execution.
[`std_parse.rs`](../../tests/std_parse.rs) also exercises bounded lookahead
and explicit EOF. [`json_conformance.rs`](../../tests/json_conformance.rs)
compares one-shot and chunked JSON against the same corpus, including
byte offsets and paths for malformed inputs.

[`parse_frame`](../../tests/fixtures/backends/parse-frame.tes) exercises
[fixed binary frames](../../GUIDE.md#print-and-round-trip-fixed-binary-frames-with-stdparse):
one description feeds the printer, a fused literal scan, a reference
grammar, and an executable round-trip obligation. `parse_frame_invalid`
executes successfully and returns typed errors for a malformed wire and
an unrepresentable payload. `std_parse.rs` compares complete errors from
both readers across truncation, first mismatches, trailing bytes and
budget boundaries, including widths near the integer limit.

## Versioned schema probes

[`std.schema`](../../GUIDE.md#ingest-and-migrate-records-with-stdschema)
exposes versioned public record codecs to typed applications.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `versioned_schema` | A | A | A | A | A | U | A |
| `schema_layout_error` | R | R | R | R | R | R | R |

The [heterogeneous report](../../examples/ingestion-report.tes) combines
schema, table and segmented operations in one file-backed entry. The CPU
interpreter and native CPU support the entry; CUDA does not lower it.
Malformed frames and schema violations fail at execution before a report
is emitted. The deployment gate checks file grants, result parity and the
address-space cap.

The versioned schema fixture checks a frozen `ordered-json/1` document, adds a
field via an explicit migration, and rejects a reordering at the same
version, a missing required field, and a failed application predicate.
[`std_schema.rs`](../../tests/std_schema.rs) compares interpreter and
standalone CPU results on valid and malformed documents, and checks
sample round trips. No CUDA, durable journal, or migration registry is
needed to use the CPU library.

## State machine coverage

The CPU-hosted [`machine inspect`](../../GUIDE.md#inspect-transition-coverage)
command analyzes ordinary scalar definitions and optionally
[searches and replays concrete histories](../../GUIDE.md#find-and-replay-a-shortest-event-history)
on the scalar interpreter. It does not lower to native CPU or CUDA code.

| Source | `machine inspect` |
|---|---|
| `order_machine` | Constructor-pair graph with source links and payload guard uncertainty |
| `http_queue_machine` (`src/service.tes`, `--initial open --event-field event`) | Constructor-pair graph through the timed event wrapper and expanded helpers |
| [`coverage.tes`](../../tests/fixtures/machine/coverage.tes) | Guard-dependent overlap, dead end, unknown destination and unreachable constructor in static analysis; concrete payload samples traverse real guards and give bounded evidence |
| [`duplicate-shipment.tes`](../../tests/fixtures/machine/duplicate-shipment.tes) | Six-event shortest replay with two dispatch intents; `--step stepFixed` exhausts the complete finite alphabet without reaching duplicate shipment |
| [`missing.tes`](../../tests/fixtures/machine/missing.tes), [`unreachable-arm.tes`](../../tests/fixtures/machine/unreachable-arm.tes) | Rejected by the typed match checker with source locations |
| `machine_effect_bound` | The effectful step is rejected |

The static graph over-approximates policy decisions by constructor.
Concrete queries report observed commands without executing them. A negative
query is conclusive only when the complete nullary-event alphabet and the
reachable state space have both been explored within budget. These probes
run in `cargo test --locked --test machine`.

### State machine safety evidence

| Probe | CPU interpreter CLI | Native CPU artifact | CUDA |
|---|---|---|---|
| Temporal property over concrete ordered decisions | `machine monitor`; checks the empty prefix through the earliest failure or the end of the supplied history | Not used | Not used |
| Reachable state invariant | `machine check`; shortest failing prefix, exhaustive reachable closure with a complete alphabet, or bounded unknown | Not used | Not used |
| Inductive state invariant | `machine check`; checks the initial value and all preserving pairs in supported finite domains | Not used | Not used |
| Temporal specification adequacy | `machine check --trigger NAME --goal NAME`; checks for a reachable trigger and a possible response from one witnessed trigger, flags omitted fairness, preserves bounded unknowns | Not used | Not used |
| History evidence and assumptions | `assurance manifest` / `assurance assumptions` with `--machine check` or `--machine monitor`; resolved snapshot, query limits, declarations and source-linked evidence | Not used | Not used |
| [Concurrent order service versus a pure machine](../../GUIDE.md#validate-an-order-service-against-a-machine) | Rust-hosted `World` runs the Tessera service over seeded schedules, checks modeled provider effects and cleanup, and replays a minimized duplicate-shipment failure (`cargo test --offline --locked --test order_service`) | Unsupported: task scopes and virtual providers | Unsupported |

[`duplicate-shipment.tes`](../../tests/fixtures/machine/duplicate-shipment.tes)
demonstrates a runtime failure on a second dispatch intent, a passing fixed
history, a proved finite invariant, and exhaustive reachable safety despite a
failed preservation obligation. `tests/machine.rs` checks empty prefixes,
depth and call limits, partial alphabets, and checked execution failure.
See the [guide](../../GUIDE.md#monitor-a-history-and-check-an-inductive-invariant)
for the finite fragment and evidence scopes.

[`temporal-adequacy.tes`](../../tests/fixtures/machine/temporal-adequacy.tes)
exercises a witnessed trigger and response, an unreachable trigger, and an
inconclusive sampled search. The checks do not establish liveness or provider
behavior. Run `cargo test --offline --locked --test machine --test assurance`
for both CPU report surfaces. See the
[guide](../../GUIDE.md#check-a-temporal-trigger-and-publish-history-evidence).

### Conditional liveness evidence

| Probe | CPU interpreter CLI | Native CPU artifact | CUDA |
|---|---|---|---|
| Eventual terminal state under declared fairness | [`machine liveness`](../../GUIDE.md#check-liveness-under-fairness-assumptions); exhausts the reachable finite graph, replays a fair non-progress cycle, reports an excluded cycle with unmet assumptions, or returns bounded unknown | Not used | Not used |
| Conditional liveness evidence and assumptions | `assurance manifest` / `assurance assumptions` with `--machine liveness`; binds the snapshot, checked bounds and all fairness predicates to the shared context ID | Not used | Not used |

[`conditional-shipment.tes`](../../tests/fixtures/machine/conditional-shipment.tes)
demonstrates completion, a fair cycle despite modeled provider replies and
retries, and permanent provider loss excluded by the provider assumption.
The checker evaluates the declarations on modeled events; it neither
dispatches commands nor certifies external availability.

## Specification adequacy

| Probe | CPU analysis CLI | Native CPU artifact | CUDA |
|---|---|---|---|
| Candidate and execution witnesses for pure scalar `Result` contracts | `spec --adequacy`, bounded | Not used | Not used |
| Compare statically required provider capabilities against a review allowlist | `spec --adequacy`, no provider dispatch | Not used | Not used |

[`tests/adequacy.rs`](../../tests/adequacy.rs) checks paired weak and strong
receipt contracts, exhausted finite conflicts, checked failure, unexercised
variants, unsampled valid input, predicate errors and authority gaps.
See the [command guide](../../GUIDE.md#probe-specification-adequacy)
for replay commands, the search fragment and the meaning of each outcome.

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

The [CLI and editor follow-up](../../performance/authoring/repairs/interface-trials/README.md)
exercised current CPU tooling against the same fixtures:

| Surface | Initial repair context | Verification |
|---|---|---|
| CLI `context` | Package-aware `main` page returned for all five tasks, alongside both source buffers | Five first-submission passes |
| Editor `viewDelta` | Cold graph for four integer library buffers; source fallback for importing apps and both F32 buffers | Five first-submission passes; no participant requested a warm delta |

## Symbolic helper signatures

| Feature | Scalar CPU interpreter | Native CPU | CUDA lowering |
|---|---|---|---|
| Ranked helper `Nat` extents | Supported, with runtime shape checks where needed | Supported | Existing ranked-target restrictions apply |
| Scalar module `Type`, `Identity` (`Nominal`) and known `Nat` extents | Supported at reached calls from a concrete entry | Specialized types on the existing native scalar subset | Scalar module helpers are unsupported |
| Opaque variants with payload and phantom `Type` arguments, including checked factories across re-exports | Supported; type arguments are erased from runtime values | Parameterized variants are rejected | Parameterized variants are rejected |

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
| Ordered scalar `map` and `fold` through module helpers | Pure and effectful callbacks; checked calls in input order | Supported callbacks compile in input order, including supported host effects | Effectful callbacks are unsupported |
| `mapStream` producer effects and `takeUpTo` consumption | Latent effects propagate through module calls and become immediate on pull | `streamFile` supports `takeUpTo`, cancellation, and bounded word frequencies; `mapStream` and general producers are unsupported | Higher-order provider-backed streams are unsupported |
| [Affine resources](../../GUIDE.md#move-owned-resources) | File and socket ownership through aggregates and ordered callbacks; standalone stream moves; no affine `parMap` inputs or captures; scope cleanup joins and releases owned files on cancellation | `withFile` and `readUpTo` support read-only lexical cursor loans in ordered entries that do not use the structured runtime. File streams move once and release after EOF, early stop or failure. Task-owned sockets close on completion or cancellation. File channels are unsupported | Affine execution unsupported |
| Definition effect parameters | `effects` and `exports` report immediate and latent uses; bounds are checked during module resolution | Same source checks before backend eligibility | Same source checks before backend eligibility |
| Typed provider bindings and recovery | All lowered provider signatures checked before execution. Live bindings have no recovery promise; simulation supports model replay; isolated scalar transcript replay checks requests and outcomes. Rust hosts can require recovery and preflight grant intersection. | Selected provider capabilities checked before execution; exact file and endpoint grants intersect linked package and delegated task ceilings. Loopback TCP and HTTP/1.x, system clocks and timers are available in production. Standalone virtual profiles support causal replay; production bindings do not support replay or provider recovery. | Provider-backed entries unsupported |
| Definition `noSuspend` constraint | Checked before execution, including callbacks, stream pulls, and provider calls; CLI and LSP report source witnesses | Same source checks before backend eligibility | Same source checks before backend eligibility |

The [effect-parameter fixtures](../../tests/fixtures/effect-parameters) run
under `ordered_effects` and `streams`. They compare interpreter modes and
cover rejected effect bounds, denied grants without provider dispatch, and
latent effects of a producer returned by a supplied factory. This source
inference does not extend the scalar interpreter's type or callable
representation restrictions.

## Recoverable error sets

[`ErrorSet` and checked `?`](../../GUIDE.md#compose-and-handle-recoverable-errors)
compose closed sets of inspectable nominal variants in the scalar CPU
interpreter and standalone CPU builds. The
[streaming word-count CLI](../../examples/std-word-count-stream.tes) uses the
same mechanism with explicitly bound providers in both CPU backends. CUDA does
not lower these `Result` paths.

```sh
python3 tests/capability_matrix.py --fixture error_sets \
  --fixture error_sets_missing --fixture error_sets_narrow
```

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `error_sets` | A | A | A | A | A | U | A |
| `error_sets_missing` | R | R | R | R | R | R | R |
| `error_sets_narrow` | R | R | R | R | R | R | R |

The negative fixtures are rejected during source checking, before effects
or target lowering. The first is missing one module's `Failed` constructor;
handling the other module's identically named constructor does not cover it.
The second tries to propagate an error absent from the declared return type.
Checks and editor diagnostics use explicitly typed linked definitions.

## Parameterized opaque variants

The [opaque variant fixtures](../../tests/fixtures/opaque_variants) exercise
cross-module validation, real generic payloads, and rejection of mismatched
currencies and protocol states. Phantom state typing does not enforce affine
use of an open value. Standalone CPU builds support pure uses with supported
type arguments and checked payloads. Nominal inputs, codecs and proofs remain
unsupported for parameterized variants.

## Heterogeneous entry products

| Feature | CPU interpreter | Native CPU | CUDA lowering |
|---|---|---|---|
| JSON entry products with `Int` IDs, `F32` embeddings, `Bool` masks and text labels | Supported | Supported for pure scalar entries | Unsupported |
| Named extents spanning record and tuple fields, including empty arrays with known inner extents | Checked at input admission; declared output shapes checked at return | Same admission and output checks | Unsupported for these entries |
| Implicit arithmetic conversion between `F32` and typed `Int` or `F64` | Rejected during typing | — | — |

The [batch fixtures](../../tests/fixtures/heterogeneous-products/) cover a
nonempty batch, an empty batch, and a mismatched mask that fails before the
entry's stdout effect. On x86-64 GNU/Linux, `cargo test --test native_training
ordered_batch` compares the ordered binary with the interpreter and checks
that a rejected mask leaves stdout empty. `cargo test --test heterogeneous_products` also
checks a precision error and an output mismatch hidden by an empty outer
axis. This CPU path does not require CUDA.

## Grouped training deployment

| Feature | CPU reference | Native CPU | CUDA lowering |
|---|---|---|---|
| Nested groups and tied gradients for ranked floating entries | Grouped host API | Build-time group declaration, native forward and reverse calls; explicit `cpu-grouped-v1` | This launcher is unsupported |
| Default AdamW and checkpoint resume | Grouped host API | JSON stdio, versioned exact-bit state; the caller persists checkpoints | This checkpoint protocol is unsupported |
| Shakespeare corpus preparation and deterministic batches | Edition-pinned file read, rune IDs and `windows/1` sampling | [Ordered corpus launcher](../../GUIDE.md#build-the-shakespeare-corpus-and-batch-launcher) on x86-64 GNU/Linux | Unsupported |
| Full Shakespeare driver (corpus loading, sampling, validation and generation) | Rust CPU example driver | Not supplied by grouped training launcher | Separate GPU driver |

Run `cargo test --locked --offline --test native_training` for the
[fixtures](../../tests/fixtures/native-training/). It compares heterogeneous
results and failure spans, as well as grouped losses, gradient leaves and
exact resumed state, using binaries deployed without their build files. On
x86-64 glibc Linux with bubblewrap and namespaces, add
`isolated_training_and_heterogeneous_apps -- --ignored` to run in a restricted
filesystem with only the inventoried libraries. See the
[build and protocol guide](../../GUIDE.md#compile-heterogeneous-array-products-and-grouped-cpu-training).

`tests/workload_gates.py` requires the Shakespeare `cpu_build` probe on
x86-64 GNU/Linux. `cargo test --locked --offline --test shakespeare` checks the
standalone inventory and denied grants, wrong corpus edition and bounded
read failures. Its ignored isolation test uses an explicitly provisioned
pinned file for deterministic output parity.

## Provider contracts

The [provider contract fixtures](../../tests/fixtures/provider-contracts)
exercise bounded reads through callbacks, live and simulated providers,
scalar replay and static task delegations. See the
[provider binding guide](../../GUIDE.md#bind-provider-requirements)
for the grant and recovery limits.

## Suspension constraints

The [`noSuspend` fixtures](../../tests/fixtures/no-suspend) cover a pure
ordered map and fold, a latent provider operation, and rejected transitive
callback and stream calls. Suspension is conservatively inferred across
provider bindings; this check does not introduce new target support for
provider-backed code.

| Feature | CPU interpreter | Native CPU | CUDA lowering |
|---|---|---|---|
| In-memory task frames for nested scalar calls | Spawned tasks can park with live slots through selected control flow, `Result` boundaries, origin scopes, and ordered repetitions including fuel, decreasing measures, and segmented callbacks. Timers and yields resume after the operation; blocked channels retry at readiness. | Generated Rust futures suspend through supported lexical control flow and callbacks. Bounded channels and child timers can park. Socket calls block cooperatively within the shorter of their provider and task budgets. | Unsupported |
| Task frame inspection and cancellation | `World::run(..., true, ...)` lists retained slot numbers and types; cancellation drops the frame and runs task cleanup. | Scope and deadline cancellation drop suspended futures and clean up sockets and channels. Frame inspection is unsupported. | Unsupported |
| Deferred pairs and bounded concurrent maps | `std.task.both`, `mapConcurrent` and deadline variants run separately scoped callbacks with delegated rights. Results follow argument or input order. Nested waits, cancellation and timers are replayable in `World`; live file and socket calls remain synchronous. Scalar execution contracts reject task groups before launch. | The same operations compile to separately scoped Rust futures with bounded active children and ordered results. The virtual profiles support causal replay of scheduling and provider events. Scalar execution contracts remain unsupported. | Unsupported |
| Durable frame schemas and restore | Unsupported; interpreter slot and instruction indices are plan-local. | Unsupported | Unsupported |

See [resumable task calls](../../GUIDE.md#inspect-resumable-task-calls) for
examples and limits. Pure direct execution does not allocate task frames.
Run `cargo test --locked --offline --test tasks --test resumable_frames`
for [structured task groups](../../GUIDE.md#run-a-task-pair-or-bounded-concurrent-map).

| Task group probe | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `structured_task_groups` | A | A | A | A | A | U | A |
| `structured_task_capture` | R | R | R | R | R | R | R |

## Checked refinements

| Feature | Scalar CPU interpreter | Native CPU | CUDA lowering |
|---|---|---|---|
| `std.refine.PortNumber` (`Int[1..65535]`) and recoverable `port` factory | Supported; arithmetic produces an ordinary `Int` that can be checked again | Checked intervals and the recoverable factory both compile | Library factory unsupported |
| `std.refine.NonEmpty[a]` | Opaque head/tail witness; narrow a `Seq a` or supply its first item; tails need a new check | Compiles for supported `a` | Generic opaque variants unsupported |
| `tessera obligations` | Static JSON report over the typed scalar entry, with `proved`, `runtime_checked` and `unresolved` statuses | No native or GPU artifact required | No CUDA toolchain or device required |

The [refinement fixtures](../../tests/fixtures/refinements) cover validated
construction across re-exports, empty and out-of-range input, guarantees lost
after a transformation, opaque constructor visibility and branch-local
evidence. The report does not certify arbitrary predicates or establish
backend parity. See [how to inspect refinements](../../GUIDE.md#narrow-values-and-inspect-refinement-obligations).

## Shape, join, and protocol encodings

These are the measured paths for the
[parameter-kind fixtures](../../tests/fixtures/parameter_kinds). `R*` marks
a rejection with the expected reason but an unmatched editor range:
the join errors mention `join.tes:line 6`, while the editor attaches
them to line 1 of the entry. `U` means unsupported; no GPU device
execution was attempted.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `kind_shape_list` | A | A | A | A | U | U | A |
| `kind_shape_dense` | A | A | A | A | A | U | A |
| `kind_shape_dense_mismatch` | R | R | R | R | R | R | R |
| `kind_join_records` | A | A | A | A | U | U | A |
| `kind_join_key_mismatch` | R | R | R | R | R | R | R* |
| `kind_join_wrong_field` | A | A | A | A | U | U | A |
| `kind_join_structural_key` | A | A | A | A | U | U | A |
| `kind_join_structural_key_mismatch` | R | R | R | R | R | R | R* |
| `kind_protocol_value` | A | A | A | A | U | U | A |
| `kind_protocol_typed` | A | A | A | A | U | U | A |
| `kind_protocol_state_mismatch` | R | R | R | R | R | R | R |
| `kind_protocol_reuse` | A | A | A | A | U | U | A |

`kind_join_wrong_field` and `kind_protocol_reuse` expose limits of the
accepted encodings. The CPU-only test below asserts the results and tests
bad shape descriptors and committed value states at run time. See the
[guide](../../GUIDE.md#choose-encodings-for-shapes-join-keys-and-protocol-states)
for runnable commands.

```sh
cargo test --locked --offline --test parameter_kinds
python3 tests/capability_matrix.py \
  --fixture kind_shape_list --fixture kind_shape_dense --fixture kind_shape_dense_mismatch \
  --fixture kind_join_records --fixture kind_join_key_mismatch --fixture kind_join_wrong_field \
  --fixture kind_join_structural_key --fixture kind_join_structural_key_mismatch \
  --fixture kind_protocol_value --fixture kind_protocol_typed \
  --fixture kind_protocol_state_mismatch --fixture kind_protocol_reuse
```

## Scoped origins

The [scoped origin fixtures](../../tests/fixtures/scoped_origins) exercise
same-origin projection, selection, keyed joins, parameter/state pairing,
nested escape rejection and grant-checked revalidation. Rerun the CLI and
editor probes with:

```sh
python3 tests/capability_matrix.py --fixture scoped_origins --fixture scoped_tenant_restore \
  --fixture scoped_foreign_mask --fixture scoped_foreign_state \
  --fixture scoped_origin_escape --fixture scoped_forged_tenant
cargo test --locked --offline --test scoped_origins
```

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `scoped_origins` | A | A | A | A | U | U | A |
| `scoped_tenant_restore` | A | R (no CLI provider) | A | A | U | U | A |
| `scoped_foreign_mask` | R | R | R | R | R | R | R |
| `scoped_foreign_state` | R | R | R | R | R | R | R |
| `scoped_origin_escape` | R | R | R | R | R | R | R |
| `scoped_forged_tenant` | R | R | R | R | R | R | R |

The `scoped_origins` fixture includes parameter/state pairing, which
remains interpreter-only; the native row-only case is covered under
[typed tables](#typed-tables). `check` type-checks the reachable specialized callbacks. It does not generate
a proof. The Rust test embeds a registry and checks successful rebind,
revocation, unknown IDs and each denied grant layer. The default CLI,
simulation and replay do not provide a tenant registry. Neither scoped
values nor fresh runtime identity witnesses have a wire representation.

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

## Package semantic review

[`semantic-diff`](../../GUIDE.md#compare-package-behavior) is a static CPU
command over resolved production snapshots.

| Review surface | CPU-hosted CLI | Native artifact | CUDA |
|---|---|---|---|
| API, declarations, callers, contracts, authority and codec schemas | Compared across package snapshots, with source-linked reference candidates | Not required | Not required |
| Lowered plans and diagnostics | Available frontend summaries and static diagnostics; unavailable checks remain unknown | Not executed | Not executed |
| Suspension | Compares static immediate and latent summaries and `noSuspend` constraints when available | Not executed | Not executed |
| Compatibility, observed behavior and proof validity | Affected evidence is flagged for rechecking | Not executed | Not executed |

Run `cargo test --locked --offline --test semantic_diff` for the
[two-package comparison](../../tests/fixtures/semantic-diff), staged
snapshots, ambiguous and changed renames, a missing implementation, and
a rejected snapshot.

[`review`](../../GUIDE.md#review-and-publish-a-source-patch) adds an
approval gate for patches to committed package sources.

| Review surface | CPU-hosted CLI | Native artifact | CUDA |
|---|---|---|---|
| Stage and compare | Ordinary unified diff in a private Git index; reports the static semantic diff | Not required | Not required |
| Check | Full package native unit/table/property suite, selected Lean 4.36.0 claims, bounded virtual simulations. Caller-supplied CI receipts are inspection-only. | No executable proof or live integration checks | Not required |
| Specification authority | Owner-signed baseline pinned by an operator-protected Git ref; conservative guard against changes to existing clauses, exports and resolved specification dependencies | No logical implication check | Not required |
| Publish | Distinct author and approver signatures, local proof recheck, and one Git transaction comparing both policy and publication refs; same-tree local dependencies only | Not required | Not required |

Fixtures in [source-review](../../tests/fixtures/source-review) exercise
signed publication, self-approval and forged policy rejection, weakened
clauses and transitive predicates, stale dependency and policy attestations,
failed checks, stale strict proof receipts, and blocked test edits. Run
`mise x lean@4.36.0 -- cargo test --locked --offline --test source_review -- --include-ignored`.

## Billing recovery simulation

Rerun with `python3 tests/capability_matrix.py --fixture billing_recovery`.

| Fixture | Type | Run | Plan | Check | CPU build | GPU lowering | Editor |
|---|---|---|---|---|---|---|---|
| `billing_recovery` | A | A | A | A | U | U | A |

The [billing fixtures](../../examples/packages/billing-recovery/src/scenarios.tes)
run in the CPU interpreter. This row predates native scalar application
lowering; its CPU build rejected ordered repetition. `cuda-tree` lowering
rejected the map used by the fake provider. The successful check is static
(`--no-lean`). The probe's run cell records interpreter acceptance;
`cargo test --test billing_recovery` asserts the individual scenario outcomes.

## Durable continuation eligibility

| Surface | Support |
|---|---|
| CPU scalar frontend, `tessera durable PATH WORKFLOW VERSION` | Checks named relative timers in the entry's direct statement sequence. Reports acquisition, suspension and next use for ineligible values and effects where applicable. |
| Rust `OrderedPlan::durable_plan` | Same check, a versioned manifest, typed state encode/decode, and the current compilation's separate slot linkage for a recovery driver. No SQLite or CUDA dependency. |
| Rust `OrderedPlan::durable_cpu_artifact` | Generates standalone native start/resume functions with checked live-slot codecs for named relative timers. Resumes across processes without source. The driver supplies timer completion and persistence. |
| [CPU `--profile durable`](../../GUIDE.md#deploy-a-durable-timer-workflow) | x86-64 GNU/Linux; named relative timers, bundled SQLite, one writer, explicit provisioning and automatic recovery. Requires `--workflow NAME --schema-version VERSION` at build time and `--journal=PATH` at launch. |
| [Native timer upgrades](../../GUIDE.md#upgrade-and-checkpoint-a-timer-journal) | Exact program and schema pin on normal startup. Explicit atomic migration from a trusted source descriptor: higher version, stable timer order and live fields, matching codecs or wider direct `Int` bounds. Checkpoint validates recovery and retires completed timer intent payloads, retaining deadlines for pending timers, exact input deduplication, and operation IDs. |
| Native artifact with `CpuArtifact::include_sqlite_journal()` | The unified locked Cargo build can link the generated frames and bundled journal together. A Rust host can commit frame bytes and timer intents, reopen, and resume. |
| [Rust `workflow_audit`](../../GUIDE.md#query-durable-workflow-operations-and-attempts), `durable-sqlite` | CPU hosts and standalone Rust drivers that opt in: source-linked operation and attempt queries, per-workflow and per-channel grants, bounded diagnostic loss and sealed transition replay into fresh SQLite. Generated timer drivers do not emit these records automatically. |
| Ordinary interpreter, CPU launcher and CUDA execution | No automatic durable timer dispatch or journal integration. |

Run `cargo test --locked --offline -j2 --test durable_continuations`.
The fixtures cover live-slot schemas across code movement, incompatible and
malformed state, and refusal of sockets, file loans, process-local identities,
secrets and unclassified effects. `cargo test --locked --offline -j2 --test native_durable_frames`
compiles the generated artifact and exercises cross-process resume and corrupt
frame rejection. See the
[guide](../../GUIDE.md#check-durable-continuations) for the supported subset.
`cargo test --locked --offline --features durable-sqlite -j2 --test workflow_audit`
checks queries after journal reopen, identical recovery with forced trace
loss, isolated transition replay, and refusal of denied or incomplete reads.

## Information flow

| Surface | Support |
|---|---|
| CPU scalar interpreter, typed `Secret` | Classified payloads propagate through aggregates and helper boundaries. Classified conditions, formatting and provider sinks are rejected. Classified runs cannot be inspected or recorded. |
| CPU ordered scalar interpreter, embedded `FlowPolicy` | Tracks untrusted arguments, provider results, aggregate and control dependencies. Refuses untrusted authority and disclosure of protected file/stdin read outcomes. Tasks, streams and scoped file operations are refused in this mode. |
| Protected provider release | Embedding host requests a release; operator, package and delegation grants and an accepting audit sink are required before dispatch. The release does not endorse integrity or enable run observation. |
| SQLite journal (`durable-sqlite`) | `commit_classified` admits only host-labeled public transitions. Generated timer frames separately reject `Secret` values during compilation. |
| PostgreSQL journal (`durable-postgres`) | `commit_classified` and transaction staging apply the same public-only rule; extension SQL is trusted host code. |
| Standalone native CPU, CUDA | No binding policy support; existing typed `Secret` plans are refused by native scalar lowering. |

Run `cargo test --locked --offline -j2 --test information_flow --test secret_data`
for the CPU fixtures. See the [guide](../../GUIDE.md#restrict-information-flow-in-an-embedded-application)
for policy setup and enforcement limits.

## Transactional workflow journal

Upgrade tests interrupt migrations and checkpoint commits and verify
rollback on validation errors. Run `cargo test --locked --offline --features
durable-sqlite -j2 native_cargo::upgrade_tests` for generated timer upgrades,
pending deadlines and corrupt state rejection.

| Entry point | Support |
|---|---|
| Rust CPU host, `--features durable-sqlite` | Single writer, local bundled SQLite; atomic state, event and ordered intent commit. `workflow_events::Store` adds application checkpoints, absolute timers, named signals, cancellation, and deduplicated receipts. Tested on Linux. |
| Rust CPU host, `--features durable-postgres` | Shared journal on a synced PostgreSQL 17+ primary via system libpq; serialized writes per schema, snapshot reads, and atomic workflow and host extension writes. Tested on Linux with PostgreSQL 18.7. Higher-level workflow APIs, compaction, and migration use SQLite. |
| PostgreSQL lease API | Server-time acquisition, renewal and fenced completion per workflow. Replacement increments the epoch. External effects require provider fencing or reconciliation. |
| Default CPU build | Neither storage feature is enabled; no SQLite or libpq linkage. |
| Standalone CPU `--profile durable` | Links bundled SQLite on demand, independently of the compiler's `durable-sqlite` feature. The native worker uses an exclusive journal and validates the compiled identities before resuming. |
| Generated standalone CPU fulfillment driver | Can link the bundled SQLite event store with `CpuArtifact::include_workflow_events`. Application frame codecs and provider recovery belong to the driver. The native named-relative-timer driver is separate. |
| [Isolated fulfillment gate](../../GUIDE.md#verify-fulfillment-across-crashes-and-upgrades) | Two generated worker versions, real SQLite journals and an independent test provider. Exercises process termination, payment reconciliation, duplicate carrier messages, operator evidence and explicit payment-stage upgrade. Production timer builds omit the test controls. |
| Tessera interpreter and ordinary CPU application | `std.workflow` supplies pure wait descriptors and deadline comparison. Application code does not access SQLite through these helpers. |
| CUDA | No durable workflow journal integration. |
| Rust CPU host, `PostgresJournal::{create_replicated, open_replicated}` | Opt-in `remote_apply` with one named synchronous streaming physical standby. Successful workflow acknowledgments survive loss of the primary when the operator stops/fences it and promotes that standby. Protected operations refuse reduced protection, including promotion without a replacement standby. Tested on Linux with PostgreSQL 18.7. |

Run `cargo test --locked --offline --lib --features durable-sqlite -j2 journal::sqlite::tests`
with the [guide's build environment](../../GUIDE.md#store-workflow-transitions-in-sqlite).
The Rust fixtures cover restart after a process kill, duplicate inputs,
writer exclusion, corruption, incompatible versions, and SQLite disk-full
behavior at a page limit. `cargo test --locked --offline --features
durable-sqlite -j2 --test workflow_events` covers multi-day downtime, wall
clock changes, exact deadline ties, late and duplicate signals, cancellation
races, corrupted checkpoints, and acknowledged input recovery after process kill.
`cargo test --locked --offline --features durable-sqlite -j2 --bin tessera
standalone_workflow_events` compiles and reopens the same event store from a
standalone binary. See [the workflow API guide](../../GUIDE.md#save-fulfillment-waits-signals-and-cancellation).


## Workflow activities

| Entry point | Support |
|---|---|
| Tessera CPU interpreter and standalone CPU executable | Pure `std.workflow` retry policy, capped backoff, and decision for uncertain delivery. |
| CPU provider host, `--features durable-sqlite` | Durable intents, attempts, replies, reconciliation and operator evidence. A standalone host can embed the activity protocol with the SQLite journal. |
| CPU activity audit, `--features durable-sqlite` | [Source-linked operation and attempt queries](../../GUIDE.md#query-provider-activity-history) over the actual `Activities` journal, including after reopen or bounded trace loss. Requires host-provided workflow grants and a trusted source map. No activity replay or query CLI. |
| CUDA | No durable provider activity execution. |

The [activity guide](../../GUIDE.md#recover-provider-activities) links
the SQLite and Tessera policy fixtures. The provider ledger fixture uses
a separate database and covers lost replies, same-key deduplication, blocked
blind retry, exhausted backoff, and a failed compensation resolved by an
operator.

## Distributed recovery

Run `just distributed-release` with the [private PostgreSQL fixtures](../../GUIDE.md#share-a-workflow-journal-in-postgresql)
for paired workflow transitions, rejection and rollback, concurrent stale and
duplicate submissions, schema and snapshot isolation, immediate server restart,
and write/transaction bounds. Lease fixtures exercise contested acquisition,
worker process replacement, expiry during completion, database write guards,
and a committed renewal whose reply is lost to a partition. The provider
fixture installs the replacement epoch before dispatch and recovers a prior
receipt across epochs. Host integrations must require downstream fencing or
reconcile external effects. The replicated fixture also covers acknowledged
workflow signals and deduplication on a promoted standby, rejection of weaker
settings or a disconnected standby, and ambiguous commits after cancellation of
the synchronous wait. Replicated handles require durable storage on both
servers; the API checks primary settings and standby progress, while standby
configuration, promotion and fencing are operator responsibilities. Worker
leases, external dispatch and loss of both servers remain outside the guarantee.

## Checked repair candidates

[`case repair`](../../GUIDE.md#minimize-failures-and-check-a-repair)
rechecks staged candidates against an independently supplied reference.

| Fixture input | CPU interpreter | Native executable | CUDA |
|---|---|---|---|
| Integer and real vectors | Check original input and a deletion-reduced witness where found; includes checked F32 overflow | Not run | Not run |
| Public JSON-readable event sequence | Check original history and a deletion-reduced history where found; retain the first checked failure's source site | Not run | Not run |
| Generated local repair | Propose up to 12 single-token edits at baseline failure sites; compile in memory and check all original and reduced fixtures | Not run | Not run |
| Secret-dependent or provider-backed entry | Rejected before executing trials | Not run | Not run |

`cargo test --offline --locked --test repair_cases` exercises the positive and
negative [repair fixtures](../../tests/fixtures/repair), including a failure
inside a package dependency, a candidate that fixes only the reduced input,
nearby bounds and arithmetic edits, and a failure with no supported edit.
The report is bounded fixture evidence and requires no CUDA or Lean.
