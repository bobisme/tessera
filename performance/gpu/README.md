# GPU experiments, spikes 79–88

One trial on an RTX 3090, NVIDIA driver 620.85.02, with the host pinned
to core 8 of a Threadripper 9970X. The GPU also drives the desktop.
Treat small timing differences as provisional. The [backend guide](../../GPU.md)
explains the numerical policies and hardware requirements.

## Where is the crossover?

The workload is `sum (x²)` on alternating `1` and `-1` in F32. The sum is
exact for every tested size. We check the expected result before comparing
times. Ordered and tree reductions can disagree on other inputs.

| Elements | Rust µs | Tessera CPU µs | Ordered GPU µs | Tree GPU µs | Tree with copies µs | Fresh process ms |
|---:|---:|---:|---:|---:|---:|---:|
| 256 | 0.092 | 1.387 | 12.288 | 5.376 | 14.512 | 154.201 |
| 4,096 | 1.618 | 13.489 | 100.224 | 7.072 | 24.577 | 148.359 |
| 16,384 | 6.524 | 52.650 | 380.800 | 7.168 | 27.271 | 145.076 |
| 65,536 | 26.189 | 249.621 | 1827.232 | 7.168 | 43.656 | 146.991 |
| 262,144 | 104.854 | 1034.867 | — | 10.944 | 111.237 | 148.485 |
| 1,048,576 | 419.255 | 3939.357 | — | 18.016 | 249.115 | 154.220 |
| 4,194,304 | 1673.651 | 15879.450 | — | 50.912 | 787.013 | 193.291 |

The first sampled tree win against handwritten Rust was 65,536 elements
with resident data and 1,048,576 with copies. Ordered GPU accumulation
lost every comparison and was only sampled through 65,536 elements.
Process startup dominated every one-shot GPU invocation. Reusing the
context and buffers is the priority for applications with repeated calls.

- [CPU harness](cpu.rs): optimized Rust, `-Ctarget-cpu=native`, median
  of nine batches of at least 10 ms. The handwritten single-pass loop
  assumes finite inputs. The generated CPU kernel includes input checks,
  intermediate allocation, checked arithmetic and scalar formatting.
- [GPU harness](bench.py): one warm-up then nine repetitions. Resident
  times use CUDA events around the complete device sequence, including
  error flag reset and all reduction launches. Copy-inclusive wall time
  adds input upload and checked downloads. Both exclude text I/O, startup,
  input parsing, host validation, context creation and allocation.
- Fresh-process wall time is one additional CLI execution with text pipes,
  driver initialization and a potentially warm driver JIT cache. It excludes
  Rust compilation. Raw [energy and matrix measurements](gpu-bench.tsv).

## Other GPU implementations

Resident times in microseconds, same inputs. Each harness uses the median
of nine individual event measurements after warm-up. Single-dispatch timings
can include host submission gaps, particularly for Python. Tessera checks
finiteness; the comparison kernels assume valid data.

| Elements | Tessera tree | CUDA + CUB | PyTorch eager | torch.compile | Static torch.compile |
|---:|---:|---:|---:|---:|---:|
| 256 | 5.376 | 4.064 | 11.520 | 25.408 | 23.552 |
| 4,096 | 7.072 | 5.792 | 11.264 | 23.552 | 23.552 |
| 16,384 | 7.168 | 6.144 | 10.240 | 22.400 | 30.720 |
| 65,536 | 7.168 | 5.888 | 14.336 | 23.552 | 27.584 |
| 262,144 | 10.944 | 9.248 | 12.288 | 45.920 | 26.624 |
| 1,048,576 | 18.016 | 12.960 | 19.424 | 209.920 | 27.648 |
| 4,194,304 | 50.912 | 34.496 | 71.392 | 782.336 | 39.808 |

[Handwritten CUDA](energy.cu) uses CUB block reductions and wins all
seven sizes. [PyTorch 2.11.0+cu128](torch_energy.py) uses one compiled
function across sizes and a second with `dynamic=False`. The latter
was faster than Tessera at the largest size. Compilation is excluded.
Raw [CUDA](cub.tsv) and [PyTorch](torch-energy.tsv) measurements.

## Matrix multiplication

Square F32 matrices of ones. Every output entry was checked. The ordered
kernel computes one dot product per thread. cuBLAS can use different
arithmetic and scheduling. Copy-inclusive timings include checking the
downloaded matrix for finite values.

