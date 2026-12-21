# Checked loop fusion: keep it opt-in

**Final.** Case `case-16b`, closed 2026-12-21. Answer `concl-16m`, validated by a self-review in the same session (`rev-3vs`).

At 65,536 lanes, `--native-fusion` won all 11 pairs for each emitter
in both runs of `sum ((x + k) * k)` with `k = 2`. The first run measured
27.61 to 73.27 million lanes/s with Cranelift and 61.58 to 83.82 with LLVM
(`obs-wdi`). Process timing includes startup, parsing and formatting. No general kernel speedup follows.

Median wall time in ms, ordered → fused:

| Lanes | Cranelift | LLVM | Cranelift repeat | LLVM repeat |
|---:|---:|---:|---:|---:|
| 3 | 0.340 → 0.369 | 0.356 → 0.412 | 0.277 → 0.266 | 0.267 → 0.280 |
| 4,093 | 0.454 → 0.368 | 0.384 → 0.402 | 0.397 → 0.326 | 0.437 → 0.307 |
| 65,536 | 2.373 → 0.894 | 1.064 → 0.782 | 2.298 → 0.883 | 1.065 → 0.695 |
| 1,048,576 | 25.632 → 7.510 | 9.171 → 5.243 | 31.640 → 9.886 | 12.510 → 9.195 |

The three-lane LLVM median regressed 16% initially. Short rows lacked
consistent direction or had high dispersion. At a million lanes, peak
RSS dropped from about 29,300 to 12,900 KiB, but repeat relative MAD
reached 33.75% (`obs-267`). These results do not establish a crossover.

The harness verified that the candidate dump contains a fused function.
Every process matched interpreter status, stdout and stderr, including
early and late addition failures, multiplication and sum overflow, and a
late add outranking an early multiply (`obs-2yp`). Several failure rows
were noisy on repeat. This covers one chain; longer prefixes can cost
more to replay. Retain ordered execution by default.

## Reproduction

Use `527fa135` with the fusion changes in this commit on the
Threadripper 9970X host described in [the scalar pilot](bn-zml4.md).
The harness pins CPU 6, rotates four modes, and records one warmup and
11 measured fresh processes per mode and input. Run twice:

```sh
CUDA_VISIBLE_DEVICES= taskset -c 8-15 cargo build --release -j6 --offline --locked \
  --no-default-features --features native-cranelift --bin tessera --example native-runtime-distribution
p=performance/native-ir/research
python3 -B "$p/fusion.py" > target/fusion.jsonl
python3 -B "$p/fusion.py" target/fusion.jsonl
```

The [harness](../../performance/native-ir/research/fusion.py) sits beside
`fusion.jsonl` and `fusion-repeat.jsonl` and their `.txt` summaries.
Terra independently reviewed the data and supported keeping the flag opt-in.
No independent rerun, stock Rust timing or held-out qualification.
