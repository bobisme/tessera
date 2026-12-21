# Packaged array launcher: hold the build gate

**Final.** Case `case-10h`, closed 2026-12-21. Answer `concl-64s`, validated by a self-review in the same session (`rev-1lm`).

## Decision

Keep Rust as default. At `62d47e1d`, both native backends built and
ran eight of nine original programs. Both refused the String input
before publishing an executable (`bn-xk0o`). The Cranelift branch build
also exceeded 50 ms once. The repeat passed for all admitted programs;
it leaves tail reliability uncertain.

## Results

Cranelift build times in ms, process start through publication. Each
column pair includes 11 samples following a separate first invocation.
Nearest-rank p95 is the maximum. The first run (`obs-3bk`) exceeded
10% relative MAD on energy, filter, fused and dot, prompting a complete
repeat (`obs-3v7`). All repeat Cranelift cells had relative MAD below 5%.

| Source | Median | p95 | Repeat median | Repeat p95 |
|---|---:|---:|---:|---:|
| Sum | 24.27 | 43.51 | 20.62 | 23.27 |
| Squares | 25.67 | 40.14 | 21.31 | 23.53 |
| Energy | 27.05 | 35.51 | 21.72 | 24.30 |
| Filter | 26.58 | 33.98 | 21.10 | 24.21 |
| Fused | 32.39 | 39.27 | 23.04 | 28.84 |
| Dot | 26.98 | 41.64 | 21.83 | 23.94 |
| Matrix product | 26.67 | 35.47 | 21.71 | 24.62 |
| Branch | 24.31 | 61.08 | 21.64 | 22.31 |
| Text | refused | — | refused | — |

In branch sample 7 the link and publish stage alone took 51.57 ms
(`src-3fw`). Peak measured RSS across both grids reached 20,168 KiB for
Cranelift and 87,672 KiB for LLVM. LLVM repeat medians ranged from
57.00 to 79.82 ms. The 50 ms threshold applies to Cranelift.

## Reproduction

Use the release compiler from `62d47e1d`, CPU 6 on the Threadripper 9970X
host from the [scalar pilot](bn-zml4.md), system linker and baseline ISA.
Each invocation uses a new destination and unchanged source. Only the
distribution build uses Rust. Run twice with distinct output files.

```sh
CUDA_VISIBLE_DEVICES= taskset -c 8-15 cargo build --release -j6 --offline --locked \
  --no-default-features --features native-cranelift --bin tessera --example native-runtime-distribution
p=performance/native-ir/research
python3 -B "$p/release_grid.py" > target/grid.jsonl
python3 -B "$p/release_grid.py" target/grid.jsonl
```

The [harness](../../performance/native-ir/research/release_grid.py) rotates
source and backend order, checks the original seed 7463 results outside
timing and preserves first invocations. The adjacent `grid-62d47e1d*.jsonl`
files contain both runs, with `.txt` summaries.

Shared host with uncontrolled filesystem cache. This tests build latency only.
Terra independently checked the summaries and agreed with the hold.
No independent rerun or held-out qualification. Repeat after packaging
text support, retaining all slow samples and checking every output.
