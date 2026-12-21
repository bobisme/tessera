# Ordered integer reduction and matrix failure baseline

**Final.** Case `case-3u0`, closed 2026-12-21. Answer `concl-bl9`, validated by a self-review in the same session (`rev-3f6`).

Both native emitters matched interpreter output and structured errors on
136 frozen inputs at `0bc2649d`. The emitted kernels also returned the
expected logical lane on all 64 failures (`obs-2aq`, `obs-jir`).

| Workload | Inputs | Successes | Failures | Stock message differences | Native lane mismatches |
|---|---:|---:|---:|---:|---:|
| Checked sum | 89 | 51 | 38 | 38 | 0 |
| Matrix product | 47 | 21 | 26 | 26 | 0 |

The stock Rust executable differed from the interpreter in `message`
on every failure. For example, the sum executable reported line 3 while
its declaration pointed at line 2. Class, operation and declaration agreed.
Keep these differences visible alongside `bn-2sq4`. No optimized candidate or throughput comparison is included.

## What was checked

The [replay](../../performance/native-ir/research/adverse_replay.py)
uses Python integers to check each prefix and each row-major matrix cell,
testing multiplication before accumulation at each depth. A preliminary
comparison expected three empty lists for shape 3×0; Tessera renders all
zero-cell results as `[]`. After fixing the reference renderer, the first
full comparison (`src-1hn`) checked public results. The second (`src-1kk`)
also copied the emitted `kernel.o` at link time and called it through the
private word ABI. The same public results were reproduced.

The two emitters agreed on site and lane. Matrix site 0 appeared on
17 product overflows and site 1 on nine accumulation overflows. Site IDs
were checked for consistency and distinctness across cases. Public
matrix diagnostics omit lanes. The archive retains successful stdout
hashes and failure words. The harness checks values and status during
execution. Terra independently recomputed the oracle lanes and summary.
No independent build. Matrix lanes come from private calls and the Python oracle.

## Reproduction

On x86-64 GNU/Linux with clang 23, use the release compiler and
prebuilt launcher. Run from the repository root:

```sh
CUDA_VISIBLE_DEVICES= taskset -c 8-15 cargo build --release -j6 --offline --locked \
  --no-default-features --features native-cranelift --bin tessera --example native-runtime-distribution
p=performance/native-ir/research
taskset -c 6 python3 -B "$p/adverse_replay.py" > target/private.jsonl
python3 -B "$p/adverse_replay.py" target/private.jsonl
```

The archived `ordered-adverse.jsonl` and `ordered-adverse.txt` are beside
the harness. Preserve the ordered baseline for future comparisons and
block any candidate with a differing result, operation or first lane.