| Side | Ordered µs | With copies µs | cuBLAS µs | With copies µs |
|---:|---:|---:|---:|---:|
| 32 | 6.624 | 24.397 | 7.648 | 24.557 |
| 128 | 12.640 | 50.066 | 8.320 | 51.567 |
| 512 | 248.000 | 453.923 | 24.768 | 293.892 |

The separate [frozen CPU regression](gpu-frozen.tsv) retained all 50
within 2×, with 30 wins and a median ratio of 0.9025.

## Persistent training, spikes 89–91

[Session benchmark](session.py) on the same RTX 3090, `cuda-tree`, binary64.
Each column has one shared weight, fitted to targets of two with unit features.
At rate `0.25 / rows` the residual halves each step. The harness checks the
initial gradient and the expected loss after each command.

| Rows × columns | Fresh gradient (ms) | Warm step (µs) | 16 steps (µs per step) |
|---|---:|---:|---:|
| 2 × 2 | 162.814 | 23.946 | 7.360 |
| 64 × 256 | 153.531 | 33.691 | 20.399 |
| 256 × 1024 | 158.202 | 81.573 | 67.096 |
| 1024 × 1024 | 180.258 | 402.066 | 429.525 |

Fresh times include startup, text I/O and returning a gradient (median of
three). Warm times measure a Python pipe round trip with a cached starting
gradient, a parameter backup, updates, recomputed losses and gradients, and
one status check (median of nine). Loading, resetting weights and requesting
the scalar loss are outside the warm interval. These measure different tasks.
Batching reduced per-step time on the three smaller shapes and cost about
7% on the largest in this run. [Raw results](session.tsv).

## Dense network training, spikes 92–94

[XOR training](../../GPU.md#train-two-matrices-on-xor) on the RTX 3090,
binary64, four examples, three hidden units, 12 trainable scalars.
The two gradient fields share one forward and reverse pass. Both policies
reduced summed squared error from 2.158358 to 1.757 × 10⁻⁹ after 500 steps.

| Target | Warm µs per update |
|---|---:|
| `cuda` | 40.270 |
| `cuda-tree` | 36.143 |

The [harness](mlp.py) resets both weights and reads the initial loss to
cache gradients before timing. It measures a single `step 500 0.05` pipe
round trip divided by 500, median of nine batches after one warm-up.
Each batch includes the backup and final status check. This tiny example
tests training correctness and launch overhead. It establishes no GPU
speedup over CPU training. [Raw results](mlp.tsv).

## Character model, spikes 95–100

The [training example](../../GPU.md#character-level-language-model) uses
one 16-wide attention head and 20 characters. The driver shuffles 576
distinct synthetic sentences once and holds out 64. Each example has
27 next-character predictions. The table reports mean negative log
likelihood in natural units per character and its exponential, measured
on the held-out split. The model sees the correct prefix for each prediction.
One RTX 3090 run with `cuda-tree`, F32 and AdamW at 0.005:

| Updates | Nats/character | Perplexity |
|---:|---:|---:|
| 0 | 3.033765 | 20.7753 |
| 500 | 0.285143 | 1.3300 |
| 1,000 | 0.284716 | 1.3294 |
| 1,500 | 0.290275 | 1.3368 |
| 2,000 | 0.279058 | 1.3219 |

Training from scratch for 2,000 steps and restarting from 1,000 produced
byte-identical final snapshots. To repeat the comparison, run the two
training commands in the guide, then:

```sh
python3 examples/char_lm.py target/char-lm --save target/continuous.state
cmp target/continuous.state target/final.state
```

The three samples from the prompt `a ` at temperature 0.8 were:

```text
a red dog rat by a tan hen.
a big fox hid by a tan dog.
a tan hen rat by a old cat.
```

The sentences share a fixed template and a small vocabulary. Many
positions are predictable from position alone. The model still combines
parts of different verbs (`rat` instead of `ran` or `sat`). This measures
learning on the synthetic task and gives no estimate of performance on
unrestricted text.

## Reproduction

```sh
cargo build
taskset -c 8 python3 performance/gpu/session.py
taskset -c 8 python3 performance/gpu/mlp.py
# Driver and optional cuBLAS for the matrix comparison:
taskset -c 8 python3 performance/gpu/bench.py
# Optional comparisons only, using NVCC 13.5 and an existing PyTorch environment:
nvcc -arch=sm_86 -O3 performance/gpu/energy.cu -o target/gpu-cub
taskset -c 8 target/gpu-cub
taskset -c 8 python3 performance/gpu/torch_energy.py
taskset -c 8 cargo run -q --example frozen
```
