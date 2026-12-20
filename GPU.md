# Optional GPU compilation

Tessera defaults to CPU execution. The compiler generates [PTX](src/composite/arrays/gpu.rs)
directly. Rust builds a small executable containing the PTX and a
[driver loader](src/composite/arrays/driver.rs). At runtime the NVIDIA
driver compiles PTX for the installed GPU.

| Operation | Requirements |
|---|---|
| CPU execution, tests, PTX export | Standard Tessera build |
| Build a GPU executable | Tessera and `rustc` on Linux x86-64 |
| Run `cuda` or `cuda-tree` | NVIDIA driver with `libcuda.so.1`, PTX 7.0 and an SM 7.0+ device |
| Run `cublas` | Same driver plus the optional cuBLAS shared library |

There are no additional Cargo dependencies. Building and running the two
PTX targets needs no `nvcc`, CUDA headers, `libcudart`, Python, or toolkit
installation. Only the optional handwritten benchmark uses `nvcc`. The
generated host uses the build machine's native CPU features. Rebuild on
the deployment host if the CPU differs.

## First program

```tessera
energy : Vec F32 n → F32
energy(x) ← sum (x²)
```

```sh
cargo build
echo '1 2 3' | target/debug/tessera run examples/energy.tes
target/debug/tessera plan examples/energy.tes --ptx-tree
target/debug/tessera build examples/energy.tes --target cuda-tree -o target/energy
echo '1 2 3' | target/energy --bench
# ⟨result: 14⟩
```

Use a new output path for each build. `run` and `inspect` are CPU operations.
The generated program reads whitespace-separated elements on stdin. Arrays
are concatenated in signature order and use the [usual dimension bindings](ARRAYS.md).
An unavailable driver or unsupported graph produces an error; select
`--target cpu` explicitly for a CPU binary.

```sh
target/debug/tessera build examples/gpu-product.tes --target cuda -o target/mm
seq 1 12 | target/mm --dims m=2,n=2
# ⟨result: [[58, 64], [139, 154]]⟩
target/debug/tessera build examples/gpu-gradient.tes --target cuda -o target/dx
echo '1 -2 0.5 4 5 6' | target/dx
# ⟨result: [-8, -36, -20]⟩
```

## Numerical choices

- **`cpu`** is the default. `F32` rounds each arithmetic operation to
  binary32. `Real` and `F64` denote binary64. A signature must use one
  precision throughout. Decimal literals are parsed as `f64` then converted
  to the selected precision. Inputs are parsed directly at that precision.
- **`cuda`** uses separate round-to-nearest operations. Parallel threads
  compute the map. A single thread sums in source order when required.
  This preserves the specified accumulation order but serial sums are slow.
  Inspect with `plan PROGRAM --ptx`.
- **`cuda-tree`** explicitly opts into a different reduction order. Each
  256-lane block computes the map, pads its last partial block with zeros
  and combines halves with strides 128, 64, …, 1. Further launches apply
  the same tree to the partials. Empty sums give zero. The graph stays on
  device between launches. Inspect with `--ptx-tree`.
- **`cublas`** selects vendor SGEMM/DGEMM for a single matrix product.
  It uses the library's default arithmetic policy, including its choice of
  accumulation order. Input and final output finiteness are checked.
  Intermediate rounding, failure and reproducibility can differ from `cuda`.

For `sum x` with F32 inputs `1e20 -1e20 1`, ordered execution gives 1 and
the tree gives 0. Reordering can also change overflow behavior. Both PTX
targets reject non-finite inputs, non-finite map intermediates and non-finite
results. No approximation error bound is inferred.

PTX builds use a shared arithmetic failure flag; it cannot identify the
first failing source operation or logical element. cuBLAS does not expose
the first failing intermediate operation either. Use
`tessera build PROGRAM --require-first-failure -o OUTPUT` when those
ordering guarantees matter. This accepts the CPU target and rejects
`cuda`, `cuda-tree`, and `cublas` before producing an executable. CPU
dense sums report the zero-based logical input index of a checked failure,
including on strided views. Elementwise arithmetic reports the logical
index in the result shape, including broadcast axes.

## Supported graphs

The GPU backend accepts one final result or a record of gradients of one
scalar loss. Compatible elementwise operations
fuse into one PTX entry. Output-index alignment uses strides of zero for
broadcast axes. Supported cases include:

- `+`, `-`, `×`, `/`, `abs`, `sqrt`, scalar literals and optionally a final
  `sum`. Arithmetic intermediates must have the final map shape.
