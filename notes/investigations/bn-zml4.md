# Scalar CLI builds: where the 50 ms budget went

**Final.** Case `case-2hd`, closed 2026-12-21. Answer `concl-2i5`, validated by a self-review in the same session (`rev-2lz`).

## Summary

Reading ELF symbols inside Tessera brought Cranelift p95 below 40 ms
on three scalar programs with either linker (`obs-3r5`). Array, text and
full deployment costs remain unmeasured. Keep the system linker default.
The broader release gate stays open.

## Findings

The first CLI run missed 50 ms in all six Cranelift cells (`obs-16k`).
The stage called link and publish included four invocations of `nm`.
In a separate instrumented run these consumed a median 27.84 ms with GNU
ld and 28.66 ms with mold, more than the linker driver itself (`obs-17y`).
The instrumentation adds overhead, so the adoption decision uses a fresh
paired run without those timers.

Wall time in ms, **median / p95**, including process startup, source load,
verification, metadata assembly, linking, inspection and publication.
Each cell uses 11 edits after one initial build. Nearest-rank p95 is the
largest observation. See `cli-paired.txt` (`obs-3r5`, `src-1hd`).

| Program | Linker | Cranelift + nm | Cranelift in-process | LLVM + nm | LLVM in-process |
|---|---|---:|---:|---:|---:|
| Add | GNU ld | 50.14 / 54.54 | 22.10 / 22.88 | 88.21 / 162.40 | 61.16 / 67.73 |
| Lazy branch | GNU ld | 50.98 / 80.26 | 22.85 / 34.08 | 94.09 / 99.98 | 60.40 / 67.80 |
| Composition | GNU ld | 54.42 / 69.55 | 23.07 / 31.46 | 91.70 / 102.98 | 61.69 / 65.39 |
| Add | mold | 46.62 / 105.00 | 17.11 / 18.05 | 83.31 / 96.05 | 56.30 / 58.96 |
| Lazy branch | mold | 45.29 / 57.37 | 17.70 / 22.15 | 84.88 / 114.37 | 57.96 / 62.09 |
| Composition | mold | 45.56 / 67.09 | 17.53 / 39.47 | 85.29 / 129.16 | 56.93 / 80.06 |

The candidate won all 132 paired comparisons, with relative MAD under
10% in every paired cell. Cranelift peak RSS fell from about 44,500 KiB
to at most 19,304 KiB. LLVM peak RSS stayed close to 82,000 KiB. The
largest Cranelift p95 with mold exceeded that with GNU ld despite lower
medians. The data do not justify a required linker dependency.

## Reproduction and limits

Use `2bbd327f` as the baseline. Apply only the `Cargo.toml`, `Cargo.lock`
and `src/native_link.rs` changes from `11e45576` to that baseline for the
candidate. Build each with `cargo build --release --offline --locked -j6
--no-default-features --features native-cranelift --bin tessera --example
native-runtime-distribution`. Save the first release directory separately.
Run the [harness](../../performance/native-ir/research/cli_builds.py)
from the project root with `TRIAL_BASE` set to the first release directory,
redirect stdout to `pair.jsonl`, then pass `--compare pair.jsonl`. Without
`TRIAL_BASE` the baseline alone produced `cli.jsonl`; `TRIAL_TRACE=1`
on that build produced `cli-trace.jsonl` (`--trace` summarizes it).

One shared Threadripper 9970X, CPU 6, x86-64 GNU/Linux, rustc 1.100.1,
GCC 16.2.1, clang 23.1.7, binutils 2.47, mold 3.0.0. A shell wrapper
selects the linker for both variants. Execution order rotates; the cache
is uncontrolled. Each executable ran two output checks outside timing.
The first build of each cell is archived separately. Terra independently
reviewed the paired data and flagged symbol validation and small samples.
No independent rerun; performance measurements do not certify symbol semantics.
Separate linker tests cover malformed objects, duplicate definitions,
visibility, weak/common symbols and entry types.

## What would change this

Revisit the implementation on any incorrect symbol admission, or a material
regression on the complete suite with the distribution launcher.
