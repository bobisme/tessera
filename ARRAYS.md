# Shape-polymorphic arrays

[Matrix multiplication](examples/matmul.tes) has one definition for all
compatible triples of dimensions:

```tessera
multiply(a: Matrix Int m k, b: Matrix Int k n) → Matrix Int m n ← a @ b
```

`k` occurs in both operands, so it has the same value in both. The compiler
checks that the result has axes `m` and `n`. Bind dimensions when calling
the program. Supply the elements of `a` followed by the elements of `b`,
both in row-major order. The last axis varies fastest.

```sh
cargo run -q -- type examples/matmul.tes
cargo run -q -- plan examples/matmul.tes
seq 1 12 | cargo run -q -- inspect examples/matmul.tes --dims m=2,k=3,n=2
# %0 : Int[2, 3] = [[1, 2, 3], [4, 5, 6]]
# %1 : Int[3, 2] = [[7, 8], [9, 10], [11, 12]]
# %2 : Int[2, 2] = [[58, 64], [139, 154]]
# ⟨result: [[58, 64], [139, 154]]⟩
```

Build once, then run the same binary with different shapes:

```sh
cargo run -q -- build examples/matmul.tes -o target/multiply
seq 1 12 | target/multiply --dims m=2,n=2
# ⟨result: [[58, 64], [139, 154]]⟩
seq 1 5 | target/multiply --dims m=1,k=1,n=4
# ⟨result: [[2, 3, 4, 5]]⟩
```

Use a fresh output path. In the first call `2k + 2k = 12`, so `k = 3`.
Tessera solves for one missing symbol when the total element count gives
a unique linear solution. Supply all other dimensions explicitly, including
repeated factors such as `n` in `Matrix Int n n`. Each invocation validates
the count, input ranges and dimension names. For file input use
`tessera run PROGRAM.tes INPUT --dims m=2,n=2`.

## Typed array helper calls

```tessera
project(w: Matrix F32 k n, x: Matrix F32 m k) → Matrix F32 m n ← x @ w

pub main(w: Matrix F32 3 4, x: Matrix F32 2 3) → Matrix F32 2 4
  ← x → project(w, _)
```

`project(w, x)` evaluates `w` then `x`. The pipeline spelling evaluates
`x` first, then `w`, and still passes `x` as the final argument. Use the
same forms with a resolved import, for example `use projection as p` and
`x → p.project(w)`. Each argument is evaluated once per occurrence, and
`project(w, w)` passes the same bound value twice. The standalone
signature-first syntax also accepts helper signatures after the entry
signature and before the first body.

Each call infers a fresh set of dimensions from its argument shapes.
Repeated names within that signature must agree. Wrong ranks, element
kinds, incompatible fixed extents, and equalities between distinct rigid
caller dimensions are rejected during elaboration. A fixed or repeated
axis that can be checked from runtime shapes leaves a guard in the CPU
interpreter and generated Rust. Tessera's source diagnostics identify the
declaration, call and contributing argument ranges. Each `_` in a result
accepts its own inferred extent. A helper can use its own input dimensions in
`reshape`; `--dims` supplies entry axes only.

`type` and `plan` show inferred dimensions and remaining guards.
`plan` also shows the resolved helper, ordered argument and result slots,
invocation location, enclosing call, and any CPU forward reuse. Two
eligible calls to the same definition with the same ordered slots and
inferred shapes reuse the earlier forward values. Aliases of an import
refer to the same definition; functions from different modules stay
distinct. Arguments still evaluate in source order, and unused strict
bindings can still fail. `inspect` runs each expansion as a reference.
The CPU reverse pass retains separate contributions in the original
order, including when a parameter appears in more than one argument.