- A standalone rank-two transpose or a direct rank-two `A @ B` of two
  inputs, including the equivalent recognized `einsum`.
- `grad(sum (expression), input)` for pointwise `Real` addition, subtraction
  and multiplication. The parameter can match the map shape or occur once
  with a trailing shape shared across leading axes. Each parameter lane
  sums its contributions in row order, even with `cuda-tree`.
- Dense `Real` and `F32` training graphs with rank-two matrix products, transpose, equal-shape
  `+`, `-`, `×`, `/`, scalar literals, `sqrt`, `abs` and a final `sum`.
  Return a gradient or a record of gradients for distinct entry inputs.
  F32 also supports explicit non-scalar array reshapes, rank-three products
  with equal batch axes and transposition of the last two axes. Broadcast
  parameters remain unsupported on this path.
  A differentiated `sqrt` or `abs` at zero fails, as on CPU.

The CPU F32 subset additionally supports inferred reshape dimensions, general
swaps, axis sums, `sign`, general contractions and higher-rank batched products. Standalone `exp` and
the fused `attention` primitive still require `Real`.
The F32 example below composes causal attention from matrix operations.
General reverse graphs and the
multi-head training example currently execute on CPU. Only device zero
is used. The CLI creates a context per invocation; `--bench` reuses
buffers and the loaded module for warm measurements within that process.
There is no automatic offload decision.

## Persistent sessions

Use `--session` to keep a fixed graph, shapes and buffers on device until
`quit` or EOF. The [fit example](examples/gpu-fit.tes) learns one scale
per column shared by two rows. Its loss is `sum ((features × weights - targets)²)`.

```sh
target/debug/tessera build examples/gpu-fit.tes --target cuda-tree -o target/fit
target/fit --session --dims cols=2 <<'EOF'
load 1 2 2 1 0 0 3 4 6 2
loss
step 1 0.05
get 1
loss
quit
EOF
```

```text
ready
65
ok 1
[1.5, 1]
16.25
bye
```

Send one command per line. Start with `load VALUES...` containing all
inputs in signature order. After `ready`, each nonempty line gets one reply.

| Command | Effect |
|---|---|
| `run` | Return the normal program result (the gradient for `grad`). |
| `get INDEX` | Read one input, indexed from zero. |
| `set INDEX VALUES...` | Replace one input of the same size and invalidate cached results. |
| `loss` | Return the scalar objective of a gradient program. |
| `step COUNT RATE` | Update all returned `grad` targets 1–10,000 times using a positive finite learning rate. |
| `adamw COUNT RATE` | Update all F32 gradient targets using AdamW and the same count limits. |
| `logits [ROW]` | Read one row of the scores feeding a final `sum (crossEntropy(...))`. Defaults to the last row. |
| `append ROW TOKEN` | Set a token and return its scores in a supported causal F32 graph. Start at row zero or continue immediately after `logits ROW` or `append ROW TOKEN` with the next row. |
| `snapshot` | Return one text line containing the F32 training state. |
| `restore STATE` | Load a snapshot into an initialized session of the same program and shape. |
| `quit` | Reply `bye` and release the context. |

Each step computes `weights − rate × gradient` on the current batch.
In the fit example use `set 0 ...` and `set 2 ...` to change features and targets while
retaining the learned weights. The host submits launches; parameters,
the backup, intermediate arrays and gradients stay on the GPU. Only a
four-byte status flag comes back per `step` command. The final loss and
gradient are checked and cached for reuse. A non-finite calculation rolls
back the whole command and returns `error: ...`; device failures can
require restarting. State lasts only for the process lifetime. Use `get`
before quitting to save learned values. `--bench` and `--session` are exclusive.

## Train two matrices on XOR

The [network](examples/gpu-mlp.tes) uses a smooth, bounded activation:

```tessera
train(x,w,v,target) ←
  z ← x @ w
  hidden ← z / ((1.0 + z²) → sqrt)
  prediction ← hidden @ v
  loss ← sum ((prediction - target)²)
  ⟨ dw: grad(loss,w)
    dv: grad(loss,v) ⟩
```

The [input](examples/gpu-xor.input) contains four rows `[a,b,1]`, two
initial weight matrices and targets `[0,1,1,0]`. The constant feature
provides the first layer's bias. Run from the repository root:

