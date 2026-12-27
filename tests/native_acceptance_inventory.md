# CPU acceptance inventory

The machine-readable rows are in `native_acceptance_inventory.json`. They are
representatives, not a complete language inventory or a statement that the
trial implements every row. The suite-level inventory is
`native_cpu_suite_manifest.json` (version 1); its runner executes existing
tests rather than reimplementing them. `required` means the roadmap needs eventual
behavioral parity; it does not imply that the current production Rust CPU
backend already accepts the fragment.

From the repository root, with Rust installed:

```sh
cargo build --no-default-features --bin tessera
python3 tests/native_acceptance_inventory.py --execute
python3 tests/native_cpu_suite_manifest.py --run all
cargo test --no-default-features --test failure_order --test native_deployment
```

The suite runner rejects zero-test and ignored-only results and can select a
single row with `--run ID`. All rows use no default
features; durability additionally enables the optional `durable-sqlite`
feature, which is still CPU-only. A release namespace gate requiring
bubblewrap and unprivileged namespaces remains separately ignored by default.
The unsupported profile rows assert existing rejection behavior, not eventual
permission to reject a required language feature. Each row names its owning
roadmap bone. The suite manifest covers arithmetic, views, attention, strict
failures, effects, deployment, tasks, providers, durability and applications.

The runner builds a fresh standalone Rust CPU executable for each executable
row, executes it and the interpreter, and checks output or structured failure
class, operation, declaration span and logical index. Rows may still name
a documented stock build rejection, which is checked separately. Deployment rows are
not executed by this runner; `native_deployment` contains the standalone and
dependency-inventory tests, including an ignored namespace isolation release
gate. The runner does not check effect ordering.

## Per-row CPU backend gate

In a row with `beyond_64_bits` an Int needs more than 64 bits. `run` gives the
exact value, and native builds stop with an error that names their limit. Rows that need only some step that
fails use I64, which keeps its failure.

`native_cpu_coverage.py` executes the acceptance rows and the supplemental
cases in `native_cpu_coverage.json` with the interpreter and the packaged
Cranelift and LLVM emitters. The three have to agree with each other and with
the frozen result. Build the CLI and distribution
stager from the same checkout on x86-64 GNU/Linux with the system C
toolchain and the [LLVM helper](../notes/language/native-backend-guide.md#build-the-llvm-helper):

```sh
export CUDA_VISIBLE_DEVICES= CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cargo build --locked --no-default-features --features native-cranelift -j4 \
  --bin tessera --example native-runtime-distribution
report=$(mktemp)
python3 tests/native_cpu_coverage.py > "$report"
```

The runner stages a fresh matching runtime, requests dependency inventory for
every artifact, and emits JSON even when the gate is blocked (exit 1).
`--cli` and `--distribution` select existing executables instead of the defaults
under `CARGO_TARGET_DIR` or `target/debug`. They do not build or validate the
executables' source provenance, and they do not select the fixture checkout or
the Cargo build used by the Rust suites. Use matching binaries built from the
checkout under test; do not replace them or edit the checkout during a replay.
The report records their resolved paths and SHA-256 digests along with the
fixture checkout's `revision` and `dirty` flag (including untracked, non-ignored
files). The checkout fields do not certify where either executable was built.
Keep the report outside the checkout to avoid counting it as untracked.

Rows cannot serve requests, because `tessera run` binds no transport. The rows
`sockets-unbound` and `app-http-worker` cover only the build and the missing
grant. `native_network.rs` covers the socket operations. Its test
`the_http_service_answers` sends requests to `worker.tes` of the example package.
`socket_waits.rs` covers what other tasks do while one waits for a socket.

### Frozen results

