# Single-core matrix products, spikes 62–66

The [driver](../../examples/array_bench.rs) compiles this program once per run
for all seven shapes, with both optimized and direct schedules:

```tessera
checksum : Matrix Int m k × Matrix Int k n → Int
checksum(a,b) ← sum (a @ b)
```

Both schedules form the entire product. A scalar checksum keeps the cost of
formatting the result small. The [Rust comparison](bench.rs) accumulates
contiguous output rows, assumes valid bounded inputs and uses the same i64
storage. This is a handwritten loop compiled with native CPU features. It
has no explicit SIMD or blocking. No vendor library comparison was made.

| m × k × n | Rust µs | Native Tessera µs | Direct Tessera µs | Native / Rust |
|---|---:|---:|---:|---:|
| 8 × 8 × 8 | 0.160 | 0.545 | 1.014 | 3.451 |
| 32 × 32 × 32 | 4.140 | 1.875 | 48.728 | 0.453 |
| 48 × 127 × 64 | 50.258 | 18.366 | 518.959 | 0.365 |
| 128 × 128 × 128 | 159.127 | 97.440 | 2607.215 | 0.621 |
| 192 × 128 × 256 | 489.297 | 280.615 | 8230.919 | 0.582 |
| 65 × 97 × 79 | 60.321 | 61.260 | 585.818 | 1.018 |
| 80 × 95 × 112 | 62.659 | 26.895 | 965.560 | 0.430 |

Each column is the median of [run 1](arrays-1.tsv), [run 2](arrays-2.tsv)
and [run 3](arrays-3.tsv), including the ratio column. The final two shapes
were added after the schedules were chosen. The first of those exercises
incomplete tiles, the second the full SIMD path. Both losses persisted in
all three runs. The 8×8 case includes dimension parsing, input copies and
guard costs on the Tessera side. At 65×97×79 the complete-tile requirement
disables SIMD. The larger wins depend on AVX-512F and small operands.

## Reproduce

```sh
taskset -c 8 cargo run -q --example array_bench
mise x lean@4.36.0 -- cargo test --test arrays -- --include-ignored
```

Measured on a Threadripper 9970X, rustc 1.100.1, `-O -Ctarget-cpu=native`.
One pinned core, one executable, nine rounds of at least 10 ms per method,
rotating execution order. Includes allocations, final reduction and
formatting. Excludes compilation, process startup and reading element text.
Inputs cycle through signed values from −30 to 30. The harness checks the
three checksums agree before timing. [Separate tests](../../tests/arrays.rs)
compare every output element with an independent triple loop across 432
rectangular products, plus empty axes, overflow and stride cases. This
experiment is separate from the [frozen vector trial](../frozen/PROTOCOL.md).
In a [single regression run](vector-regression.tsv) all 50 vector programs
matched and stayed within 2× of Rust, with 31 wins and median ratio 0.897.

## Real contractions, spikes 67–70

`taskset -c 8 cargo run -q --example array_bench -- --real` uses the same
seven shapes and timing protocol, with inputs divided by seven in `f64`.
It computes `sum (einsum[ik,kj→ij](a,b))`. The compiler recognizes the
matrix product. These numbers cover that schedule only. The general
strided contraction and query–key scores have separate correctness tests.

| m × k × n | Rust µs | Native Tessera µs | Native / Rust |
|---|---:|---:|---:|
| 8 × 8 × 8 | 0.247 | 0.814 | 3.291 |
| 32 × 32 × 32 | 4.141 | 6.464 | 1.561 |
| 48 × 127 × 64 | 35.862 | 41.078 | 1.145 |
| 128 × 128 × 128 | 122.369 | 235.544 | 1.925 |
| 192 × 128 × 256 | 359.039 | 600.715 | 1.673 |
| 65 × 97 × 79 | 43.352 | 61.442 | 1.417 |
| 80 × 95 × 112 | 66.867 | 82.944 | 1.240 |

In this [single trial](tensor-dense.tsv), Rust won every shape. Tessera
includes dimension binding, input copies and finite checks. Both use
ordered multiplication and addition. The [integer rerun](real-integer.tsv)
retained five wins. The [frozen regression](real-vector-regression.tsv)
retained 50/50 within 2×, with 32 wins and a median ratio of 0.900.

## Scaled dot-product attention, spikes 71–74

`taskset -c 8 cargo run -q --example array_bench -- --attention` times
`sum (attention(q,k,v))` for one head, with three matrices of shape `t × d`.
It excludes projections and layer normalization. The [handwritten Rust loop](attention.rs)
also reuses a score row. Tessera additionally binds dimensions, copies inputs
and checks finite values. All three checksums must agree before timing.

| Tokens × depth | Rust µs | Fused µs | Materialized µs | Fused / Rust |
|---|---:|---:|---:|---:|
| 8 × 8 | 0.613 | 1.450 | 3.569 | 2.365 |
| 32 × 64 | 22.378 | 32.944 | 284.418 | 1.472 |
| 127 × 31 | 214.846 | 266.770 | 2308.393 | 1.242 |
| 256 × 64 | 1512.543 | 1883.766 | 20656.811 | 1.245 |
| 512 × 64 | 6029.527 | 7466.734 | 86521.110 | 1.238 |

[One pinned trial](attention.tsv), nine rotating rounds as above. Rust won
all five. The materialized reference uses checked scalar dot products, so
the speedup over it includes both scheduling and arithmetic-check changes.
Score storage is `8t` bytes versus `8t²` for one materialized matrix:
4 KiB versus 2 MiB at 512 tokens. These sizes exclude inputs, outputs and
allocator overhead; peak memory was not measured. The [frozen trial](attention-frozen.tsv)
kept 50/50 within 2×, with 32 wins and a median ratio of 0.8985.

The [reverse-mode regression run](gradients-frozen.tsv) retained 50/50
within 2×, with 31 wins and a median ratio of 0.912. This measures the
existing vector workloads only. See the [training example](../../ARRAYS.md#training-a-self-attention-layer)
for the gradient checks and loss trajectory.