```sh
target/debug/tessera build examples/gpu-mlp.tes --target cuda-tree -o target/mlp
target/mlp --session --dims n=4,d=3,h=3,k=1 <<EOF
load $(cat examples/gpu-xor.input)
loss
step 500 0.05
loss
get 1
get 2
quit
EOF
```

`run` returns `dw` and `dv` together. Both use the same forward values
and reverse pass. Each step applies both updates before recomputing the
loss and gradients. A numerical failure restores both matrices.

Inspect the generated launches with `plan examples/gpu-mlp.tes --ptx-tree`.
The compiler fuses the activation into one forward kernel and its reverse
operations into another. It saves intermediate values in device memory.
For `C = A @ B`, the reverse kernels accumulate `dC @ Bᵀ` and `Aᵀ @ dC`
by changing read strides. Only paths to requested parameters need gradients.
The host schedules launches and the GPU performs all tensor arithmetic.

## Character-level language model

[The Tessera model](examples/char-lm.tes) predicts the next character at
each position. One attention head reads the current character and its
prefix. The 0.25 scale assumes a head width of 16. The model learns
token and position embeddings, three projection matrices and an output
matrix. There are 1,840 parameters at the example dimensions.

```tessera
x ← embedding(emb,tokens) + pos
q ← x @ wq
k ← x @ wk
scores ← (q @ (k → transpose)) × 0.25
weights ← causalSoftmax(scores)
hidden ← x + (weights @ (x @ wv))
logits ← hidden @ out
loss ← sum (crossEntropy(logits,labels))
```

Run from the repository root using a fresh binary path:

```sh
cargo build
target/debug/tessera build examples/char-lm.tes --target cuda-tree -o target/char-lm
python3 examples/char_lm.py target/char-lm --steps 1000 --save target/first.state
python3 examples/char_lm.py target/char-lm --resume target/first.state --steps 1000 --save target/final.state
python3 examples/char_lm.py target/char-lm --resume target/final.state --steps 0
```

The [Python standard-library driver](examples/char_lm.py) constructs the
corpus, initializes parameters, submits one example per step and samples
characters from logits. All tensor calculations, gradients and parameter
updates run in Tessera's generated executable. The host computes two
AdamW bias corrections once per step. After an input change, `logits`
runs just the forward passes through the scores and downloads one row.
It skips cross-entropy and reverse mode. It can reuse scores from a
cached gradient. The original character driver uses full-context inference.

### F32 sequence operations

- `embedding(table,ids)` gathers rows from a vocabulary × width matrix.
  The reverse pass sums contributions for repeated IDs in position order.
- `scores → softmax 1` normalizes matrix rows. `causalSoftmax(scores)`
  takes a square matrix or a batch of square matrices and normalizes
  columns 0 through the row index, writing zero elsewhere. The mask
  restarts in each batch member. The reverse pass uses the same prefix.
- `x → layerNorm 1` centers each matrix row and scales by the reciprocal
  square root of its population variance plus 10⁻⁵. The F32 path subtracts
  the first element before computing the mean, checks for overflow in the
  sum of squared deviations, and has no learned gain or bias.
- `crossEntropy(logits,labels)` returns one loss per row. It subtracts
  the row maximum before exponentiation and computes the loss directly
  from logits, avoiding a logarithm of a rounded zero probability.

IDs and labels are zero-based vector inputs stored as F32 to match the
array signature. They must be integral and in range. Differentiation
with respect to these discrete inputs is rejected. The CPU interpreter
and generated CPU code support the operations. GPU lowering currently
supports them inside gradient graphs. Softmax and cross-entropy require
`cuda-tree` on GPU because they use approximate PTX exponential and
logarithm instructions. CPU and GPU results can differ by rounding.

### Optimizer and checkpoints

AdamW uses β₁ = 0.9, β₂ = 0.999, ε = 10⁻⁸ and decoupled weight decay
0.01 on all targets. A numerical failure rolls back weights, both
moments and the step counter. Replacing a trained parameter or completing
an SGD update resets AdamW; replacing tokens and labels preserves it.

The caller saves the `snapshot` reply and supplies it after `restore`
in a new session following the initial `load`. Snapshots contain **all
inputs including the current training example**, both optimizer moments
and the step counter. The compatibility tag checks the generated graph
and dimensions. It is not authentication. Keep the vocabulary, data
order, sampling policy and learning rate with the caller. The example
reconstructs those from fixed seeds and the absolute step number.
Exact replay was tested on the same build and GPU.

## Train a decoder on real text