`native_cpu_frozen.json` holds what each row gives: program, arguments and
input, then exit status, stdout, stderr, the report with `--json` if the run
fails, and the files that are left. The Rust backend agreed with all of it when
it was written, on 2026-12-27. It stands in for the Rust column of the gate, so
that `run` and native builds cannot change a result together without anybody
noticing (bn-2xlfl). The outcomes in `user-programs` have the same form. Where a build stops because
an Int needs more than 64 bits, `builds` holds what it does instead.

```sh
python3 tests/freeze.py
```

- Only this command writes them. It builds the rows of the gate with the Rust
  backend too, and does not write a row on which an engine disagrees, but names
  it. `native_cpu_coverage.py --freeze --row ID` writes one row.
- A row in the mapping states the class of its failure in `expected`. It has no
  outputs, since they would have to be changed by hand.
- A new row, or a row whose program, arguments or input change, blocks the gate
  until it is frozen again.
- A changed result is a change of the language. The commit says why.
- With `TESSERA_TEST_RUST=1` the gate builds every row with the Rust backend
  again and compares it as well. The Rust tests of the suite-level manifest
  always use that backend.

`--validate` checks the mapping and the inputs of the frozen results without
running anything. Repeat `--row ID` for a
smaller replay, or give `--part ci` for the rows that CI replays, which are
listed under `parts` in `native_cpu_coverage.json`. Exit 0 with `gate:
"partial"` means only the selected cases had no blockers. A full parity pass requires `scope: "full-inventory"` and
`gate: "pass"`. The full run also executes each required exact Rust test from
the suite-level manifest, with its documented CPU-only features. These tests
build under `native-coverage-suites` inside the Cargo target directory, so
they cannot replace the CLI built with the Cranelift feature.

Two suites are blocked because no packaged build can run them yet. Bob decided
that they may stay so when native becomes the default. `accepted_for_switch`
names each gap with the text of its `missing`, the decision and a bone. With
`--for switch` the full run exits 0, with `gate: "pass-with-accepted-gaps"`, if
nothing else blocks it, and lists the accepted gaps in `accepted_blockers` and
on stderr. A gap is accepted only while it is the only fault of its suite: a
failing Rust suite, a mapped case that no longer matches or a failing release
test blocks as before. If the text of the gap changes or it closes, the runner
refuses the list until there is another decision. A single case is never
accepted. Without the option both suites block; that is what has to pass before
the Rust backend is retired.

The eight ordered-effect cases use `--native-effects` only for the two
packaged emitters. They require the provider launcher and an inventory
declaring stdout alone. All four paths receive `--stdout` at execution.
For bindings, arguments, pipelines and fields, each pair checks an initial
overflow and a later division failure. Only the committed line may appear.
Refusing an unsupported result layout blocks that case even if the other
three contexts agree.

The file rows add `--fs-root` for a checked-in directory and exact `--read`
keys. Each row declares its `host_effects`, and the inventory must match. They
pin denied, escaping, symbolic-link and missing keys as well as successful
scopes, streams and bounded reads. The contract rows build, delete the source,
then check that a false precondition commits nothing after its clause.

The task rows use `--native-tasks` for packaged builds. They pin the
ordered result, cancellation outcome and the first failing child's task
path. The CI workflow runs these alongside other supported rows and archives
`packaged-subset.json`. A release decision still requires the full inventory.

Each case records the commands, exit status, and captured streams (with
checkout and scratch paths replaced by `<repo>` and `<stage>`).
Comparisons distinguish exit status, published output and committed effects,
diagnostic protocol, class, operation, provenance, logical index, message and
other structured fields. The interpreter and each executable are also checked
against the fixture's pinned success output or failure class and operation,
including the first logical index where known. Failures expect empty stdout
unless the fixture specifies committed output. A packaged diagnostic can
agree with the interpreter and still disagree with Rust; both comparisons
are retained. Message-only drift still blocks full parity.

Expected refusal controls must reject with the expected class and message
without publishing an executable or inventory. A control may also pin the
refused operation, its declaration line and its call line, in that order, and
may build with `--native-effects` or `--native-tasks`. The
`open-file-absent` and `scoped-file-absent` rows run the same shapes without the
file, so those refusals are not explained by the surrounding program.

