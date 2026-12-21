# Native CPU rollout decision

**Final.** Case `case-24i`, closed 2026-12-21. Answer `concl-3s2`, validated by a self-review in the same session (`rev-3pq`).

Keep Rust as default and retain explicit Cranelift and LLVM selection on
x86-64 GNU/Linux. A successful build on one path is insufficient evidence
to select another automatically. Unsupported explicit builds must continue
to fail before publishing an executable.

## Scope and evidence

CPU-only x86-64 GNU/Linux at `40355eb6`. Both repeat grids passed the
Cranelift build threshold. LLVM still missed the execution budget on two
original inputs. Missing coverage independently blocks a default change.

| Release measure (`obs-28d`) | First grid | Repeat |
|---|---:|---:|
| Worst Cranelift small-build p95 | 45.215 ms | 40.786 ms |
| Edited build + run, Rust | 807.42 ms | 860.06 ms |
| Edited build + run, Cranelift | 26.00 ms | 29.92 ms |
| Edited build + run, LLVM | 59.78 ms | 72.25 ms |
| Filter, LLVM / Rust process median | 1.139 | 1.163 |
| Matrix product, LLVM / Rust process median | 1.128 | 1.130 |

LLVM was slower on 11/11 then 10/11 filter pairs and 11/11 then 9/11
matrix pairs. Filter peak RSS was 3,152 and 3,144 KiB for LLVM against
2,676 KiB for Rust. Cranelift also exceeded Rust by more than 10% on
filter, matrix and the ordered arithmetic chain in both grids. The first
matrix and repeat energy Cranelift builds had median absolute deviations
over 10%. Keep their observed tails and treat typical latencies cautiously.

The [grid summary](../../performance/native-ir/research/qualification-40355eb6-gate.txt)
uses 11 rotated pairs after warmup on CPU 6 of a Threadripper 9970X.
The p95 is the largest retained observation. The same harness checked
all 2,016 standalone outputs from 720 builds. These timings cover successful
processes, including parsing and formatting. They cannot isolate kernel cost.
See the [replay commands](../../performance/native-ir/research/README.md#rollout-replay).

The [earlier comparison](bn-3ozq.md) at `a472d983` measured edited build
and execution at 23.91 and 32.58 ms for Cranelift, against 733.38 and
751.64 ms for Rust (`obs-380`). That difference makes explicit selection
useful for short edit loops. The repeat Cranelift text build p95 crossed
50 ms. LLVM exceeded the 10% execution budget on both original filtering
and matrix multiplication in both runs (`obs-36g`). Long-running work
can outweigh the one-time build saving.

## Clean inventory at `40355eb6`

The [per-row replay](../../performance/native-ir/research/coverage-40355eb6.json)
exited 1 (`obs-1nz`). Nine rows matched across the interpreter, Rust,
Cranelift and LLVM. Both packaged emitters refused seven required cases:
axis reduction, nonfinite exponential, multi-output helpers, named vector
products, tasks, the numerical deployment fixture and committed output
before failure. Composite contracts worked only in the interpreter.
Two refusal controls and two private probes passed. The GPU row was excluded.

All 16 required Rust suite entries passed. The runner flagged missing or
blocked evidence on 15 corresponding packaged entries. Count the sixteenth
as unverified too: Terra found that `unsupported-channel` accepted the
combined program's generic effects rejection. Generic ordered-effect rejection
does not establish channel-specific refusal. The corrected mapping at
`47577249` marks this gap explicitly. Rechecking all 51 recorded execution
results against the tightened fixture expectations found no discrepancies.
The two CLI tests, 121-case conformance gate and isolated distribution
test passed separately. These narrower gates cannot clear missing features.

The inventory used a fresh, clean checkout, CPU-only debug builds with
debug symbols disabled and an independent Cargo target for Rust suites.
The checkout was clean before and after.

The [binary digests](../../performance/native-ir/research/candidate-40355eb6.sha256)
identify both compiler and package builder for each profile. A passing subset
does not count: require `scope: full-inventory` and `gate: pass`.

## Coverage follow-ups

| Missing capability or evidence | Work item |
|---|---|
| Axis reductions and first failure in logical order | `bn-tqg6` |
| Checked `exp` with nonfinite inputs | `bn-2sll` |
| Multiple helper outputs and named vector products | `bn-rtb0`, `bn-2fm4` |
| Composite contracts on all CPU compilers | `bn-3bnx` |
| Numerical deployment with `take` | `bn-5tk4` |
| Standalone collections and full Unicode table pipelines | `bn-1w26` |
| General view layouts, differentiation and retained storage | `bn-388n`, `bn-2qto` |
| Provider authority, committed effects and cleanup | `bn-ify7` |
| Tasks, channels and cancellation | `bn-3io6` |
| Replay, recovery and optional storage | `bn-3kk7` |
| Missing packaged suite mappings, including specific channel refusal | `bn-1n5y` |
| Repeat performance qualification | `bn-1fhd` |

## Responsibility and rollback

Compiler maintainers own typed lowering, first-failure parity, exact stock
diagnostics and the timing grids. Adding a feature requires maintaining
the verifier and both emitters, testing their diagnostics against Rust and
the interpreter, and keeping refusal controls for the remaining unsupported
cases. Distribution maintainers own package identity, ABI compatibility,
tool isolation and the platform inventory. Keep CUDA out of the CPU gates.

Release maintainers should withdraw an affected opt-in binary on any
observable disagreement, unapproved dependency or incompatible package
admission. Preserve the previous verified artifact and use the
[explicit rollback procedure](../language/native-backend-guide.md#explicit-rollback).
Keep Rust in CI and available to operators for the entire experimental
period and through any later migration.

Reconsider expansion only on the same candidate with a full passing
inventory, exact four-way conformance, isolated deployment, adverse failure
and ownership tests, and two independently interpreted performance grids
meeting the [frozen criteria](../../performance/native-ir/protocol.md).
A default change and eventual Rust retirement each require separate
approval. Neither is proposed here.

One host. Later revisions require fresh qualification.
Terra independently reconstructed both grids and reviewed the coverage counts.
Terra reviewed the same raw evidence without rerunning the timings.
