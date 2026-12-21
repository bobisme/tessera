# Checked integer sums: keep the ordered loop

**Final.** Case `case-1c8`, closed 2026-12-21. Answer `concl-1r8`, validated by a self-review in the same session (`rev-26m`).

The SSE2 helper accelerated safe, small-magnitude inputs. It also
exceeded the 10% regression budget on both early and late overflow with
each emitter. Keep the experiment out of production.

## Resident time

Median nanoseconds per call on 65,536 elements (`obs-3tu`).
Each guarded version calls its own ordered entry when the guard rejects.

| Input | Stock Rust | Cranelift | Guarded | LLVM | Guarded |
|---|---:|---:|---:|---:|---:|
| Small integers | 75,587 | 49,725 | 5,648 | 12,418 | 5,659 |
| Alternating extremes | 75,374 | 49,442 | 49,424 | 12,385 | 12,363 |
| Late overflow | 75,266 | 49,777 | 55,263 | 12,949 | 18,932 |
| Early overflow | 6.98 | 3.05 | 4.89 | 2.52 | 4.36 |

All eleven small-integer pairs favored the helper with each emitter.
All eleven late and early overflow pairs favored ordered execution. At
4,093 elements, safe medians fell from 3,098 to 357 ns with Cranelift
and 784 to 359 ns with LLVM, while late overflow rose 12% and 40%
respectively (`obs-2i4`). Some shorter rows were noisy.

## Why the guard is safe for the tested contract

For each 32-element block the helper adds 2³⁰ to every word modulo 2⁶⁴.
An OR across those words below 2³¹ proves every input lies in
[−2³⁰, 2³⁰). With at most 2³² terms the absolute sum of any subset is at
most 2⁶². This covers every prefix and reassociated partial. Vector
arithmetic wraps and stays private until validation. A rejected block
or checked tail overflow discards the partials and restarts the ordered
SSA function on the same immutable input. Short inputs go directly to
that function. Both emitters and stock passed all 89 frozen inputs and
390 additional boundary cases against Python integers.

## Reproduction and limits

At `3d25a0e7` plus the experiment files, on the Threadripper 9970X
GNU/Linux host, CPU 6, rustc 1.100.1, clang 23, baseline x86-64:

```sh
CUDA_VISIBLE_DEVICES= cargo build --release -j6 --offline --locked \
  --no-default-features --features native-cranelift --bin tessera --example native-runtime-distribution
p=performance/native-ir/research
python3 -B "$p/resident_objects.py" target/sum-probe sum
python3 -B "$p/vector_sum.py" > target/vectors.txt
python3 -B "$p/vector_sum.py" target/vectors.txt
```

The [driver](../../performance/native-ir/research/vector_sum.py) links
the CLI's two kernel objects with the generated Rust `sum_checked_path`
and the shared [helper](../../performance/native-ir/research/vector_sum.rs).
It checks for packed `paddq` instructions. The stock path constructs a
scalar tensor on each call; compare the candidate to its corresponding
ordered entry. `vector-raw.txt` retains one warmup and eleven rotated
samples of at least 30 ms per mode. `vector-summary.txt` contains
medians, directional counts and relative MAD.

This is a resident helper experiment. Strict floats and effects were excluded.
Terra independently checked the guard and reproduced the summary.
No independent timing run. The mechanism checks failure lanes, not formatted diagnostics.
The [ordered replay](bn-3ixv-baseline.md) covers visible diagnostics and
private site records. Revisit only with evidence that earlier range
proofs or a different fallback eliminate the adverse regressions.
