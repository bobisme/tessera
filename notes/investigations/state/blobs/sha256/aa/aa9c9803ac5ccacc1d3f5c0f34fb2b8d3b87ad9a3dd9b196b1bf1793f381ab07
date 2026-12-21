# Shared SSA trial

Use one optimized prototype compiler with the production frontend, a shared
prebuilt driver and the same system linker. Compare Cranelift speed mode
and clang -O3 with native CPU settings. Include production Rust compilation
as a separate baseline with the stock runtime and runtime dimension binding.
Specialize the trial at build time. Use the same concrete inputs throughout.

Time five builds per path with fresh destinations after one warmup. Rotate
order. Measure five process invocations (stdin to exit) and five warm kernel
samples for the two new paths. Each warm sample repeats for at least 30 ms.
Use one pinned logical CPU. Include checked sum, integer and F64 energy,
fused arithmetic, dot, matrix multiplication, positive filtering, a helper
with a lazy branch and Unicode scalar counting. Check values and failure
categories against the interpreter, plus targeted priority, boundary, and
unsupported cases. Report failures. Do not infer general backend rankings
from unmatched runtime implementations or from these nine workloads.

## Follow-up protocol: bn-1eyw (freeze before measuring)

Use a single CPU (6 unless overridden), native CPU flags, one untimed
warmup and 11 paired samples in rotated order. Record first invocation
separately for builds (fresh process, uncontrolled filesystem cache).
Report median and nearest-rank p95 wall time; keep RSS in KiB and any CPU
time distinct. Include host, affinity, toolchain versions, revision and
commands. Keep all outliers. Mark comparisons uncertain if median absolute
deviation exceeds 10% of the median or fewer than 9/11 pairs agree on
direction. Rerun noisy cells before changing a default. Treat differences
below 5% as ties. Reject any wrong result, visible effect or first failure.

Use the original nine bench.py workloads (seed 7463), plus held-out seed
19871, 4093 lanes, 17×17 matrices, short Unicode and reversed branch.
Report matched resident kernels apart from parsing, binding, allocation
and formatting where separable. Identify unavoidable allocations, CPU
features, runtime dimensions versus specialization, and unmatched rows.
Target LLVM median within 10% of stock per matched row. Require Cranelift
p95 below 50 ms from process start through link for each original small
program (one source, at most 32 graph steps, release compiler, prebuilt
runtime). Treat larger graphs separately. Require a 10% median benefit
before adding complexity and flag >10% regressions in time or peak memory.
Never use a single noisy measurement to approve a rollout.

For mechanisms use controlled microbenchmarks, separately labelled.
Compare output checksums, error positions and lifetime counters before
timing. Cover tiny and large inputs, empty and irregular lengths, both
failure extremes and escapes. Keep single-core and parallel results apart.
Smoke: from the repo root run `python3 -B performance/native-ir/smoke.py`.

## Optimization controls (bn-3ixv and bn-22w5)

Freeze `research/adverse.py` before tuning. It emits JSON Lines containing
integer inputs in parameter order for `sum` and `matmul` in `check.SOURCES`.
Replay each case against the interpreter and stock first. Retain the first
failure's operation, site and logical index alongside the visible outcome.
Record disagreements separately and block promotion on unresolved cases.
Check the unoptimized and optimized SSA with both object emitters. Measure
every admitted case under the paired protocol above, including rejected
fast-path guards and replay. Include packing and scratch allocation in
each matrix call. Report zero-work and failure cases by latency alone.
Compare each candidate to its own backend with that pass disabled and
to stock; label ISA differences. Test feature-disabled fallback separately.
Keep strict floating-point reductions ordered. This grid is public tuning
data; reserve fresh inputs for release qualification.
