# Native CPU follow-up experiments

## Rollout replay

Use a clean x86-64 GNU/Linux checkout with cached dependencies and the
[LLVM helper](../../../notes/language/native-backend-guide.md#build-the-llvm-helper); revisions before it
need `clang-23` instead.
At `40355eb6` the inventory exits 1 with the incomplete coverage recorded
in `coverage-40355eb6.json`. Keep this result separate from the timing runs.

At `4f7fdcd9` (`coverage-4f7fdcd9.json`) all 56 gated cases match on Rust,
Cranelift and LLVM, and every mapped Rust suite passes. The gate still exits 1:
15 of the 16 required suites lack packaged evidence, listed under `missing` in
`tests/native_cpu_coverage.json`. This says nothing about the timing budgets
in `bn-1fhd`. Home directory paths are replaced with `<home>`.

```sh
export CUDA_VISIBLE_DEVICES= CARGO_NET_OFFLINE=true
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
taskset -c 8-15 cargo build --locked --no-default-features --features native-cranelift \
  --bin tessera --example native-runtime-distribution -j4
TMPDIR="$PWD/target" taskset -c 8-15 python3 -B tests/native_cpu_coverage.py > target/coverage.json
```

Run the grids sequentially. The harness pins measured processes to CPU 6.
Use the accompanying `qualification_gate.py` with the saved grids or a fresh
pair. It summarizes timing and does not decide coverage or release approval.

```sh
export CUDA_VISIBLE_DEVICES= CARGO_NET_OFFLINE=true
taskset -c 16-23 cargo build --release --locked --no-default-features \
  --features native-cranelift --bin tessera --example native-runtime-distribution -j4
p=performance/native-ir/research
taskset -c 16-23 python3 -B "$p/qualification.py" > target/first.jsonl
taskset -c 16-23 python3 -B "$p/qualification.py" > target/repeat.jsonl
python3 -B "$p/qualification_gate.py" target/first.jsonl target/repeat.jsonl
```

## Earlier experiments

Run from the repo root on Linux x86-64 after the two release builds in
[the trial README](../README.md). Also install mold and rustup. Use a clean
directory for outputs; scripts write scratch files under `target/`. Measurements
used the trial from 3b9ff931 plus the batch and timing changes here, CPU 6
on the Threadripper 9970X, Linux 7.3.8, glibc 2.44, rustc 1.100.1,
clang 23.1.7, GCC 16.2.1, GNU ld 2.47 and mold 3.0.0.
Other cores were in use. No cache flushing.

```sh
p=performance/native-ir/research
mkdir -p target/repeat
python3 -B "$p/resident.py" > target/repeat/resident.txt 2> target/repeat/phases.txt
python3 -B "$p/builds.py" > target/repeat/builds.txt
python3 -B "$p/batch_check.py"
python3 -B "$p/shapes.py" > target/repeat/shapes.txt
python3 -B "$p/calls.py" > target/repeat/calls.txt
python3 -B "$p/calls.py" --direct > target/repeat/alias.txt
python3 -B "$p/calls.py" --cost > target/repeat/cost.txt
for f in mechanisms storage prefix; do
  rustc --edition 2024 -O -Ctarget-cpu=native "$p/$f.rs" -o target/repeat/"$f"
  taskset -c 6 target/repeat/"$f" > target/repeat/"$f.txt"
done
python3 "$p/summarize.py"
python3 "$p/summarize.py" prefix cost phases
```

The summary reads the archived data beside the script; pass individual
dataset names to narrow it. To summarize a repeat, copy the script to
`target/repeat` and run it there. Timing rows use ns. Round zero is excluded.
With 11 samples the nearest-rank p95 equals the maximum. The ratio denominator
is the row marked `-`. A noisy row or split direction is inconclusive.

* `resident.py` uses a local rustc wrapper only to copy generated `report.rs`
  before the production compiler removes its temporary directory. It builds
  an instrumented copy with identical optimization flags. The input values
  are already constructed. Stock executes generated operators including
  allocation, scalar checks, intermediate destruction and result construction.
  Native code specializes shapes and reuses caller output. Both exclude
  textual rendering. The scalar fixtures emit no warnings. For the filter
  only the result type and formatting change in the copied dispatch.
  The archived `resident.txt` predates separate phase probes. `repeat.txt`
  is a second pass with `phases.txt`: Rust formatting of the computed value
  and an isolated C output calloc/free pair (no page touches). These probes
  cannot subtract internal Tensor allocations from a stock kernel. Each
  timed loop returns its final computed result for independent comparison.
  Compare implementations of the same calculation, with these costs
  included; this cannot isolate the machine code generator.
* `builds.py` times fresh compiler processes with `wait4` and resident
  requests from write to reply. The latter include pipe latency; peak RSS
  is unavailable. No cached SSA or object is reused. The launcher and ABI
  are embedded at compiler build time. Replace the process for a new compiler,
  runtime or linker configuration. The edit test varies source under one path.
  Round zero includes process initialization. The scale cases are chains,
  repeated use of one common input, branch joins and expanded helper calls.
  Counts describe emitted SSA before backend optimization. The trial has
  builder assertions and no separate production verifier.
* `shapes.py` replaces a unique sentinel extent in generated LLVM for four
  numeric families. The third word carries length instead of the unused
  callback. The driver validates extent and input count. Fixed and dynamic
  paths both compile the driver, metadata and IR with clang. Build costs
  are one-shot, exclude graph lowering and are only an estimate for reuse.
  A dynamic build is shared across all lengths in a family. Each fixed
  artifact is a whole executable. No production cache is installed.
* `calls.py` compares separately compiled C helpers against forced inlining
  with the same flags. `alias.txt` uses direct updates through the output
  pointer, `calls.txt` a local accumulator. Failure offsets refer to a
  sentinel, with partial accumulators discarded. Startup is an empty process.
  `cost.txt` includes client compile and link, reusing the helper object;
  `run_kib` is for the allocation workload.
* `prefix.rs` checks 15,625 six-lane signed vectors over five boundary
  values before benchmarking first-error policies. The widened reference
  tests every prefix. Returning only the final widened sum is unsound.
* `mechanisms.rs` models allocation strategies and pure checked arithmetic
  in optimized Rust. `storage.rs` counts requested bytes separately, excluding
  the existing input and allocator overhead. The Arc path retains the first
  buffer once and the result once if it escapes; inspection and the deferred
  closure each take one more reference. The explicit slice probe holds the
  whole owner and reads its first cell. A compact copy owns one cell.
  The checks exercise Rust drops and synthetic failures, not the scheduler.
