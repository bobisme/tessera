# Native CPU experiments after the shared SSA trial

**Final.** Case `case-1ya`, closed 2026-12-21. Answer `concl-1rd`, validated by a self-review in the same session (`rev-14q`).

## Summary

Keep Rust as the production reference. Small Cranelift builds cleared
the 50 ms target, but large graphs need a separate budget (`obs-21o`).
Filtering, matrix multiplication and long text all missed the LLVM resident
target (`obs-vbo`). Prototype algorithms, allocation and shape policies differ.
No production default change follows.

**What to do:** Start with runtime extents, calls over entire buffers and
checked loops that can exit early. Reuse private dead storage where proven
safe. Preserve the existing optimized Rust algorithms as baselines. Treat
the linker and matrix kernels as separate optimization opportunities.

## Findings

### Resident execution (bn-2hn8)

Median microseconds per call after input construction, 11 samples per
cell, rotated order. Each triple is **stock Rust / Cranelift / LLVM**.
The first set uses 65,536 lanes, a 64-square matrix and a 65,536-scalar
string. The held-out set uses 4,093 lanes, a 17-square matrix, a two-scalar
string and the opposite branch (`obs-vbo`, `src-2ww`).

| Program | Original | Held out |
|---|---:|---:|
| Sum | 114.62 / 48.90 / 48.95 | 7.22 / 3.05 / 3.04 |
| Squares | 356.95 / 102.76 / 27.02 | 22.13 / 6.36 / 1.65 |
| F64 energy | 420.36 / 98.95 / 44.35 | 25.63 / 6.10 / 2.78 |
| Positive sum | 2.50 / 51.45 / 16.01 | 0.16 / 3.09 / 0.99 |
| Fused arithmetic | 954.87 / 197.56 / 51.52 | 53.89 / 12.27 / 3.24 |
| F64 dot | 416.45 / 98.40 / 44.73 | 25.96 / 6.12 / 2.81 |
| Matrix product | 8.37 / 415.91 / 127.96 | 1.07 / 7.83 / 2.41 |
| Branch | 0.0389 / 0.0018 / 0.0011 | 0.027 / 0.002 / 0.001 |
| Text | 3.80 / 30.47 / 30.46 | 0.026 / 0.003 / 0.003 |

Each path returned its timed result for comparison against Python. The
second pass (`src-3i5`) confirmed all three large regressions. The stock
matrix formatter alone took 69.22 µs; a separate untouched C output
allocation and free took 0.115 µs (`src-19u`). Neither belongs in the
resident loop. Generated Rust constructs tensors and drops intermediates;
the trial preallocates outputs and specializes dimensions. Tiny branch
times are particularly sensitive to harness overhead. These comparisons
cannot isolate code generation. To do so, match buffer ownership, runtime
guards, array algorithms and Unicode services first.

### Builds and shape binding (bn-3a1v, bn-grl2, bn-1hze)

`summary.txt` lines 198–201 (`obs-21o`):
```text
builds edit clif 12163485.000 12500331.000 1.78 1.000 -
builds edit mold 8869003.000 10571893.000 1.18 0.729 faster
builds edit batch 11225785.000 12583196.000 2.49 0.923 faster
builds edit batch-mold 7924262.000 8953009.000 2.49 0.651 faster
```

The first two numbers are median and p95 ns. On one edited scalar program,
mold cut 12.16 ms to 8.87 ms. The first mold build took 23.67 ms versus
12.26 ms with GNU ld. A warm compiler alone saved under 10%. Test mold
on more workloads before packaging it. The batch prototype recompiles
each input; it does not test cache invalidation or have a persistent cache.
Compiler, runtime or linker changes require a new process.

The nine small Cranelift p95 values were at most 13.19 ms. At 128 generated
steps all four Cranelift medians stayed under 17 ms. At 1,024 they were
74–97 ms, versus 244–339 ms for LLVM. The branch case emitted 3,073 blocks
and 22,545 values. Cranelift spent 10.27 ms on the frontend, 2.78 ms
lowering, 72.14 ms emitting and 9.36 ms linking; peak RSS was 33,812 KiB
(`src-2to`). Profile emission and IR printing first. The trial has no
separate verifier. Helpers expand inline; many independent functions
remain unmeasured.

At 4,093 and 65,536 lanes, all four flat LLVM families tied under the
5% rule (`obs-12a`). Across 16 lengths each, fixed versions occupied
277,392 bytes per family versus 17,088 for one dynamic executable.
Even the best observed fixed win needed about 23 million calls to repay
one extra build (`src-1yh`, one-shot cost including C compilation).
Start with zero cached variants. Validate rank, extents, products and input
counts before entry. Fall back to checked runtime extents for new shapes;
require measured reuse before admitting bounded variants. Tiled layouts
need their own study.

### Ownership and runtime boundaries (bn-14vi, bn-3kcz)

At 65,536 elements, the fan-out model used 1,572,984 peak requested bytes
with Arc, 1,572,864 in an eager region and 1,048,576 with last-use reuse.
An escaping result raised the region peak to 2,097,192. A one-cell view
retained 524,328 bytes versus 48 after compacting. The closure kept that
storage live after dropping the snapshot. Every measured balance returned
to zero, including 100 repeated failures per cell (`obs-257`). Reuse also
changes the number of allocations and the final loop. This model supports
testing the [lifetime rules](../language/native-lifetimes.md); it cannot
prove production safety or rule out other region designs.

For 65,536 bytes of valid UTF-8, inline counting took 3.05 µs, a single
precompiled helper 3.06 µs, 256-byte batches 3.49 µs and per-byte calls
351.70 µs (`obs-1ow`). Use whole-buffer services for traversal,
allocation and ordered error reporting, with local accumulation and
private results. Updating an output pointer on every byte instead took
26.51 µs for one helper (`src-i67`). Keep cheap scalar math inline.
Client build medians were 133.57 ms inline versus 99.54 ms with the
helper prebuilt. Executables grew from 16,416 to 20,488 bytes; runtime
RSS was 1,624 versus 1,628 KiB (`src-vyi`). Empty startup tied near
0.27 ms. These C measurements do not include Tessera parsing.

### Checked arithmetic (bn-2u9e)

For 65,536 ones, checked early exit took 12.70 µs, carrying the first
failure index took 37.75 µs, widened prefix checks 25.65 µs, replay
12.73 µs and a magnitude guard 3.62 µs (`obs-2gm`). The guard regressed
on late failure and took 1.79 µs on early failure versus 2 ns for early
exit. Testing only the final widened sum misses `[MAX, 1, -1]`. The
harness checked 15,625 boundary vectors. For squares, replay improved
safe inputs but raised late failure from 26.92 to 44.26 µs. The safe
guard row was noisy (`obs-328`). Preserve graph order when a late product
failure takes priority over an earlier accumulation failure. Use proven
static bounds where available. No speculative variant cleared every
regression gate. Never replay effects.

## Limits

One shared Linux host, CPU 6, repeated inputs and warm filesystem caches.
Sol reviewed the pilot and identified the untimed-output validation gap;
the replacement runs validate the timed output. Terra reviewed the
lifetime policy. No independent rerun. The [protocol](../../performance/native-ir/protocol.md),
[raw data and commands](../../performance/native-ir/research/README.md)
and [distributions](../../performance/native-ir/research/summary.txt)
describe the controls and unsupported cases.

## What would change this

Reconsider the defaults when equivalent production implementations meet
the 10% resident budget on each row, preserve structured failures and
show stable gains on unseen programs and independent runs.
