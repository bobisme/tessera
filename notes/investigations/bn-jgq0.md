# Native pass selection for short builds and repeated calls

**Final.** Case `case-1q5`, closed 2026-12-21. Answer `concl-374`, validated by a self-review in the same session (`rev-1u0`).

Keep ordered lowering as the default and comparison mode for both
emitters. For repeated pure pointwise chains ending in a sum, try
`--native-fusion`. Fusion won every resident pair on both runs, but
these two programs cannot establish a general default. LLVM paid
6.22–8.87 ms extra per build; Cranelift differences were below the 5%
tie threshold. Keep `TESSERA_NATIVE_REUSE=1` experimental.

## What changed

First run, median microseconds for 65,536 integers (`obs-2ga`, `obs-2ty`):

| Chain | Emitter | Ordered | Fused | Reuse requested |
|---|---|---:|---:|---:|
| Scale | Cranelift | 1,225 | 143 | 1,222 |
| Scale | LLVM | 190 | 22 | 191 |
| Three additions | Cranelift | 1,538 | 162 | 1,516 |
| Three additions | LLVM | 303 | 25 | 294 |

On repeat, the LLVM scale build rose from 85.40 to 91.62 ms, and a
resident call fell from 192.69 to 21.49 µs (`obs-1vv`). At those medians
the extra build cost pays back in about 37 calls. This estimate assumes
the same bound input and excludes repeated process startup. Reuse saved
one of three staging allocations for the addition chain. Neither staging
buffer could be recycled on the scale chain; fusion eliminated both.

The fresh 4,093-lane vector also favored fusion in all pairs, as did
three lanes and first- and last-lane addition overflow. Those failure
times measure diagnostic latency. Retain ordered fallback for barriers.
In particular, reject reuse on fused plans. Keep range elimination
private pending representative proof coverage and revalidation cost.
The [sum](bn-3ixv.md) and [matrix](bn-22w5.md) probes exceeded adverse
budgets. Strict floating reductions stay ordered.

## Reproduction

Use `b1896f3d` plus the [driver](../../performance/native-ir/research/pipeline.py)
on the same [release toolchain](bn-3ixv.md#reproduction-and-limits).
Run `taskset -c 8-15 python3 -B performance/native-ir/research/pipeline.py`
from the repository root, redirect stdout to a JSONL file, then give
that file as the sole argument to the script. It pins measurements to
CPU 6 after package construction. The adjacent `pipeline.jsonl` and
`pipeline-repeat.jsonl` each contain 96 builds and 720 execution samples.
Discard sample zero for summaries, rotate eleven pairs, and retain every
outlier. Nearest-rank p95 is the maximum. Each execution sample repeats
for at least 30 ms and checks its final reply against the interpreter.

Resident timing excludes parsing and includes scalar formatting. This is a modified measurement launcher.
The timer includes staging, admission and cleanup. The first run lacked
the repeat's separate allocation check and its bypass of the timing loop.
Terra recomputed both summaries independently.
No independent timing run. The repeat adds an allocation probe and changes launcher code size.
