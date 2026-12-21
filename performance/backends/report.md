# Rust/LLVM, Cranelift and direct x86-64 on four Tessera programs

**Final.** Case `case-3ii`, closed 2026-12-21. Answer `concl-f57`, validated by a self-review in the same session (`rev-2w2`).

## Summary

Cranelift cut build time by about two thirds compared with Rust using the same
driver. Hand-emitted x86-64 saved less than a further millisecond on each
workload. Linking took 91–95% of the two direct backends' build times
(`obs-2rs`, `src-2x8`). These are four hand-lowered loops on one machine.

**What to do:** Try Cranelift behind Tessera's typed frontend with a prebuilt
runtime. Keep Rust for optimized builds. Measure a persistent compiler and
faster linking before investing in a general x86 emitter.

## Findings

Median build times in milliseconds, five warm samples per cell (`obs-2rs`).
The stock column includes the current compiler and its generated runtime.
The other three include object generation and the same system link.

| Program | Stock Tessera | Rust/LLVM | Cranelift | Direct x86-64 |
|---|---:|---:|---:|---:|
| Checked sum | 735.90 | 30.03 | 9.64 | 8.79 |
| Checked sum of squares | 796.79 | 28.97 | 8.73 | 8.48 |
| F64 sum of squares | 783.35 | 29.41 | 8.79 | 8.35 |
| Count nonempty fields | 2233.35 | 30.40 | 8.94 | 8.52 |

With the shared driver, object generation alone took 20.63–22.04 ms
for Rust, 0.74–0.81 ms for Cranelift and 0.46–0.55 ms for direct x86-64.
The largest build process used 115–120 MiB for Rust and about 11 MiB
for either direct path. Stripped binaries were all about 14 KiB.
Stock builds used 194–216 MiB and produced 381–599 KiB binaries (`obs-2rs`).

Median microseconds per call with data already loaded, on 65,536 numbers
or one 8,192-field record (`obs-2rs`):

| Program | Rust/LLVM | Cranelift | Direct x86-64 |
|---|---:|---:|---:|
| Checked sum | 12.24 | 24.54 | 12.29 |
| Checked sum of squares | 17.41 | 29.76 | 17.04 |
| F64 sum of squares | 24.40 | 24.51 | 24.45 |
| Count nonempty fields | 9.85 | 15.54 | 23.48 |

Direct x86-64 stayed within 3% of Rust on the numeric loops and took
2.38 times as long on field counting. Cranelift took about twice as long
as Rust on checked sum. That timing difference shrank from a factor of two
to about 2.5% when launching a process and parsing the input
(1.53 vs 1.49 ms). Stock Tessera took 1.35 ms on the same large sum.
See [all medians](medians.txt) and [raw samples](results.tsv).

The interpreter, stock executable and three prototypes agreed with a Python
oracle on all 208 inputs, including checked overflow (`obs-ntx`).

## Limits

The prototypes skip the general frontend and reuse a smaller runtime. Their
timings do not predict whole application performance. Comparing stock to
the small Rust path also changes parsing, diagnostics and specialization.
Field counting assumes printable ASCII and commas. Floats used exact small
integers. Overflow checks compared failure outcomes, not diagnostic details.
Five samples on one shared Linux machine cannot settle small latency gaps.
See the [method and reproduction commands](README.md).

## What would change this

Repeat with the same runtime and a full typed lowering. Reconsider the
backend choice if link times stop dominating or performance changes on
branch-heavy functions, calls, allocations and larger programs.
