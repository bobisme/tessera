# Shared SSA for Cranelift and LLVM in Tessera

**Final.** Case `case-2xv`, closed 2026-12-21. Answer `concl-oy9`, validated by a self-review in the same session (`rev-2wr`).

## Summary

All 45 Cranelift builds finished within 12.64 ms, well under the 50 ms
target (`src-38w`). Both emitters matched the tested values and arithmetic
failures on 310 inputs (`obs-hjn`). LLVM ran four of nine whole programs
faster than stock Rust (`obs-2l1`). Different launchers and dimension
handling limit what this says about the kernels.

**What to do:** Keep the production Rust path. Try the shared SSA for fast
agent verification. Measure the stock kernels with data already loaded
before choosing an optimizing backend.

## Findings

Tessera parsed the programs and expanded helpers. Both emitters consumed
the same typed blocks, loops and failure checks. The tests included a new
expression, empty dimensions, scalar broadcasts, nested branches, Unicode
strings and competing overflows. They compared parsed results, overflow
kinds and reported logical indices. They did not check full diagnostics.

`check.txt` lines 1–2 (`obs-hjn`):
```text
310 interpreter and stock comparisons passed for 21 specializations; 8 input rejections passed
5 invalid or unsupported builds refused without an executable
```

Median times for five samples on CPU 6 of a Threadripper 9970X (`obs-2l1`).
Each triple lists **stock Rust / Cranelift / LLVM**. The last column lists
**Cranelift / LLVM** with inputs loaded.

| Program | Build (ms) | Process (ms) | Warm kernel (µs) |
|---|---:|---:|---:|
| Checked sum | 824 / 12.13 / 59.16 | 1.420 / 1.808 / 1.458 | 54.45 / 52.59 |
| Checked squares | 825 / 10.54 / 51.17 | 1.679 / 1.527 / 1.395 | 104.03 / 27.14 |
| F64 energy | 828 / 10.75 / 53.56 | 1.993 / 2.043 / 2.021 | 99.89 / 44.16 |
| Positive sum | 387 / 10.50 / 54.96 | 1.161 / 1.419 / 1.434 | 50.23 / 15.67 |
| Fused arithmetic | 861 / 11.00 / 54.26 | 2.485 / 1.612 / 1.496 | 200.92 / 52.68 |
| F64 dot | 843 / 10.99 / 55.62 | 3.209 / 3.758 / 3.700 | 100.71 / 45.89 |
| 64 × 64 matrix product | 956 / 10.99 / 57.26 | 0.674 / 1.076 / 0.746 | 416.21 / 130.21 |
| Helper and branch | 833 / 10.78 / 52.76 | 0.489 / 0.329 / 0.315 | 0.0019 / 0.0011 |
| Unicode length and branch | 1981 / 10.72 / 50.57 | 0.970 / 0.683 / 0.652 | 30.70 / 30.71 |

Linking took 8.91–10.53 ms for Cranelift. SSA construction took about
6–11 µs. LLVM emission including clang took 40–47 ms. Median build peak
RSS ranged from 11–12 MiB for Cranelift to 81–84 MiB for LLVM and
172–215 MiB for stock. Unstripped executables occupied about 17 KB for
the trial and 4.5–4.9 MB for stock. See the [medians](../../performance/native-ir/medians.txt)
and [raw samples](../../performance/native-ir/results.tsv).

LLVM had lower warm medians than Cranelift on eight workloads. The two
text paths shared a callback and effectively tied. Both paths took longer
on the three numerical reductions than the hand-lowered Rust loops in the
[earlier trial](../../performance/backends/report.md). For example, LLVM
took 52.59 µs for sum versus 12.24 µs there. This trial tracks failure
priority throughout the loop. The timing data cannot isolate that cost.

## Limits

No matched stock kernel timing or full language parity.

Five samples per cell on one shared Linux host leave small gaps uncertain.
The correctness suite also ran on a separate core during part of the run.
The vectors had 65,536 entries each. The new paths specialize dimensions,
share a prebuilt C driver and use native CPU settings. Stock binds dimensions
at runtime and compiles its runtime with Rust. The trial accepts a subset
of unrefined inputs and pure operations. It omits general runtime support,
contracts, optimized matrix tiling and full diagnostic provenance.
An independent agent reviewed the implementation and recomputed counts
from the samples. It did not rerun the tests. See the
[reproduction instructions](../../performance/native-ir/README.md).

## What would change this

Reopen for a reproducible mismatch on the tested programs or sustained
Cranelift builds over 50 ms. Compare matched kernel timings and larger
programs before generalizing the execution results.
