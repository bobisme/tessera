# Native execution experiments

**[Native backend trial: Rust/LLVM, Cranelift and direct x86-64](backends/report.md)**

**[Finite-domain search: lookup tables, histograms and moments](domain/README.md)**

**[Rolling-state discovery and blind exam](state/README.md)**

**[Agent programming pilot](agents/README.md) · [Shift circuit discovery, reuse and native timings](agents/circuits.md)**

**[Held-out discovery benchmark: 48 interpreter cases against specialized Rust](discovery/README.md)**

**[Wavelet matrices on held-out slice queries](representation.md)**

**[Spikes 79–88: optional GPU compilation and CPU/GPU crossover](gpu/README.md)**

**[Spikes 62–66: shape-polymorphic matrix products](arrays/README.md)**

**[Spikes 46–51: single-core specialization and offline training](frozen/specialize.md)**

**[Spikes 41–45: frozen 50-program trial and checked stream identities](frozen/README.md)**

**[Spikes 33–40: fused positive reports versus hand-tuned Rust](fusion.md)**

**[Spikes 25–32: mixed programs, maintained queries and native builds](composite.md)**

**[Spikes 19–24: indexed Tessera source, derived kernels, Lean identities and incremental updates](indexed.md)**

**[Spikes 11–18: range propagation, fusion, buffer reuse, algebraic plans, incremental evaluation and grouped queries](second-round.md)**

On this machine, compiling [stats.tes](../examples/stats.tes) to two loops made it **8.1× faster than the interpreter** at 1,048,576 elements. The generated code took 11% longer than hand-written Rust. For sum of squares, checking a range once let LLVM vectorize the reduction while retaining checked integer semantics. That beat the ordinary checked loop by **2.5×**, including the range scan.

These are warm in-memory measurements for two programs. The prototype reads Tessera's actual typed graph. It lives outside the CLI and generates Rust for a limited subset. Selection, scheduling, and CUDA below are separate experiments in candidate execution strategies. See [the design notes](../notes/performance.md) for the larger questions.

## Reproduce

From the repository root on Linux, choose available cores in place of 8–15 if necessary:

```sh
python3 performance/run.py check
taskset -c 8 python3 performance/run.py
taskset -c 8 python3 performance/run.py select
taskset -c 8-15 python3 performance/run.py parallel
```

`run.py` copies the manifest and lockfile into `target/performance/`, adds two binary targets there, and uses `cargo build --release --locked` with `-C target-cpu=native`. The emitter and trial include the library source to see private graph nodes. Inspect `target/performance/generated.rs` for the exact code. Run the commands sequentially because they share build artifacts.

```sh
bin=target/performance/build/release/trial
objdump -Cd "$bin" | sed -n '/<trial::energy_guard>:/,/^$/p'
perf record -e cycles:u -F 997 -o target/performance/cycles.data -- taskset -c 8 "$bin"
perf report --stdio -i target/performance/cycles.data --no-children
```