`exports --expanded` also shows dimensions and guards for public definitions. See
[helper specialization and limits](TYPES.md#typed-array-helpers) for the
supported call boundary.

### Map elements or rows explicitly

A helper receives its entire argument. An unannotated `square(x) ← x²`
works on an array because `²` is elementwise. An annotated
`square(x) : Int → Int` requires `map(square, xs)` for an integer vector.
In the same way, `std.stats.mean` takes a vector and refuses a matrix; use
`mapRows` for a separate mean of each matrix row:

```tessera
use std.stats (mean)

pub main(x: Matrix F64 m n) → Vec F64 m ← x → mapRows(mean)
```

```sh
echo '1 2 3 4 5 6' | tessera run tests/fixtures/array-helpers/rank-map.tes --dims m=2,n=3
# ⟨result: [2, 5]⟩
```

`map(f, xs)` passes one scalar at a time; `mapRows(f, x)` passes one
logical row at a time, including for sliced or transposed views. Both call a
statically resolved unary function in increasing index order and stack
its numeric results along a new leading axis. A lexical lambda can
capture immutable values; a partial call can bind all but one argument.
The CPU compiler can reuse callback code while passing the current row
and captures on every invocation. With zero elements or rows no callback
runs; result axes must then be inferable from fixed extents, entry dimensions,
or values whose shapes are already known. A matrix with rows of width zero still
passes each empty row to the callback.

The ranked `map` stacks numeric results from a pure callback. The
interpreter's sequential `map` accepts sequences and vectors, returns a `Seq`,
and preserves callback effects. Where a signature declares a `Vec`, that `Seq` fits if
the compiler knows that it has the declared length, as in
`relu(xs: Vec F64 n) → Vec F64 n ← map(x ↦ if x > 0.0 then x else 0.0, xs)`. `map` and
`sort` keep a length; `filter` does not. `tessera primitives map` lists both
overloads; `plan --primitives` shows which one the program uses.

Mapping is supported by `run`, `inspect`, and generated CPU executables
from `build`. `inspect` shows the stacked value; `type` and `plan` show
the callback graph. CPU path recording measures the map once at its
result slot, including its callbacks, and records an empty path when no
callback runs. Mapping currently requires a single numeric element
kind and precision throughout the program; payload-budgeted
execution is not supported for these operations.

## Operations

The signature determines rank at compile time. `Array Int [b,m,n]` has three
axes, `Matrix Int m n` abbreviates rank two, and `Vec Int n` has one axis.
Inputs can also use `Int[lo..hi]`, such as `Int[0..255]`, and produce `Int` results.
The operations below do not take `U8` yet.
Use `F64` throughout a signature for finite double-precision arrays.
`F32` selects single precision for a smaller set of
operations, and rounds each arithmetic operation to it. Decimal literals are read
as `F64` and then converted, and inputs are read directly at that precision.
Use `_` for any extent in an output annotation. All axes are zero-based.

| Expression | Effect |
| --- | --- |
| `x → transpose` | Swap the final two axes. Leading batch axes stay in place. |
| `x → swapAxes(0, 2)` | Exchange two axes. |
| `x → sliceAxis(1, 2, 5)` | Share the input storage, keeping columns 2 through 4 on axis 1. |
| `x → compact` | Copy just the visible elements into independent row-major storage. |
| `x → sumAxis(1)` | Sum along axis 1 and remove it. A sum of whole numbers fails only if the result does not fit in 64 bits, whatever the steps before it. The message names the first such result in row-major order, from 0: `axis sum overflow in result 0`, or `in result [1, 2]` with an index for each axis. F64 and F32 add in increasing index order, and the message names the logical index of the first item whose sum is not finite. |
| `sum x` | Sum all elements in logical row-major order. |
| `x → flatten` | Produce a vector in logical row-major order. |
| `x → reshape([_,3])` | Infer the number of triples; reject an incomplete triple. |
| `x + y`, `x - y`, `x × y` | Elementwise arithmetic. Align trailing axes, expanding missing axes and singleton axes. |
| `x²`, `x → sign`, `x → abs` | Elementwise integer operations. |
| `x @ y` | Matrix product on the final two axes. Any leading batch dimensions must match. |
| `einsum[ij,jk→ik](x,y)` | Multiply and sum over `j`. Axis labels specify alignment and output order. |

Every function can use `@`, `transpose`, `swapAxes`, `sumAxis`, `einsum`, `softmax`,
`layerNorm`, `exp`, `sqrt`, `reshape`, `flatten`, `sliceAxis` and `compact`, also one with texts,
records, effects or tasks, in `run` and in native builds:

```tessera
layer(x: Matrix F64 m n, w: Matrix F64 n k, name: String) → String ← f"{name}: {x @ w → softmax(1)}"
```

Their operands are arrays, not a `Seq (Seq F64)`; `stack` turns one into an array.
`build --backend rust` refuses these operations beside text and records, by name. There,
`reshape` takes numbers and `_`; for a length by its name, as in `reshape([n, m])`, give it a
function of arrays only.

The numbers of a stage can stand in brackets: `x → sumAxis(0)`, `x → swapAxes(0, 2)`,
`x → sliceAxis(1, 2, 5)`, `x → reshape([_, 3])`, `xs → windowSum(3)`.

`@` shares multiplication precedence. Use parentheses around pipeline
operands. For elementwise arithmetic, aligned extents must be equal or
one must be one. In particular, `[0,3] + [1,3]` has shape `[0,3]`.
CPU execution checks unresolved axis pairs at runtime. `type`, `plan`,
and `exports --expanded` expose the check; where neither extent is known
statically, the result describes that axis as `broadcast(a,b)`. Use `_`
for such an axis in a result annotation. A runtime singleton does not
equate dimension names or justify statically expanding the axis.
Matrix product requires exact equality of corresponding batch axes and
of the inner axis; matching total batch size alone is insufficient.
Reshape preserves element count and can infer a single `_` by exact
division. Empty axes are legal:
their sums are zero, and empty arrays print as `[]`. `inspect` preserves
the dimensions when the printed values alone are ambiguous.

`sliceAxis` takes a zero-based axis and a half-open range of literal
indices. The start may equal the end, and both must be within the extent
or at its endpoint. An empty slice keeps its rank. Both `sliceAxis` and
`compact` work in `run`, in `inspect` and in builds.

An entry signature or reshape can write a product of dimensions with `*`:

```tessera
unpack(x: Matrix Int batch*context 2) → Array Int [batch,context,2] ← x → reshape([batch,_,2])
```

`--dims batch=3` lets input length infer `context` if the count is exactly
divisible by six. With both factors omitted, or with one omitted in a
zero product, supply more dimensions explicitly. Repeated missing factors
such as `n*n` also require a binding; the solver only handles one linear
unknown in the total input length. Explicit bindings must match the count.

The reshape above can infer `context` by canceling `batch` and `2`.
`plan` shows the inferred equality and the runtime nonzero-divisor guard.
If cancellation cannot determine the extent, a checked exact-division
guard remains. A zero numerator divided by a positive extent gives zero;
a zero divisor never infers an extent. For an empty input with an explicit
zero axis use `reshape([batch,context,2])` with both factors bound. Product
extents still obey the array element limit, even for empty arrays. Typed
helper signatures and helper-local reshape syntax currently use plain
axes; an extent passed into a helper can already be the result of a product.
A native build binds plain axes from the shapes of its inputs, then checks
product extents or infers a single missing factor from an exact quotient.
Other product equations can use that binding; an unresolved product is
rejected as ambiguous. Reshape uses the logical element count when its
input is a slice, with or without `compact`.

## F64 arrays and contractions

[`batched-symbolic.tes`](tests/fixtures/attention/batched-symbolic.tes) is a two-block
decoder in F32 whose batch and context can have any length. Its input has
`batch*context` rows, one sequence after the other, and is followed by the weights.
Each head reshapes its projections to `[batch,context,32]` before it transposes the
keys and masks the future, and then packs its result back into rows. With `context`,
`v`, `d` and `f` bound, a built program finds `batch` from the length of the input.
`cargo test --test batched_symbolic` compares the batches with the same sequences one
at a time.

The [scores example](examples/scores.tes) takes a batch of queries and keys.
Each query has `d` features. The result contains one dot product for each
query–key pair in the same batch.

```tessera
scores(query: Array F64 [b,q,d], key: Array F64 [b,k,d]) → Array F64 [b,q,k] ← einsum[bqd,bkd→bqk](query, key)
```

```sh
echo '1 2 3 4 5 6 7 8' | cargo run -q -- run examples/scores.tes --dims b=1,q=2,k=2
# ⟨result: [[[17, 23], [39, 53]]]⟩
echo '1.5 3 4 -0.25' | cargo run -q -- run examples/trace.tes --dims n=2
# ⟨result: 1.25⟩
```

`einsum` accepts one or two array expressions. Each ASCII letter names one
axis locally, independent of the dimension names in the signature. Matching
letters must have equal extents. The output lists distinct input labels in
the desired order. Omit a label to sum over it. An empty output gives a
scalar. Both integer and real arrays support these forms:

| Expression | Calculation |
|---|---|
| `einsum[ii→i](a)` | Diagonal |
| `einsum[ii→](a)` | Trace |
| `einsum[i,j→ij](a,b)` | Outer product |
| `einsum[ijk,kjl→li](a,b)` | Sum products over `j`, then `k` as the inner loop |
| `einsum[ik,kj→ij](a,b)` | Matrix multiplication, lowered to the same kernel as `@` |

Reduction axes run in first-appearance order from outermost to innermost,
with increasing indices and a zero initial accumulator. A sum of whole numbers
from one operand fails only if the result does not fit. With no reduction
the term is returned directly, preserving signed zero. Empty sums give zero.
F64 arithmetic uses `f64` with separate multiplication and addition, without
reassociation. Non-finite inputs and arithmetic results fail. Dense matrix
products can check for non-finite values after accumulation because further
additions cannot restore a finite result. Underflow follows IEEE rounding.

Use `Program::run_real`, `reference_real` or `inspect_real` with `&[f64]`
and the dimension string. Generated real kernels take `&[f64]` too.
`build --train` currently requires integer inputs.

[Lean](verification/Tensors.lean) checks the row schedule for an arbitrary
ordered update, diagonal stride arithmetic and a conditional theorem for
persistent failures. The floating-point premise and Rust code are outside
the proof. Run `mise x lean@4.36.0 -- cargo test --test tensors -- --include-ignored`
for differential tests, standalone builds and a reversed-order mutation.

## Transformer attention

The [multi-head self-attention example](examples/self-attention.tes) uses
seven inputs: activations, four projection tensors, gain and bias. It
computes a forward pass with a residual connection and post-layer normalization.

```tessera
block(x,wq,wk,wv,wo,gain,bias) ←
  q ← einsum[btm,mhd→bhtd](x,wq)
  k ← einsum[btm,mhd→bhtd](x,wk)
  v ← einsum[btm,mhd→bhtd](x,wv)
  heads ← attention(q,k,v)
  projected ← einsum[bhtd,hdm→btm](heads,wo)
  ((x + projected) → layerNorm(2)) × gain + bias
```

The signature in the example binds batch `b`, token count `t`, model width
`m`, head count `h` and head depth `d`. Input data follows parameter order.
The following two-head example uses zero query and key weights for uniform
attention, identity value and output projections, gain `[2,3]` and bias `[4,5]`.

```sh
cargo run -q -- plan examples/self-attention.tes
echo '1 2 3 4 0 0 0 0 0 0 0 0 1 0 0 1 1 0 0 1 2 3 4 5' |
  cargo run -q -- inspect examples/self-attention.tes --dims b=1,t=2,m=2,h=2,d=1
```

`attention(q,k,v)` accepts F64 arrays with matching leading axes and final
dimensions `[queries,depth]`, `[keys,depth]`, `[keys,width]`. The result
ends in `[queries,width]`. Depth and key count must be positive. Each query
computes dot products with the keys, divides by `√depth`, applies softmax
over keys and takes the weighted sum of values. The reference materializes
the matrices. The fused path reuses one score row and preserves the order
of each sum. Both enforce the array size limit on the logical score matrix.
The operation is unmasked and has no dropout. Projection weights are supplied
by the caller. See also the [standalone attention example](examples/attention.tes).

F64 arrays support finite scalar literals, including `-0.5` and `1e-5`,
with broadcast `+`, `-`, `×` and `/`. Division by zero, negative square
roots and non-finite results fail.

| Pipeline | Meaning |
|---|---|
| `x → exp` | Elementwise natural exponential |
| `x → sqrt` | Elementwise square root |
| `x → softmax(1)` | Subtract the maximum, exponentiate and normalize along axis 1 |
| `x → layerNorm(2)` | Center and divide by `sqrt(population variance + 1e-5)` along axis 2 |

Both normalization operations preserve shape and require a nonempty selected
axis. Layer normalization rescales before squaring to avoid overflow. Apply
gain and bias separately with broadcasting.

[Lean](verification/Attention.lean) proves that composing three fallible
row operations before mapping them over queries preserves the complete
result or failure. It assumes independent rows and leaves floating-point
operations, indexing, diagnostics and generated Rust outside the proof.
Run `mise x lean@4.36.0 -- cargo test --test attention -- --include-ignored`.

## More examples

- [Gram matrix](examples/gram.tes): `(x → transpose) @ x` computes all
  column dot products. The [batched form](examples/batches.tes) computes
  one Gram matrix per batch.
- [Row bias](examples/row-bias.tes): add a length-`cols` vector to each
  row of a matrix without constructing a replicated matrix.
- [RGB channels](examples/channels.tes): reduce different axes of the
  same image. With a fixed width of two, twelve byte values imply two rows.

```sh
seq 1 12 | cargo run -q -- run examples/channels.tes --dims w=2
# ⟨totals: [22, 26, 30], brightness: [[6, 15], [24, 33]]⟩
```

## Execution and verification

`Program::run_dims`, `reference_dims` and `inspect_dims` accept an i64
slice and a dimension string such as `"m=2,n=2"`. `plan --rust` emits a
standalone `kernel_dims` with the same inputs. Ordinary `run` and `kernel`
work when no explicit bindings are needed.

The [planner](src/composite/arrays.rs) checks the graph's shapes, then
emits Rust calls for each operation. The [runtime](src/composite/arrays/runtime.rs)
uses shared storage with per-axis strides. Swaps are views; reshape copies
when the logical order differs from the stored order. Reference execution
materializes swaps and checks each dot product one term at a time.

The faster integer matrix paths require `k × maxAbs(a) × maxAbs(b) ≤ Int.max`.
This covers products and every partial sum. If the bound fails, execution
replays checked arithmetic, which can still succeed. On AVX-512F, contiguous
matrices with signed 32-bit magnitudes and complete 4×16 output tiles can
use full-width products in 64-bit lanes. Other layouts use row updates
or checked dot products. See [measurements](performance/arrays/README.md).

[Lean](verification/Arrays.lean) checks the transposed offset and its
bounds, transpose involution, agreement of row updates and dot products
over mathematical integers, and a sum bound for bounded terms. The Rust
implementation, dimension solver and SIMD instructions remain outside
these proofs. Run the [tests](tests/arrays.rs) including a rejected
mutation with `mise x lean@4.36.0 -- cargo test --test arrays -- --include-ignored`.

This experimental fragment accepts one to 64 arrays of the same numeric kind, up to eight
axes and 16,777,216 elements per array (zero extents count as one for the
allocation limit). The operation table above defines the supported subset.
Contractions limit the product of reduced extents to 16,777,216 terms per
output. Mixed integer/real operations, general shape equations, arbitrary-rank polymorphism, graph
certification and training on explicitly bound dimensions remain open.

## Payload budgets in the CPU interpreter

For a checked forward array graph, pass a `tessera::memory::Budget` to
`Program::run_f32_budgeted`, `run_real_budgeted` or `run_int_budgeted`.
`budget.report()` gives live and peak bytes even after a failed run. Input
copies and retained scalar or array results count. Borrowed caller slices,
metadata, text formatting and allocator overhead are outside this payload
limit. The interpreter retains slots until the call returns. A transpose
or slice shares its owner; flattening a noncontiguous transpose requires
a copy. `compact` copies even a contiguous slice, and charges only its
logical payload. It does not release the original while another slot
retains it.

The budgeted entry points support input, literal, elementwise, reshape,
transpose, slice, compact, flatten, length and sum operations. They reject other kernels
before execution. Typed helpers using these operations retain their shape
checks, including checks at return, and resolve call-local reshape axes
from the actual argument shapes. Ordinary calls and generated code have no
per-run byte budget. A quota refusal reports `resource_limit` with byte
counts; a host allocator refusal reports `host_abort`.

External providers can charge device, workspace, staging and reserved
payloads with `Budget::acquire`. Clone a lease for a view or pending use,
and release it on completion. Commit an existing reservation to its final
domain without double counting. Device accounting requires provider
participation. No device library is needed for the CPU checks.

## Owning CPU views from Rust

`tessera::array_view::ArrayView<T>` owns a share of immutable host storage.
`from_vec` accepts dense data; `from_owner` validates extents, nonnegative
element strides and an element offset against an owned `Arc<Vec<T>>`.
Overlapping and zero strides are valid for reads. An empty view
dereferences nothing and can start at the end of the allocation.
Use `get` or `iter` in logical row-major order, or `as_slice` for a
contiguous view. `backing` exposes the complete initialized payload for
adapters that need to pass layout metadata; the borrow remains valid
only while its owner is retained. `validate_layout` checks element
bounds against a supplied backing length without reading any memory.

`Program::{int,f32,real}_output_views` returns named, owning views for
flat results in declaration order. They can outlive the input or program.
Clone a view into an escaping capture, inspection snapshot or pending
host read to retain its owner until that use finishes. Use `compact`
to retain only a small slice's data, then drop the remaining views into
the original allocation. This API does not import raw foreign pointers
or provide a device buffer or C handle.
