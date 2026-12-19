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

## Decoder on real text, spikes 101–105

[Run the two-head decoder](../../GPU.md#train-a-decoder-on-real-text) on
the RTX 3090, F32 `cuda-tree`, AdamW at 0.002 and one random 96-character
window per update. The normalized training text contains 130,678 characters.
The final chapter contains 11,475. Validation takes consecutive windows
with a stride of 96 and scores 11,424 next characters, excluding the first
character and the incomplete tail. Perplexity is the exponential of mean
negative log likelihood in nats per character.

| Updates | Validation nats | Perplexity |
|---:|---:|---:|
| 0 | 3.89426 | 49.1195 |
| 2,000 | 2.31918 | 10.1673 |
| 6,000 | 1.93419 | 6.9184 |
| 10,000 | 1.82488 | 6.2020 |
| 20,000 | 1.75234 | 5.7681 |
| 30,000 | 1.73035 | 5.6426 |
| 40,000 | 1.70610 | 5.5074 |

The first run processed 97,342 training characters/s. Resuming from the
10,000-step checkpoint for another 30,000 updates gave 99,517 characters/s.
These wall times include choosing windows, transfers and status checks,
and exclude startup, validation and checkpoint I/O. At step 40,000 the
model generated 5,268 characters/s. The default sample begins:

> alice was a says, the longe!" said to see. "welly had is. and they with alice of (wlitter gare off to for our allice fith lof whly yor said a to of herpise caterplaince,

The model picks up fragments of dialogue but still invents words and
loses sentence structure. This split measures prediction on one book.

### PyTorch comparison

Run `python3 performance/gpu/decoder_bench.py target/decoder` from the
repository root in an existing PyTorch CUDA environment. The
[harness](decoder_bench.py) uses identical F32 initial weights and input,
packs the two heads for PyTorch SDPA, disables TF32 and uses fused AdamW.
On the first window, absolute loss error was 3.79 × 10⁻⁶, maximum last-row
logit error 5.37 × 10⁻⁷ and maximum absolute gradient error 1.34 × 10⁻⁵
across all 13,952 parameters. [Raw run](decoder-bench.txt).

| Measurement | Tessera | PyTorch eager | PyTorch CUDA graph |
|---|---:|---:|---:|
| Resident forward + backward, µs | 379.8 | 746.1 | 201.2 |
| Resident AdamW update, µs | 456.3 | 751.1 | 228.3 |
| New window per update, µs | 990.9 | 960.3 | — |
| Generation, characters/s | 5,161 | 6,196 | 9,336 |

Resident updates reuse a fixed window. Each sample covers 16 updates,
with one synchronization per sample, median of nine after warm-up.
Tessera also backs up the batch and checks for numerical failure.
Changing windows forces a synchronization each update on both systems.
Tessera sends two text commands to replace inputs and computes gradients
both before the update and after it for rollback safety. PyTorch computes
one gradient per update. Generation uses the same Python sampler and
initial weights, median of five runs of 240 characters, recomputing the
whole context without a key/value cache. Graph capture is excluded.

Tessera forward/backward time is a median of nine individual CUDA event
measurements. PyTorch times are synchronized wall times averaged over 16
calls per sample and include Python dispatch. In a separate Tessera
diagnostic run, the sum of per-pass medians for matrix products was 87 µs
forward and 243 µs backward, the largest cost. The inserted events add
overhead, so those timings cannot be summed to recover the resident total.
The captured PyTorch graph was about twice as fast on resident updates.

## Decoder optimizations, spikes 106–109

On the same RTX 3090, the [new run](decoder-optimized.txt) of
`python3 performance/gpu/decoder_bench.py target/decoder` gave the
following results for the original 13,952-parameter model. The new
Tessera driver uses incremental decoding until the window slides.
PyTorch still recomputes the full context. The generation comparison
measures these two implementations, with no PyTorch KV cache.

| Measurement | Tessera | PyTorch eager | PyTorch graph |
|---|---:|---:|---:|
| Forward + backward, µs | 246.4 | 744.8 | 212.3 |
| Resident AdamW, µs | 289.9 | 873.8 | 218.9 |
| Changing window AdamW, µs | 656.3 | 941.8 | — |
| Generation, characters/s | 7,840 | 6,990 | 9,661 |

Maximum absolute gradient difference remained 1.34 × 10⁻⁵. The graph
baseline still wins on resident updates. Tessera captures evaluation
passes; PyTorch captures the optimizer too. The changing-window comparison
includes the extra Tessera gradient evaluation described above.

After [building both examples](../../GPU.md#stacked-decoder-and-incremental-generation),
run `python3 performance/gpu/decoder_variants.py target/decoder target/stacked`
for the [separate comparison](decoder-variants.txt). Each entry is the
median time per resident update over nine batches of 16 after one warm-up
batch. Variability between runs exceeds some of the differences here.

| Model | Direct, µs | Tiles only | Graph only | Both |
|---|---:|---:|---:|---:|
| One block | 458.9 | 321.7 | 360.9 | 316.7 |
| Two blocks | 2,281.4 | 1,488.8 | 2,129.3 | 1,331.0 |

For both models all four variants produced identical snapshots after
160 updates. Incremental scores matched full evaluation at all 96 positions.
On the two-block model, caching raised throughput from 1,982 to 2,587
characters/s for 80 characters and from 1,964 to 2,131 for 240 characters
(median of five after warm-up). The smaller model went from 7,232 to
8,544 and from 8,082 to 8,190 respectively. The advantage shrinks because
the window slides after 87 predictions with the ten-character prompt.

The stacked model trained at about 34,750 characters/s on changing windows,
down from about 99,500 for the original model before optimization. It uses
the same split, windows and validation procedure, with smaller initial
weights and learning rate. This is a single training run with a checkpoint
restart at 10,000 steps. PyTorch parity was measured only on the small model.

| Updates | Stacked validation nats | Stacked perplexity | Original perplexity |
|---:|---:|---:|---:|
| 0 | 3.88535 | 48.6840 | 49.1195 |
| 10,000 | 1.55132 | 4.7177 | 6.2020 |
| 20,000 | 1.47685 | 4.3791 | 5.7681 |

Sample at 20,000 updates, temperature 0.8:

> alice was caresting so very were very pollarge as in the nothing to see anything at hose of the ounderst down a tone fast on busines, and the two capitals alice the very cats forts.

## Batched training, spikes 110–113

[Reproduction commands](../../GPU.md#batched-training-on-tiny-shakespeare)
and [training log](shakespeare.txt). The 1,098,240-parameter model trained
on the first 1,003,854 characters of Tiny Shakespeare. Validation uses the
last 111,540 characters, scoring 435 complete batches (111,360 targets).
Each batch contains four independent 64-character contexts. The vocabulary
has 65 characters. This dataset and context differ from Alice, so compare
perplexity within this run.

| Updates | Validation nats/character | Perplexity |
|---:|---:|---:|
| 0 | 4.34174 | 76.8410 |
| 1,000 | 2.13916 | 8.4923 |
| 5,000 | 1.79686 | 6.0307 |
| 10,000 | 1.69596 | 5.4519 |

TF32 training processed 44,986 characters/s before the checkpoint at
5,000 and 44,903 after restart. The timer includes window selection,
input replacement, two evaluations per changing-window update and
rollback checks. Validation, startup and checkpoint I/O are excluded.
Generation reached 1,062 characters/s at 10,000 updates. The model
learned dialogue formatting but still invents words and loses syntax.

Run `python3 -B performance/gpu/batched_bench.py target/batched` with
PyTorch CUDA installed for the [comparison](batched-bench.txt). On the
RTX 3090 the first batch used identical initial parameters and labels
in Tessera and PyTorch F32 with TF32 disabled in the reference. Errors
cover 16,640 logits and all 1,098,240 gradients. Relative error is
the norm of the gradient difference divided by the reference norm.

| Arithmetic | Softmax + value product | Resident AdamW µs | Max logit error | Relative gradient error |
|---|---|---:|---:|---:|
| F32 | Separate | 3,227 | 0.00000259 | 0.0000493% |
| F32 | Fused | 3,211 | 0.00000259 | 0.0000493% |
| TF32 | Separate | 2,812 | 0.00114 | 0.0530% |
| TF32 | Fused | 2,771 | 0.00114 | 0.0530% |

Timings are Tessera medians of nine groups of 16 fixed-window updates
after one warm-up group. The benchmark uses PyTorch for numerical checks
only. Fusion preserved scores, loss and gradients exactly on this batch;
its small timing differences may be noise. TF32 used 108 MMA passes.
Maximum absolute gradient error increased from 0.0000238 to 0.0382.
Only TF32 was trained to 10,000 updates, so the long-run effect on
validation loss is unknown.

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