[The decoder](examples/decoder.tes) uses 96 characters of context, two
16-wide causal heads, a 32-wide residual stream and a 64-wide feed-forward
layer. It applies layer normalization before attention, before the
feed-forward layer and before the vocabulary projection. Each head has
its own output projection. Adding their outputs implements the same
linear map as concatenating heads and then multiplying by a stacked
projection matrix. All 13 trainable tensors share one reverse pass.

```sh
cargo build
target/debug/tessera build examples/decoder.tes --target cuda-tree -o target/decoder
python3 examples/decoder.py target/decoder --steps 10000 --save target/decoder.json
python3 examples/decoder.py target/decoder --resume target/decoder.json --steps 30000 --save target/decoder-40k.json
python3 examples/decoder.py target/decoder --resume target/decoder-40k.json --steps 0 --prompt "alice was " --chars 240
```

The [driver](examples/decoder.py) downloads a pinned copy of Lewis Carroll's
[*Alice's Adventures in Wonderland*](https://www.gutenberg.org/ebooks/11)
from Project Gutenberg once, checks the file digest and caches it in
`target/alice-pg11.txt`. It uses Chapters I–XI for training and Chapter XII
for validation. To stay offline, supply `--text PATH` with your own UTF-8
corpus and a `--prompt` in its alphabet. This uses the first 90% of the
normalized text for training. Text is lowercased and whitespace collapsed.
The validation alphabet maps unseen characters to `�`.

Snapshots include the vocabulary and a digest of the normalized text.
Supply the same corpus on resume. `--steps` counts additional updates;
zero evaluates and samples the saved model. The program generates one
character at a time using a sliding window and a default temperature of
0.8. The standard-library driver handles text, checkpoint I/O and sampling.
PyTorch is used only by the [optional comparison](performance/gpu/decoder_bench.py).

For dense gradient programs, `--bench` also reports CUDA event timings
for individual generated passes on stderr. These come from separate
instrumented launches. Use the uninstrumented resident time for totals.

## Stacked decoder and incremental generation

The [larger example](examples/stacked.tes) has two blocks, four 16-wide
heads per block, 128 residual channels and a 384-wide feed-forward layer.
It uses 41 inputs including 39 trainable tensors. With the Alice vocabulary
this gives 285,184 parameters. The driver selects a learning rate of 0.0006.

```sh
target/debug/tessera build examples/stacked.tes --target cuda-tree -o target/stacked
python3 examples/decoder.py target/stacked --stacked --steps 10000 --save target/stacked-10k.json
python3 examples/decoder.py target/stacked --stacked --resume target/stacked-10k.json --steps 10000 --save target/stacked-20k.json
python3 examples/decoder.py target/stacked --stacked --resume target/stacked-20k.json --steps 0 --prompt "the rabbit "
```

Both decoders use `append` by default. The compiler tracks which rows and
transposed columns depend on a token. An attention reduction over positions
requires a causal mask. Each append computes the new query, key and value
and reuses earlier keys and values in the existing device buffers. Only
the requested prefix is evaluated and checked. An append changes the
input like `set` and invalidates gradients; a numerical error requires a
fresh prefix and can leave the new token in place. `set`, updates, restore
and errors invalidate continuation. Once the 96-character window slides,
learned positions change, so the driver recomputes all rows. Use `--no-cache`
to recompute every time or to run an older executable.

Dense F32 products and their pullbacks use 16×16 shared-memory tiles
when all three dimensions are at least 16. Set `TESSERA_GPU_TILES=0` to
disable tiling or `=1` to force it even for small dimensions. The inner
loop retains separate rounded products and ordered additions. Dense
sessions and benchmarks try driver graph capture for the evaluation
passes, with direct launches as fallback. `TESSERA_GPU_GRAPH=0` disables
capture; `=1` requires it. Updates, backups and error checks stay outside
the captured passes. The CPU build and runtime require no CUDA libraries.
The [measurements](performance/gpu/README.md#decoder-optimizations-spikes-106109)
check equivalence on two models. These checks do not prove PTX correctness,
stream ordering or the compiler's prefix analysis.

### Observe a resident session

Pass `--session --observe metadata` to a generated `cuda` or `cuda-tree`
executable. The ordinary replies stay on stdout. Stderr adds lines prefixed
with `device-observation ` followed by version 1 JSON. Use this option only
when the session's paths, outcomes, timings and traffic can be disclosed
to the stderr destination. The default is off.

- The opening row reports target, element precision, selected pass variants
  and the forward, training and append graph paths. `template_launches`
  counts kernel submissions captured in a template. It does not count
  executions. `capture_failed` and `api_unavailable` report fallback;
  `disabled` reports an explicit `TESSERA_GPU_GRAPH=0`.
- The `load` and subsequent command rows report cumulative `accepted` and
  `completed` launch and copy counts and transfer bytes, with upload (H2D),
  device copy (D2D) and download (D2H) kept separate. A successful blocking
  device-to-host application read witnesses completion of the accepted
  default-stream prefix. A later row can therefore confirm work from an
  earlier command. Other pending work is not counted as completed. A
  replay counts as one submission and is separate from direct launches.
  `failed_calls` counts rejected tracked CUDA calls; `ok` is the application
  command outcome. Memsets are outside the launch and copy counts.
- `host_enqueue_ns` is cumulative host time in physical launch and replay
  APIs. `host_copy_ns` is cumulative host time in the copy APIs and can
  include waits. `device_batch_us` is an elapsed CUDA-event measurement for
  `step` or `adamw`, from immediately before backup through the last queued
  evaluation, excluding the final status transfer and diagnostic summary.
  It can include gaps waiting for the host to submit work. The application
  status read is already blocking; the observer adds no synchronization to
  obtain the event result. An unavailable reading is `null`. It is a
  batch duration, with no absolute device clock or per-kernel timing.

For a successful `step` or `adamw`, `--observe scalar` also copies the
resident final loss. `--observe tensor` copies the first trainable input
in gradient result order and reports its finite minimum and maximum
(never the raw tensor). Tensor capture is limited to 64 KiB of copied and
scanned elements per command; larger tensors report `budget_exceeded`
without a copy. Each requested summary that reads data uses a separate
blocking read. Its cost and any capture failure are reported in `summary`,
outside the application traffic. These modes explicitly disclose values.

The stderr stream is local diagnostics and can block on its destination.
It is neither a sealed trace nor a replay file. See the
[bounded XOR measurement](notes/investigations/device-observation/report.md)
for the observed costs on one desktop GPU.

## Offline CPU training on Tiny Shakespeare

Provide a local copy of [the pinned Tiny Shakespeare edition](https://github.com/karpathy/char-rnn/tree/master/data/tinyshakespeare).
The CPU example reads only the supplied file through `std.fs`, caps the
read at the pinned edition's byte length, and verifies the SHA-256 digest
before preparing the text. It uses Tessera's seeded row batches, batched
Transformer and grouped CPU AdamW. No CUDA or network access is required.

```sh
cargo run --offline --release --example shakespeare_train -- \
    --corpus /path/to/tinyshakespeare.txt --steps 1 --save target/shakespeare-cpu.json
cargo run --offline --release --example shakespeare_train -- \
    --corpus /path/to/tinyshakespeare.txt --steps 1 --resume target/shakespeare-cpu.json \
    --save target/shakespeare-cpu.json --prompt "JULIET: "
cargo test --offline --example shakespeare_train
cargo test --offline --example shakespeare_train flat_adapter_parity_with_imported_python -- --ignored
```

The model has 39 trainable tensors and 1,098,240 parameters at vocabulary
65. Each invocation validates every complete 256-prediction block and
reports nats per prediction and perplexity. `--generate N` controls the
number of new runes, and `--generate 0` skips sampling. Generation uses
the last 64 runes as context and a separate key from training.
`--steps` counts additional updates when resuming. Use the same build
and `--seed` (default 9001) to resume. The CPU checkpoint includes the
edition, alphabet, model shape, numerical/sampling policy, optimizer
settings, next step, weights and both moment tensors.

## Batched training on Tiny Shakespeare

[The program](examples/batched.tes) shares two blocks of weights across
four independent 64-character windows. The residual width is 256, each
block has four 32-wide heads and the feed-forward width is 768. Token and
position embeddings are shared. The position IDs restart at zero in each
window. Projections operate on 256 rows; reshaping into `[4,64,32]`
keeps each sequence's attention independent. The objective sums 256
next-character losses before one AdamW update at 0.0004.

```sh
cargo build
target/debug/tessera build examples/batched.tes --target cuda-tree -o target/batched
python3 -B examples/batched.py target/batched --tf32 --steps 5000 --save target/shakespeare-5k.json
python3 -B examples/batched.py target/batched --tf32 --steps 5000 --resume target/shakespeare-5k.json --save target/shakespeare-10k.json
python3 -B examples/batched.py target/batched --tf32 --steps 0 --resume target/shakespeare-10k.json --prompt "JULIET: "
```

The [standard-library driver](examples/batched.py) downloads
[Tiny Shakespeare](https://github.com/karpathy/char-rnn/tree/master/data/tinyshakespeare)
once, checks its SHA-256 digest and caches it at `target/tinyshakespeare.txt`.
Case and line breaks are preserved. Omit `--tf32` for F32 training.
Resume with the same precision. Generation recomputes the batch with the
prompt in the first window and padding in the other three.

For CPU-only corpus preparation and batches, use
[`examples/shakespeare.tes`](examples/shakespeare.tes) with an explicitly
provisioned copy of that edition. The Linux launcher grants read access to
the named file relative to the specified directory. Tessera reads it
through `std.fs.tryReadBytes` with a limit of 1,115,394 bytes.

```bash
cargo build --offline --bin tessera --example shakespeare_file
target/debug/examples/shakespeare_file /path/to tinyshakespeare.txt $'ROMEO:\n' 9001 17
python3 -B tests/shakespeare_parity.py \
    target/debug/tessera target/debug/examples/shakespeare_file /path/to/tinyshakespeare.txt
cargo test --offline --test shakespeare --test batched_symbolic
```

The Tessera entry checks the byte digest, decodes UTF-8 strictly, splits
at `floor(9n/10)` Unicode scalars, and assigns IDs by sorting only the
training alphabet. It rejects an empty prompt or the first rune missing
from that alphabet in validation or the prompt. `batchAt` reproduces
`windows/1` starts at an absolute step. `batchFromOffsets` accepts starts
from Python and produces four rows of 64 tokens, shifted labels, and
positions that restart at zero. The parity check compares the full corpus
encoding and both batch paths; the model tests compare attention and
gradients against four independent sequences.

For other batch and context sizes, use the standalone
[symbolic batch graph](ARRAYS.md#real-arrays-and-contractions). Build it
with `--target cuda-tree` and supply the matching input tensors and
`--dims` directly. The `batched.py` driver above supplies the fixed
four-by-64 layout. To compare the symbolic CUDA executable against CPU
on a CUDA-capable machine, run:

```sh
cargo test --offline --test batched_symbolic standalone_cuda_tree_matches_cpu -- --ignored
```

### Execution choices

- With adjacent rank-three `causalSoftmax(scores) @ values`, one block
  computes a probability row and multiplies it by the values using shared
  memory. Sequence length and value width must fit 256 lanes. The score
  product and reverse passes remain separate. Probabilities are saved for
  the pullback. `TESSERA_GPU_FUSE=0` disables this fusion.
- `--tf32` sets `TESSERA_GPU_TF32=1` for the generated process. This requires
  `cuda-tree` and SM 8.0 or newer. Eligible rank-two forward and reverse
  products round operands to TF32 and use `mma.sync` with F32 accumulation.
  Output rows must be multiples of 16, columns and inner dimension multiples
  of eight. Other products stay F32. Startup reports the MMA pass count and
  fails if none qualify. Parameters, gradients and AdamW state stay F32.
  The executable emits PTX directly; the toolkit and cuBLAS are unnecessary.
- TF32 changes rounding and can change failures and training trajectories.
  Finite output checks and transactional updates still apply. Incremental
  `append` is disabled in this mode. The [numerical comparisons](performance/gpu/batched-bench.txt)
  are bounded tests; they do not prove equivalence or verify PTX execution.

## Verification

```sh
cargo test --test gpu
mise x lean@4.36.0 -- cargo test --test gpu -- --include-ignored
```

The first command needs no GPU. On Linux it builds both targets and checks
the missing-driver diagnostic. The second also requires the GPU, cuBLAS
and Lean. [Tests](tests/gpu.rs) compare generated executables with CPU
results and exercise partial blocks, cancellation, overflow and empty input.
They also check all 12 XOR parameters against centered finite differences
and exercise rollback after a failed multi-parameter update.
The small sequence test checks all 26 parameters against finite differences,
compares CPU and GPU gradients, changes a future token to check causality
and restarts AdamW in a new process.
[Lean](verification/Gpu.lean) checks exact pairwise addition, shared-memory
index bounds, progress of the block reduction and the exact local identity
behind both matrix gradient contributions. It also checks embedding index
bounds and equality of visible prefixes. Floating-point equivalence,
the PTX generator, driver ABI and synchronization remain outside those proofs.

[Measurements and reproduction commands](performance/gpu/README.md)