Optional comparisons, using [CBQN](https://github.com/dzaima/CBQN) built with `make` at `33b95935a7ac6142f999891282c9b348b20261db` and CUDA 13.5:

```sh
taskset -c 8 BQN performance/compare.bqn
nvcc -O3 -arch=sm_86 performance/gpu.cu -o target/performance/gpu
target/performance/gpu
```

Measurements: Tessera around `27be315`, Ryzen Threadripper 9970X, rustc 1.100.1 / LLVM 23.1.5, RTX 3090. Medians in **nanoseconds per input element**, lower is better. CPU runs use 11 samples of at least 10 ms each after warmup. The Rust trial prints median, p10, p90; CBQN prints size and p10, median, p90 for each kernel. CBQN uses `•_timed` with at least one repetition, targeting ten million elements per sample. The machine was shared; expect differences across runs. Compilation, process startup, parsing and input generation are excluded. Rebuilding both binaries with warm dependencies took about 4.5 s; this includes the harness and frontend.

## 1. From a typed graph to loops

In the initial interpreter and Rust baseline profile, the two `Binary::apply` element loops accounted for about 45% of sampled cycles across the whole mixed run. Another 9% landed in real-vector collection. The first hypothesis was that fusing those maps into their consumers would recover most of the gap.

[emit.rs](emit.rs) walks scalar nodes in graph order. Each sum pulls in the vector arithmetic it needs, emitting a local once per node per loop. Length comes from the original input because every supported map preserves length. The statistics graph computes the mean once and reuses it in the second traversal. No vector-sized temporaries remain. Separate reductions can still duplicate vector work.

| Kernel | 4,096 | 1,048,576 | 8,388,608 |
| --- | ---: | ---: | ---: |
| Mean + variance, interpreter | 5.010 | 5.830 | 5.824 |
| Mean + variance, Rust | 0.652 | 0.644 | 0.664 |
| Mean + variance, generated | 0.723 | 0.716 | 0.734 |
| Mean + variance, CBQN | 0.820 | 0.869 | 1.363 |
| Sum of squares, interpreter | 2.351 | 2.306 | 2.390 |
| Sum of squares, checked Rust | 0.283 | 0.307 | 0.280 |
| Sum of squares, generated checked | 0.282 | 0.307 | 0.279 |
| Sum of squares, CBQN | 0.081 | 0.097 | 0.098 |

All use the repeating sequence `(73i mod 256) − 127`. Mean is 0.5, population variance 5461.25 and sum of squares `5461.5n`, exactly representable at these sizes. CBQN chooses its own representation and arithmetic; these inputs give equal answers without testing equivalent overflow policies. The interpreter reuses the input allocation and runs its ordinary optimized graph without trace formatting. Hand-written statistics omits redundant finite checks; the generated loop keeps them.

**Correctness boundary.** `check` compares three [source programs](programs.rs) on 520 inputs against unoptimized interpreter execution, including empty vectors, extreme integers, cancellation and overflowing products and sums. Real outputs are compared by bits. The third program composes a different helper and returns two integer fields. The emitter accepts contract-free scalar outputs from input-length maps, length, sum and binary arithmetic. It rejects unsupported operations and unconsumed maps. A kernel returns `None` on failure; the trial compares failure versus success, **not diagnostic identity or which error occurred first**. A CLI integration would need reference replay on failure. These checks provide examples, not a proof.

## 2. Range information, SIMD and storage

| Sum of squares | 4,096 | 1,048,576 | 8,388,608 |
| --- | ---: | ---: | ---: |
| Hand-tuned Rust, scanned bound | 0.059 | 0.117 | 0.219 |
| Generated, scanned bound | 0.055 | 0.122 | 0.220 |
| Generated, input already i16 | 0.027 | 0.025 | 0.023 |
| Checked packing from i64 + i16 kernel | 0.516 | 0.484 | 0.445 |

For integer graphs, propagate absolute bounds in `u128`: add bounds for addition or subtraction, multiply for products, multiply by length for sums. Check each result against `i64::MAX` before using it downstream. This covers every partial sum. For i64 inputs the guard scans for the maximum unsigned magnitude; for i16 it uses 32768. A conservative rejection falls back to the checked kernel on the i64 path. The i16 tests use lengths within the guard. Arithmetic remains i64.

Disassembly shows `vpabsq` and `vpmaxuq` for the guard, then `vpmullq` and `vpaddq` on AVX-512 registers. The extra scan loses much of its advantage at 64 MiB. Packing from scratch loses at every tested size. **Preserve narrow input or range facts when already available.** A useful next comparison is fusing range discovery into the operation that produced the array.

## 3. Parallel CPU and GPU

| Sum of squares | 4,096 | 1,048,576 | 8,388,608 |
| --- | ---: | ---: | ---: |
| Blocked i64, one worker | 0.062 | 0.097 | 0.156 |
| Two workers | 3.952 | 0.066 | 0.111 |
| Four workers | 6.262 | 0.055 | 0.089 |
| Eight workers | 10.424 | 0.065 | 0.084 |
| CUDA, resident i16 | 1.776 | 0.015 | 0.0054 |
| CUDA, upload i16 per call | 3.030 | 0.095 | 0.081 |

The CPU runs the generated guarded kernel on 4,096-element blocks, keeping the second pass local. Each multiworker call includes spawning and joining scoped threads. Adding chunk sums with overflow checks is valid here because squares are nonnegative. Tests include a large outlier and overflow across chunks. Four workers won at one million elements; spawning even two was expensive at 4,096. A persistent pool could change the crossover.

The [hand-written CUDA kernel](gpu.cu) reduces within warps, then atomically adds partial sums. Each of 11 timed batches includes 50 synchronous calls with output reset, launch, scalar readback and validation. Allocation is outside timing; uploads use pinned memory. The GPU comparison is against **already narrow** CPU input. At the largest size the resident GPU beat single-core i16 by about 4×, but uploading every call made it over 3× slower. No reason here to move a single host-resident reduction to the GPU.

## 4. Algorithm choice, scratch reuse and tuning

For ordinary integer `sort → take k`, compare stable full sort, reverse-scan insertion with a cutoff check, partition then sort the prefix, partition with a reusable scratch buffer, and adaptive insertion. All return a fresh prefix. The [trial](strategies.rs) compares every candidate against the interpreter for lengths 0–39, every legal cutoff and one too large. These algorithms rely on identical integer keys being interchangeable. Stable ranking of distinct keys by count has different requirements.

| 65,536 integers | Sort | Insert | Partition | Reuse | Adaptive |
| --- | ---: | ---: | ---: | ---: | ---: |
| Random, k=3 | 13.027 | 0.210 | 0.799 | 0.799 | 0.208 |
| Ascending, k=3 | 0.922 | 7.427 | 1.028 | 1.030 | 1.144 |
| Random, k=64 | 13.026 | 0.358 | 0.798 | 0.803 | 0.358 |
| Ascending, k=64 | 0.940 | 16.956 | 1.032 | 1.033 | 1.298 |
| Random, k=1024 | 13.116 | 3.169 | 0.858 | 0.862 | 0.858 |
| Ascending, k=1024 | 0.889 | 46.638 | 1.096 | 1.092 | 1.097 |

Calibration on a separate random vector used five timings per candidate after warmup and cost 6–8 ms per cutoff. It chose adaptive, adaptive and reuse respectively in this run. Small timing differences can flip the winner. Reusing scratch saved an allocation but still copied the entire input and barely changed throughput.

The first trial picked insertion at `k=64` and then lost by more than 20× to partition on ascending data. Every new element entered the prefix. The adaptive variant caps updates at `min(2n/k, n/64)` and restarts with partition when the budget runs out. The second cap came from observing that even three-element shifts cost time. It's a heuristic fitted to this experiment; try clustered, descending and nearly sorted inputs before adopting it. **A plan cache keyed only by length and cutoff misses the most important variable here.**

## Implications for Tessera

First expose range facts, shape preservation, and whether an intermediate value must survive. They enabled two useful optimizations with straightforward reference fallbacks. Keep strict arithmetic as the default. Before integrating the emitter, test failure replay and shared maps across reductions, then measure whole programs including input conversion. The selection experiment also argues for recording why a plan lost and what it cost to discover that. A 6 ms tuning pass is expensive for a kernel that runs in tens of microseconds.