A `native_gap` row pins a native refusal of a program that the interpreter and
Rust both run. It is reported as `native-gap` and always blocks; a suite that
maps one must keep its `missing` text. The row becomes `gap-mismatch` once an
emitter accepts the program, so a pin cannot outlive its gap.

`native_staging` rows rerun each packaged executable with
`TESSERA_NATIVE_ARRAY_STATS=1` and compare how many arrays the launcher
allocated and freed, and the bytes of all arrays at most and at the end. In `view-shared-and-compacted` the slice shares its parent and
only `compact` allocates; copying the slice or aliasing the compacted result
changes the count.

`release_tests` in a suite mapping are run by name, including tests ignored by
default. The deployment suite requires the isolated distribution test, which
needs bubblewrap, strace, unprivileged namespaces, the LLVM helper and a `TMPDIR`
outside tmpfs. A host without them blocks the suite.

Unsupported required
features remain blockers even when the interpreter or Rust handles them.
Private ABI/ownership probes and interpreter-only cases do not fill packaged
cells. The suite mapping names missing packaged evidence explicitly; even a
passing representative cannot replace an unmapped part of a larger suite.
The canonical view, reshape and scalar Unicode
lowercase rows pin their output without claiming coverage of the corresponding
full Rust suites. For example, the `2×3` to `3×2` reshape keeps input order
rather than transposing it.

The flat collection rows cover an order-sensitive fold, an integer sequence
map and ordered map entries after duplicate-key replacement. The `flat-seq-*`
rows run the integer fields of `tests/fixtures/seq-transforms.tes` (`get`,
`set`, `partition`, `interleave`, `scanAfter`, `scanWithSeed`) separately and
as one named record, plus `mapIndexed`, `append`, `concat` of a literal and of
a selecting map, an Int literal, `slice` and `filter`. Failure rows pin
overflow, callback division by zero, slice and filter diagnostics, and which
of two failing steps reports first. Nested collection values, text elements
and row pipelines in the collections suite still lack packaged evidence.

The source-removal smoke case does not replace the isolated distribution
release test. This gate reports coverage and parity only.

Other existing gates cover substantially more than this seed inventory:

| Surface | Existing executable evidence | Roadmap boundary |
| --- | --- | --- |
| CLI, type, plan, check, editor and CPU build capabilities | `tests/capability_matrix.py`, `tests/fixtures/backends/matrix.json` | `bn-hz2w`, `bn-1yl9` |
| Applications, providers, storage, interfaces, lifetime | `tests/workload_gates.py` and its suite mapping | `bn-ify7`, `bn-3kk7`, `bn-1fq0` |
| Strict first failures, source origins, printed effects | `tests/failure_order.rs`, `tests/fixtures/first-failure-order.tes` | `bn-1z5y`, `bn-2nf4` |
| Generated binaries, dependencies and clean deployment | `tests/native_deployment.rs`, `tests/support/clean_cpu.rs` | `bn-3q71`, `bn-2ax7` |
| Array views, attention and memory | `tests/array_view.rs`, `tests/attention.rs`, `tests/memory.rs` | `bn-368a`, `bn-1fq0` |
| Unicode and collections | `tests/std_text.rs`, `tests/collections.rs` | `bn-1w26` |

Existing differences are not trial regressions. Top-level vector contracts
such as `examples/contract.tes` build on all three CPU paths (bn-3bnx);
helper-scoped clauses, rank properties and real-valued targets still refuse
to build. For sum overflow the interpreter and stock declaration objects agree, but
the human-readable message line differs (see `notes/investigations/native-oracle-samples.json`).
Trial launcher input parsing and diagnostics are narrower still; see
`performance/native-ir/README.md`. CPU-only does not mean host-independent:
generated artifacts need the platform and system libraries described by their
deployment tests.
