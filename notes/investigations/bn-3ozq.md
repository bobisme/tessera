# Release comparison: hold native CPU rollout

**Final.** Case `case-1jl`, closed 2026-12-21. Answer `concl-by0`, validated by a self-review in the same session (`rev-amv`).

Keep Rust as default. The ordered native emitters built much faster on
this host. LLVM missed the 10% standalone execution budget twice on
filtering and matrix multiplication. A repeat Cranelift text build
crossed 50 ms. These results supersede the earlier small-build pass for
rollout decisions. They qualify the measured revision only.

## Build and edit latency

At `a472d983`, the worst original Cranelift build p95 was 40.245 ms,
then 51.091 ms. The only retained miss was text sample 9 in the repeat
(median 26.531 ms). One observation cannot establish a persistent
regression. Repeat matrix build MAD reached 15.99%. Investigate the tail
before promotion; leave every sample in the record (`obs-psc`).

| Backend | Edited build median, ms | Build + run, ms | Repeat build + run, ms | Peak build KiB across both grids |
|---|---:|---:|---:|---:|
| Rust | 732.99 | 733.38 | 751.64 | 222,976 |
| Cranelift | 23.59 | 23.91 | 32.58 | 21,124 |
| LLVM | 63.75 | 64.13 | 69.62 | 88,212 |

Each edit changes a constant and checks the new value. Build + run is
the median of paired wall-time sums, excluding editing and harness time.
The first grid's edited executables were 4,610,552 bytes for Rust and
688,952 bytes for both native emitters (`obs-1r9`). Compiler processes
and destinations were fresh; the prebuilt runtime was already present.
First invocations are recorded separately, with no filesystem cache flush.

## Execution

Standalone LLVM median divided by Rust median (`obs-p9x`, `obs-psc`):

| Original input | First | Repeat | LLVM faster pairs |
|---|---:|---:|---:|
| Filter | 1.189 | 1.241 | 1/11, 1/11 |
| Matrix product | 1.188 | 1.199 | 0/11, 1/11 |
| Unicode | 0.615 | 0.641 | 11/11, 10/11 |

The repeat branch ratio of 1.110 is uncertain (4/11 faster and 24.33%
MAD). Cranelift also regressed on the original filter, arithmetic chain
and matrix product in the first run (1.261×, 1.757× and 2.512× Rust).
The arithmetic chain used ordered lowering. The original LLVM filter
used 3,152 KiB against 2,672 KiB for Rust in the first grid.

Assuming fixed median costs, Rust recovers its extra build cost after
roughly 1,108–1,385 standalone filter runs or 6,213–6,566 matrix runs.
These estimates divide the build saving by the process penalty and
round up. They do not predict resident call counts.

The separate instrumented resident comparison also flagged filtering
and matrix multiplication on all three input sets, and long Unicode
on the original set (`obs-kk2`). The launchers differ in admission,
ownership, dispatch and staging. The Rust filter uses its successful
optimized path. Native array timing includes staging; scalar timing
uses prebound words. Treat these as leads for investigation. See the
[staging ablations](bn-jgq0.md) for allocation controls.

## Reproduce

Use the [release compiler build](bn-3ixv.md#reproduction-and-limits)
at `a472d983` with the experiment files, Threadripper 9970X, CPU 6,
GNU/Linux, rustc 1.100.1, clang 23. No parallel speedups are included.

```sh
p=performance/native-ir/research
CUDA_VISIBLE_DEVICES= taskset -c 8-15 python3 -B "$p/qualification.py" > target/grid.jsonl
python3 -B "$p/qualification.py" target/grid.jsonl
CUDA_VISIBLE_DEVICES= taskset -c 8-15 python3 -B "$p/qualification_resident.py" > target/resident.jsonl
python3 -B "$p/qualification_resident.py" target/resident.jsonl
```

Both scripts pin measurements to CPU 6 after package construction.
`qualification.jsonl`, `qualification-repeat.jsonl` and
`qualification-resident.jsonl` beside the scripts retain 720 builds,
2,016 standalone runs and 972 resident samples. Original inputs use seed
7463, held inputs 19871, and new inputs 63371 (8,191 lanes, 23²
matrices, equal branch operands and short Unicode). Sample zero is
excluded. Nearest-rank p95 is the maximum of eleven rotated measurements;
resident measurements are averages over loops lasting at least 30 ms.
Every sampled output matched its expected value. These successful
inputs do not exercise failure order or effects. Run the separate
[conformance gate](../../tests/fixtures/native_conformance.md) on
the actual candidate, especially after diagnostic or runtime changes.

One host. Stock resident Rust uses native CPU flags; packaged code uses baseline x86-64.
Terra independently recomputed all three summaries.
No independent timing run. Resident instrumentation differs across backends and cannot identify a cause.
