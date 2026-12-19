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

## Supported graphs

The GPU backend accepts one final result. Compatible elementwise operations
fuse into one PTX entry. Output-index alignment uses strides of zero for
broadcast axes. Supported cases include:

- `+`, `-`, `×`, `/`, `abs`, `sqrt`, scalar literals and optionally a final
  `sum`. Arithmetic intermediates must have the final map shape.
- A standalone rank-two transpose or a direct rank-two `A @ B` of two
  inputs, including the equivalent recognized `einsum`.
- `grad(sum (expression), input)` on matching `Real` input shapes for
  pointwise addition, subtraction and multiplication. The GPU computes
  gradients and still evaluates the objective to check for failures.

The CPU F32 subset additionally supports reshape, swaps, axis sums,
`sign`, general contractions and batched products. AD, `exp`, normalization
and attention still require `Real`. General reverse graphs and the
multi-head training example currently execute on CPU. Only device zero
is used. The CLI creates a context per invocation; `--bench` reuses
buffers and the loaded module for warm measurements within that process.
There is no automatic offload decision or persistent GPU training session.

## Verification

```sh
cargo test --test gpu
mise x lean@4.36.0 -- cargo test --test gpu -- --include-ignored
```

The first command needs no GPU. On Linux it builds both targets and checks
the missing-driver diagnostic. The second also requires the GPU, cuBLAS
and Lean. [Tests](tests/gpu.rs) compare generated executables with CPU
results and exercise partial blocks, cancellation, overflow and empty input.
[Lean](verification/Gpu.lean) checks exact pairwise addition, shared-memory
index bounds and progress of the block reduction. Floating-point equivalence,
the PTX generator, driver ABI and synchronization remain outside those proofs.

[Measurements and reproduction commands](performance/gpu/README.md)
