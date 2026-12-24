# Examples

Every file in this directory, grouped by what it shows. Commands run from the
repository root with `tessera` on your `PATH`; otherwise substitute
`cargo run --release --` for `tessera`. Integer programs read whitespace-separated
numbers from a file or from `-` (stdin).

New here? Start with [stats.tes](stats.tes) and [day1.tes](day1.tes), then
the [guide](../GUIDE.md).

## Start here

| Example | What it shows | Try |
|---|---|---|
| [stats.tes](stats.tes) | A shared helper (`mean`) and a local binding; the trace computes the mean once. | `tessera inspect examples/stats.tes examples/stats.txt` |
| [day1.tes](day1.tes) | Count frequencies, rank keys and take three, written as named pipelines. | `tessera run examples/day1.tes examples/day1.txt` |
| [day1-glyph.tes](day1-glyph.tes) | The same program in compact glyph notation; `check --against` proves the two agree. See [Two ways to write Day 1](../GUIDE.md#two-ways-to-write-day-1). | `tessera check examples/day1-glyph.tes --against examples/day1.tes` |
| [analyze.tes](analyze.tes) | Several outputs in one record sharing `positive`, `mean` and an indexed sum. | `tessera run examples/analyze.tes examples/stats.txt` |
| [ingest-events.tes](ingest-events.tes) | Filter and join device readings, then group and compute per-site running totals in a standalone CPU binary. | [Build and run with sample input](../GUIDE.md#project-filter-join-and-aggregate-tables) |
| [ingestion-report.tes](ingestion-report.tes) | Stream mixed revision events through validation, migration, join and reduction in one CPU binary. | [Run the fixtures](../GUIDE.md#deploy-a-streaming-ingestion-report) |
| [csv-totals.tes](csv-totals.tes) | Total one column of a CSV file with `std.csv`, one 64 KiB chunk at a time. | `tessera run examples/csv-totals.tes --fs-root=examples --read=runs.csv` |
| [packages/tstat](packages/tstat/README.md) | Summarize and compare benchmark results from CSV files: a complete command-line program in six modules. | [See its README](packages/tstat/README.md) |
| [record-update.tes](record-update.tes) | Change a price while preserving the other fields in two different records. | `echo 10 \| tessera run examples/record-update.tes` |
| [prefixes.tes](prefixes.tes) | Four selections from one input; what the compiler infers about each. See [What can the compiler infer?](../GUIDE.md#what-can-the-compiler-infer) | `tessera run examples/prefixes.tes examples/prefixes.txt` |

## Contracts, checking and synthesis

| Example | What it shows |
|---|---|
| [contract.tes](contract.tes) | A `spec` with `requires`/`ensures` that `check --find-failure` and `test --spec` exercise. See [Check a program](../GUIDE.md#check-a-program). |
| [sort.tes](sort.tes) | Sorting with its specification (a nondecreasing permutation); `check --find-failure` searches for a counterexample. See [Generate a program from a contract](../GUIDE.md#generate-a-program-from-a-contract). |
| [specs/](specs/) | Sixteen holes (`← ?`) with specifications, for `tessera spec` and `tessera synth`: selections (`smallest-three`, `top-three-seven`, `first-three`), frequency rankings (`frequency-summary`, `frequency-ties`), `median`, `distance`, `relations`, `report` and the `tie-gap` completion example with its input. `tie_order.tes` is a helper that `tie-gap` imports. See [verification/README.md](../verification/README.md). |
| [helpers/first.tes](helpers/first.tes) | A small verified helper to import into other contracts. See [Compose reusable helpers](../GUIDE.md#compose-reusable-helpers). |
| [smooth.tes](smooth.tes) | Three stacked sliding windows that the compiler derives into one recurrence. See [Derive a sliding calculation](../GUIDE.md#derive-a-sliding-calculation). |
| [interaction.tes](interaction.tes) | An indexed pair sum whose integer safety depends on the input. See [Inspect integer safety on an input](../GUIDE.md#inspect-integer-safety-on-an-input). |
| [distance.tes](distance.tes), [dispersion.tes](dispersion.tes), [moments.tes](moments.tes), [separable.tes](separable.tes) | Indexed sums `∑i,j` that the compiler rewrites from quadratic to linear time. See [performance/indexed.md](../performance/indexed.md) and [performance/composite.md](../performance/composite.md). |
| [peaks.tes](peaks.tes), [trends.tes](trends.tes), [overlap.tes](overlap.tes) | Fused and specialized pipelines used in the performance studies ([fusion](../performance/fusion.md), [frozen](../performance/frozen/README.md), [circuits](../performance/agents/circuits.md)). |

Try:

```sh
tessera check examples/contract.tes --no-lean --find-failure
tessera spec examples/specs/frequency-summary.tes
tessera synth examples/specs/smallest-three.tes --no-lean --source
```

## Types

See [TYPES.md](../TYPES.md).

| Example | What it shows | Try |
|---|---|---|
| [typed.tes](typed.tes) | A required constant length (`Vec Int[0..255] 8`) and generic helpers. | `seq 1 8 \| tessera run examples/typed.tes` |
| [typed-mean.tes](typed-mean.tes) | An entry signature that makes the result `F64`. | `seq 1 5 \| tessera run examples/typed-mean.tes` |
| [bytes.tes](bytes.tes) | Element bounds from `Int[0..255]` that rule out overflow. | `seq 1 5 \| tessera run examples/bytes.tes` |
| [reciprocal-or-zero.tes](reciprocal-or-zero.tes) | A scalar `if`/`then`/`else` that never divides by zero. | `echo 0 \| tessera run examples/reciprocal-or-zero.tes -` |

## Arrays

See [ARRAYS.md](../ARRAYS.md). Array programs take their dimensions with `--dims`.

| Example | What it shows |
|---|---|
| [matmul.tes](matmul.tes), [real-product.tes](real-product.tes) | Integer `@` and real `einsum` matrix products. |
| [gram.tes](gram.tes), [batches.tes](batches.tes) | `transpose` and products, unbatched and batched. |
| [row-bias.tes](row-bias.tes), [channels.tes](channels.tes) | Broadcasting a row, and per-axis sums over an image. |
| [trace.tes](trace.tes), [scores.tes](scores.tes) | `einsum` contractions: a matrix trace and batched attention scores. |
| [attention.tes](attention.tes), [self-attention.tes](self-attention.tes), [attention-step.tes](attention-step.tes) | Multi-head attention, then a training step with its gradient. See [Transformer attention](../ARRAYS.md#transformer-attention). |
| [stacked-functions.tes](stacked-functions.tes), [batched-symbolic.tes](batched-symbolic.tes) | Transformer blocks as reusable typed helpers, and with symbolic batch sizes. |
| [gradient.tes](gradient.tes) | Loss, gradient and one update for least squares. See [Reverse-mode differentiation](../ARRAYS.md#reverse-mode-differentiation). |

Try:

```sh
seq 1 12 | tessera inspect examples/matmul.tes --dims m=2,k=3,n=2
seq 1 12 | tessera run examples/channels.tes --dims h=2,w=2
```

## GPU and training

See [GPU.md](../GPU.md). These need CUDA and an NVIDIA GPU, except the offline Shakespeare program.

| Example | What it shows |
|---|---|
| [energy.tes](energy.tes) | The first GPU program: a sum of squares, built with `--target cuda-tree`. See [First program](../GPU.md#first-program). |
| [gpu-product.tes](gpu-product.tes), [gpu-gradient.tes](gpu-gradient.tes), [gpu-fit.tes](gpu-fit.tes) | A matrix product and gradients compiled to CUDA. |
| [gpu-mlp.tes](gpu-mlp.tes) with [gpu-xor.input](gpu-xor.input) | Train two matrices on XOR. See [Train two matrices on XOR](../GPU.md#train-two-matrices-on-xor). |
| [char-lm.tes](char-lm.tes) with [char_lm.py](char_lm.py) | A character-level language model, trained from Python. |
| [decoder.tes](decoder.tes), [stacked.tes](stacked.tes) with [decoder.py](decoder.py) | A decoder trained on real text, then a stacked decoder with incremental generation. |
| [batched.tes](batched.tes) with [batched.py](batched.py) | Batched training on Tiny Shakespeare with AdamW. |
| [shakespeare.tes](shakespeare.tes) with [shakespeare_file.rs](shakespeare_file.rs) and [shakespeare_train/](shakespeare_train/) | Offline CPU training on Tiny Shakespeare in Tessera, with its file and random-number providers. See [Offline CPU training](../GPU.md#offline-cpu-training-on-tiny-shakespeare). |

```sh
echo '1 2 3' | tessera run examples/energy.tes
tessera build examples/energy.tes --target cuda-tree -o target/energy
```

## Packages and the standard library

| Example | What it shows | Try |
|---|---|---|
| [packages/](packages/README.md) | Two packages, `stats` and `analysis`, with `pub`, `use … as`, re-exports and a manifest. The [README](packages/README.md) walks through them. | `tessera run examples/packages/analysis examples/stats.txt` |
| [packages/http-service/](packages/http-service) | A pure HTTP handler with a worker model and simulated workload. | `echo 20 \| tessera run examples/packages/http-service/src/workload.tes -` |
| [packages/billing-recovery/](packages/billing-recovery) | A billing workflow that recovers safely from crashes against a fake provider. See [Simulate billing recovery](../GUIDE.md#simulate-billing-recovery). | `tessera run examples/packages/billing-recovery/src/scenarios.tes - </dev/null` |
| [std-stats.tes](std-stats.tes) | `std.stats` with floating-point input. | `tessera run examples/std-stats.tes examples/stats.txt` |
| [std-word-count.tes](std-word-count.tes) | `std.text` and `std.collections` on a string argument. | `echo '["the cat the"]' \| tessera run examples/std-word-count.tes` |
| [log-error.tes](log-error.tes) | Return lines containing `ERROR`. The interpreter prepares the literal once and copies matching lines in order. | `echo '["ok\nERROR disk\nok","\n"]' \| tessera run examples/log-error.tes -` |
| [log-query.tes](log-query.tes) | Supply the search string as the third argument. The interpreter prepares it once per ordered map. | `echo '["ok\nWARN disk\nok","\n","disk"]' \| tessera run examples/log-query.tes -` |
| [log-exclude.tes](log-exclude.tes) | Keep lines that omit the query. An empty query matches every line, so none survive. | `echo '["ok\nDEBUG disk\nok","\n","DEBUG"]' \| tessera run examples/log-exclude.tes -` |
| [log-noise.tes](log-noise.tes) | Drop lines containing either `DEBUG` or `TRACE`. The `quiet` entry also drops `INFO`. | `echo '["WARN\nDEBUG\nTRACE","\n"]' \| tessera run examples/log-noise.tes -` |
| [log-actionable.tes](log-actionable.tes) | Keep lines containing `ERROR` unless they also contain `/health`. | `echo '["ERROR /health\nERROR /api\nINFO /api","\n"]' \| tessera run examples/log-actionable.tes -` |
| [log-query-clean.tes](log-query-clean.tes) | Search for the third argument and ignore lines containing `/health`. | `echo '["ERROR /health\nERROR /api\nINFO /api","\n","ERROR"]' \| tessera run examples/log-query-clean.tes -` |
| [log-queries.tes](log-queries.tes) | Keep lines containing the third argument and omitting the fourth. An empty fourth argument excludes every line. | `echo '["ERROR /health\nERROR /api\nINFO /api","\n","ERROR","/health"]' \| tessera run examples/log-queries.tes -` |
| [pair-loops.tes](pair-loops.tes) | Score each number against all the others. The interpreter runs these quadratic folds on sorted prefix sums when no step can overflow. | `echo '[[7,-2,7,3]]' \| tessera run examples/pair-loops.tes -` |
| [log-matches.tes](log-matches.tes), [log-records.tes](log-records.tes) | Filter or count records containing `ERROR`, `WARN` or `FATAL`. A separator may contain multiple Unicode scalars. | `echo '["ok💡WARN disk💡ERROR retry","💡"]' \| tessera run examples/log-records.tes -` |
| [std-word-count-cli.tes](std-word-count-cli.tes), [std-word-count-stream.tes](std-word-count-stream.tes), [std-file-to-text.tes](std-file-to-text.tes) | Command-line programs that read granted files. See [Bind read access on the CLI](../GUIDE.md#bind-read-access-on-the-cli). | see the guide |
| [std-json.tes](std-json.tes) | Bounded JSON decoding and encoding. See [Bounded JSON](../GUIDE.md#bounded-json). | `echo '["{\"a\":true}"]' \| tessera run examples/std-json.tes` |
| [textFormats.tes](textFormats.tes), [text-format-roundtrips.tes](text-format-roundtrips.tes) | Parse and print text formats with ordinary functions. See [Round-trip text](../GUIDE.md#round-trip-text-with-ordinary-tessera-functions). | see the guide |
| [field-count.tes](field-count.tes), [rune-gather.tes](rune-gather.tes) | Count nonempty fields in a record, and gather characters by position from UTF-8 text. | `echo '["a, ,b", ","]' \| tessera run examples/field-count.tes` |
| [log-markers.tes](log-markers.tes), [log-filter.tes](log-filter.tes), [log-records.tes](log-records.tes), [log-matches.tes](log-matches.tes), [log-selection.tes](log-selection.tes) | Find log lines containing `ERROR`, `WARN` or `FATAL`: flag them, keep them, count matching records in one string, return the matching lines, or count nonempty selected lines. | `echo '[["x ERROR", "ok"]]' \| tessera run examples/log-filter.tes` |
| [std-attention.tes](std-attention.tes) | Attention from `std.linalg` and `std.nn`, with gradients. | `seq 1 12 \| tessera run examples/std-attention.tes` |

## Tests

See [Run native tests](../GUIDE.md#run-native-tests).

| Example | What it shows | Try |
|---|---|---|
| [native-tests.tes](native-tests.tes) | Named tests, example tables and properties next to the code. | `tessera test examples/native-tests.tes` |
| [mutation-killed.tes](mutation-killed.tes), [mutation-survives.tes](mutation-survives.tes) | A table that catches a mutated `square`, and one that doesn't. See [Check whether tests catch a mutation](../GUIDE.md#check-whether-tests-catch-a-mutation). | `tessera test --mutate examples/mutation-survives.tes` |
| [coverage.rs](coverage.rs) | Cumulative coverage of Day 1's operations and branches over three inputs, from the Rust API. See [Test coverage and changed sites](../GUIDE.md#test-coverage-and-changed-sites). | `cargo run --offline --example coverage` |

## State, effects and simulation

| Example | What it shows | Try |
|---|---|---|
| [order-machine.tes](order-machine.tes) | An order state machine with `std.machine`. See [Model state machines](../GUIDE.md#model-state-machines-with-stdmachine). | `tessera run examples/order-machine.tes` |
| [loop-progress.tes](loop-progress.tes) | Prove a retry countdown and distinguish parser completion, an input handoff and fuel exhaustion. See [Check loop progress and termination](../GUIDE.md#check-loop-progress-and-termination). | `echo '2 3 0' \| tessera run examples/loop-progress.tes` |
| [execution-limits.tes](execution-limits.tes) | Run a scan whose prefixes alias the input under exact interpreter work and memory limits. | `echo '[[7,8,9]]' \| tessera run examples/execution-limits.tes --max-work=19 --max-memory=18` |
| [parcel-history.tes](parcel-history.tes) | Reduce a duplicate dispatch to two events. | `tessera run examples/parcel-history.tes --only counterexample` |
| [machine-batch.tes](machine-batch.tes) | Compare independent histories and edited suffixes with sequential scans. | `tessera run examples/machine-batch.tes` |
| [persistent-store.tes](persistent-store.tes) with [persistent_store.rs](persistent_store.rs) | A single-writer JSON store with crash-safe replacement, simulated and run against a real directory. See [Run the single-writer store](../GUIDE.md#run-the-single-writer-store). | `tessera sim examples/persistent-store.tes --json` |
| [replicated-register.tes](replicated-register.tes) | A three-replica register whose merges must keep versions monotone; a Rust driver adds partitions, retries and faults. See [notes/language/programs.md](../notes/language/programs.md). | `cargo test --offline --test replicated_register` |
| [order_service.tes](order_service.tes), [order_service_duplicate.tes](order_service_duplicate.tes) | A concurrent order service checked against a pure state machine in a simulated world, and a faulty entry that ships an order twice, which the machine oracle catches. See [Validate an order service against a machine](../GUIDE.md#validate-an-order-service-against-a-machine). | `cargo test --offline --test order_service` |
| [trace-query.tes](trace-query.tes) | Query a recorded run's snapshot in Tessera. See [Record an integer run](../GUIDE.md#record-an-integer-run). | see the guide |

## Sessions and agents

Python clients of `tessera serve`. Run them after `cargo build --release`.
See [verification/session.md](../verification/session.md).

| Example | What it shows |
|---|---|
| [session.py](session.py) | Synthesize a certified frequency report, optimize it, then promote and run the proven equivalent, all in one server process. |
| [program.py](program.py) | Resumable programming: the server pauses to ask what a field should contain, then proposes specification additions. |
| [report.py](report.py) | Synthesize `specs/report.tes`, show the verified sharing and run it. |
| [refine.py](refine.py) | Refine an underspecified contract by choosing outputs for examples. |
| [median.py](median.py) | Resolve the median boundary with an example, then run the certified result. |

## Research and measurement harnesses

Rust programs used by the studies under [performance/](../performance/README.md).
Run them with `cargo run --release --example NAME`; each study explains its arguments.

| Example | Study |
|---|---|
| [interview.rs](interview.rs), [question_book.rs](question_book.rs), [alternating_questions.rs](alternating_questions.rs), [branch_questions.rs](branch_questions.rs), [conditional_questions.rs](conditional_questions.rs), [conjecture_questions.rs](conjecture_questions.rs), [internal_questions.rs](internal_questions.rs), [recursive_questions.rs](recursive_questions.rs), [sparse_questions.rs](sparse_questions.rs), [width_questions.rs](width_questions.rs), [proof_rounds.rs](proof_rounds.rs) | Learning orders and schedules from questions: [performance/bounds](../performance/bounds/README.md) |
| [relative.rs](relative.rs), [branching.rs](branching.rs), [cycle.rs](cycle.rs), [conflict.rs](conflict.rs), [repairs.rs](repairs.rs), [weighted_repair.rs](weighted_repair.rs), [fill_readings.rs](fill_readings.rs) | Bounds, conflicts and repairs over timestamps and readings: [performance/bounds](../performance/bounds/README.md) |
| [conjecture.rs](conjecture.rs), [law_trial.rs](law_trial.rs), [active.rs](active.rs) | Discover laws from observations and choose informative queries: [laws](../performance/laws/README.md), [active](../performance/active/README.md) |
| [domain.rs](domain.rs), [domain_trial.rs](domain_trial.rs), [infer_trial.rs](infer_trial.rs), [cost_trial.rs](cost_trial.rs) | Domain inference and cost models: [domain](../performance/domain/README.md), [costs](../performance/costs/README.md) |
| [gap_trial.rs](gap_trial.rs), [gap_refine.rs](gap_refine.rs), [gap_properties.rs](gap_properties.rs) | Discover nonpolynomial rules: [gaps](../performance/gaps/README.md) |
| [factor_trial.rs](factor_trial.rs), [transfer.rs](transfer.rs), [retrieval_trial.rs](retrieval_trial.rs) | Factor transfer, circuit transfer and retrieval timing: [shared](../performance/shared/README.md), [circuits](../performance/agents/circuits.md), [retrieval](../performance/retrieval/README.md) |
| [sliding.rs](sliding.rs) | Sliding recurrences: [state](../performance/state/README.md) |
| [array_bench.rs](array_bench.rs), [frozen.rs](frozen.rs) | Array and frozen-kernel benchmarks against Rust: [arrays](../performance/arrays/README.md), [frozen](../performance/frozen/README.md) |
| [field_benchmark.rs](field_benchmark.rs), [rune_benchmark.rs](rune_benchmark.rs), [marker_benchmark.rs](marker_benchmark.rs), [log_filter_benchmark.rs](log_filter_benchmark.rs), [log_records_benchmark.rs](log_records_benchmark.rs), with [bench_support/](bench_support/) for allocation counting | UTF-8 text workloads against hand-written Rust: [fields](../notes/investigations/bn-1dx0/report.md), [rune indexing](../notes/investigations/bn-16ao/report.md), [rune output](../notes/investigations/bn-2d5m/report.md), [markers](../notes/investigations/bn-3ow0/report.md), [filtering](../notes/investigations/bn-2rda/report.md), [record counts](../notes/investigations/bn-17o4/report.md), [matching records](../notes/investigations/bn-zir2/report.md) |
| [train_attention.rs](train_attention.rs) | Repeated full-batch updates of an attention block from Rust: [ARRAYS.md](../ARRAYS.md) |

## Input files

| File | Used with |
|---|---|
| [stats.txt](stats.txt) | `1 2 3 4 5`: stats, analyze and the packages |
| [day1.txt](day1.txt) | Day 1 and the CLI file examples |
| [prefixes.txt](prefixes.txt) | prefixes and many `synth --input` runs |
| [ranking.txt](ranking.txt) | `specs/top-three-seven.tes` |
| [gpu-xor.input](gpu-xor.input) | gpu-mlp |
