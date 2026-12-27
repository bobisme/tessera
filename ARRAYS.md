# Shape-polymorphic arrays

[Matrix multiplication](examples/matmul.tes) has one definition for all
compatible triples of dimensions:

```tessera
multiply(a, b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b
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
project(w, x) : Matrix F32 k n × Matrix F32 m k → Matrix F32 m n ← x @ w

pub main(w, x) : Matrix F32 3 4 × Matrix F32 2 3 → Matrix F32 2 4
  ← x → project(w)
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

pub main(x) : Matrix F64 m n → Vec F64 m ← x → mapRows(mean)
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
kind and precision throughout the program; explicit and grouped gradients
and payload-budgeted execution are not supported for these operations.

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
| `x → swapAxes 0 2` | Exchange two axes. |
| `x → sliceAxis 1 2 5` | Share the input storage, keeping columns 2 through 4 on axis 1. |
| `x → compact` | Copy just the visible elements into independent row-major storage. |
| `x → sumAxis 1` | Sum each cell in increasing index order, removing axis 1. On overflow, report the first failing output cell in row-major order and the zero-based logical input index of its failing add. |
| `sum x` | Sum all elements in logical row-major order. |
| `x → flatten` | Produce a vector in logical row-major order. |
| `x → reshape [_,3]` | Infer the number of triples; reject an incomplete triple. |
| `x + y`, `x - y`, `x × y` | Elementwise arithmetic. Align trailing axes, expanding missing axes and singleton axes. |
| `x²`, `x → sign`, `x → abs` | Elementwise integer operations. |
| `x @ y` | Matrix product on the final two axes. Any leading batch dimensions must match. |
| `einsum[ij,jk→ik](x,y)` | Multiply and sum over `j`. Axis labels specify alignment and output order. |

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
`compact` support CPU execution, inspection, standalone Rust builds and
reverse differentiation of floating-point arrays.

An entry signature or reshape can write a product of dimensions with `*`:

```tessera
unpack(x) : Matrix Int batch*context 2 → Array Int [batch,context,2] ← x → reshape [batch,_,2]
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
zero axis use `reshape [batch,context,2]` with both factors bound. Product
extents still obey the array element limit, even for empty arrays. Typed
helper signatures and helper-local reshape syntax currently use plain
axes; an extent passed into a helper can already be the result of a product.
The grouped CPU interface binds plain axes from leaf shapes, then checks
product extents or infers a single missing factor from an exact quotient.
Other product equations can use that binding; an unresolved product is
rejected as ambiguous. Reshape uses the logical element count when its
input is a slice, with or without `compact`.

## F64 arrays and contractions

[`batched-symbolic.tes`](examples/batched-symbolic.tes) is the shape-polymorphic
version of the two-block F32 training graph. It accepts flat token, label,
and position vectors of length `batch*context`, followed by the 39 parameter
tensors. Supply each vector in sequence-major order, with position IDs
starting at zero for each sequence. The position embedding table has
`context` rows. Each head reshapes its projections to `[batch,context,32]`
before transposing the keys and masking the future; it then packs its
result back into the same flat token order. The returned gradients are for
the sum of all token losses.

```sh
cargo run -q -- plan examples/batched-symbolic.tes
cargo run -q -- build examples/batched-symbolic.tes -o target/batched-symbolic
target/batched-symbolic --dims batch=2,context=3,v=5,d=3,f=7 < input.txt
```

Use the signature's parameter order for `input.txt`. Reuse the same
executable for another batch or context length with a matching input and
position table. With `context`, `v`, `d`, and `f` bound, the executable
can also infer `batch` from the input length. The CPU comparison lives
in `cargo test --test batched_symbolic`; it runs the same source at several
shapes and compares against independent rank-two sequence runs.

The [scores example](examples/scores.tes) takes a batch of queries and keys.
Each query has `d` features. The result contains one dot product for each
query–key pair in the same batch.

```tessera
scores(query, key) : Array F64 [b,q,d] × Array F64 [b,k,d] → Array F64 [b,q,k] ← einsum[bqd,bkd→bqk](query, key)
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
with increasing indices and a zero initial accumulator. With no reduction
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
  ((x + projected) → layerNorm 2) × gain + bias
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
| `x → softmax 1` | Subtract the maximum, exponentiate and normalize along axis 1 |
| `x → layerNorm 2` | Center and divide by `sqrt(population variance + 1e-5)` along axis 2 |

Both normalization operations preserve shape and require a nonempty selected
axis. Layer normalization rescales before squaring to avoid overflow. Apply
gain and bias separately with broadcasting.

[Lean](verification/Attention.lean) proves that composing three fallible
row operations before mapping them over queries preserves the complete
result or failure. It assumes independent rows and leaves floating-point
operations, indexing, diagnostics and generated Rust outside the proof.
Run `mise x lean@4.36.0 -- cargo test --test attention -- --include-ignored`.

## Reverse-mode differentiation

`grad(loss,w)` returns the gradient of a scalar `F64` or `F32` objective
with respect to an entry input of the same precision. Its shape is the
shape of `w`. See the [character model](examples/char-lm.tes)
for F32 embedding, causal attention and cross-entropy examples. In the
[least-squares example](examples/gradient.tes), `x` contains one row per
observation and `w` contains one weight per feature:

```tessera
fit(x,w,y) : Matrix F64 n d × Vec F64 d × Vec F64 n → ⟨loss: F64 ∥ gradient: Vec F64 d ∥ next: Vec F64 d⟩ ←
  error ← einsum[ij,j→i](x,w) - y
  loss ← sum (error²)
  dw ← grad(loss,w)
  ⟨ loss: loss
    gradient: dw
    next: w - 0.05 × dw ⟩
```

```sh
echo '1 0 0 1 0 0 1 2' | cargo run -q -- inspect examples/gradient.tes --dims n=2,d=2
# Last line: ⟨loss: 5, gradient: [-2, -4], next: [0.1, 0.2]⟩
```

`inspect` interleaves forward values with derivatives. For example,
`d%6/d%4` gives the derivative of the scalar in slot 6 with respect to
the array in slot 4. Intermediate gradients print in flat row-major order
alongside their shapes. `plan` shows which targets share one reverse pass.
Name a loss once to share it across calls. Repeating the source expression
can create distinct graph slots.

The [reverse pass](src/composite/arrays/reverse.rs) starts with seed 1,
visits dependent operations in reverse graph order, sums contributions from
shared inputs and releases intermediate gradients after their last use.
The forward slots remain available during differentiation. Broadcast axes
accumulate into the original shape, repeated `einsum` labels scatter onto
diagonals and attention recomputes one probability row at a time. An input
independent of the objective has a zero gradient.

These are first-order derivatives of the mathematical operations evaluated
with `f64` arithmetic. Rounding and implementation details such as the
softmax shift are outside the differentiated function. Non-finite gradients
fail. On a differentiated path `abs`, `sign` and `sqrt` reject zero even
when the incoming gradient is zero. Higher derivatives, gradients with
respect to intermediate expressions and vector objectives are unsupported.

### Training a self-attention layer

The [stacked decoder with helpers](examples/stacked-functions.tes) keeps
the same 41 inputs and 39 gradients as the [inline fixture](examples/stacked.tes).
It defines the causal head and feed-forward update once, then calls the
same four-head block with two distinct sets of weights. Compare them with
`tessera plan examples/stacked-functions.tes`: both expand to 203 operation
slots (plus slot `%0`, the first input). The composed plan adds call-site
information. When a head receives the same ordered argument slots twice,
the CPU can reuse its forward values; reverse contributions still follow
both uses and a tied weight receives their sum.

[attention-step.tes](examples/attention-step.tes) takes the seven layer
inputs plus a target tensor. It returns the pre-update sum of squared
errors and six parameter arrays after a simultaneous gradient descent
update with learning rate 0.001. There is no implicit mutation.

```sh
cargo run -q -- plan examples/attention-step.tes
cargo run -q -- build examples/attention-step.tes -o target/attention-step
cargo run -q --example train_attention
```

The [Rust loop](examples/train_attention.rs) uses `Program::real_outputs`
to read field names, shapes and flat values in declaration order. It
reuses the same batch of three tokens, two heads and 72 trainable parameters:

| Updates | Squared-error loss |
|---:|---:|
| 0 | 9.935842336 |
| 1 | 9.786581004 |
| 10 | 8.551152111 |
| 100 | 2.570658311 |

This checks training on a fixed example. It gives no estimate of generalization.
The CLI `build --train` flag still refers to the separate integer compiler
specialization experiment.

[Gradient tests](tests/gradients.rs) compare centered finite differences
for all 72 parameters and for individual tensor operations. [Lean](verification/Gradients.lean)
checks exact pairing identities for multiplication, shared inputs,
broadcasting and composition. The floating-point derivatives, attention
implementation and generated code remain outside those proofs.

```sh
mise x lean@4.36.0 -- cargo test --test gradients -- --include-ignored
```

### More examples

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

## Grouped AdamW from Rust

Bind a source entry with `Program::group_inputs` and an `InputGroup`
schema that maps each named entry input to one record leaf. For distinct
entry arguments that represent one logical weight, use
`Program::group_inputs_with_ties` and pass a `ParameterTie` containing
their record paths. Every member must have the same shape and bitwise
logical values, including the sign of zero. Separate parameters can
start with identical values or share an immutable `ArrayView` owner
without becoming tied.

```rust
use tessera::composite::AdamWOptions;

let request = group.gradients("result", &[&["weights"]])?;
let mut optimizer = request.adamw_f32(initial, AdamWOptions::<f32>::default())?;
let loss_before_update = optimizer.step(batch)?;
let checkpoint = optimizer.checkpoint();
optimizer.restore(&checkpoint)?;
```

The initial record contains all inputs. Each `step` takes only the
unselected leaves, retaining their nesting and omitting empty branches;
pass `ArrayRecord::Record(vec![])` when there are no batch leaves. A tie
contributes one gradient, weight and pair of moments at the earliest
schema path, even if the request names a later member. The order is
available in `request.optimizer_slots()`. Use `adamw_real` for `F64`
(`f64`) programs or `adamw_f32_views` / `adamw_real_views` to initialize
from checked owning views supplied in entry argument order. The gradient
request also accepts views in that order via `run_f32_views` or
`run_real_views`. `apply_gradients` takes a gradient record in the same
pruned layout returned by the request.

`step` and `apply_gradients` commit weights, moments and step together.
A checked failure leaves their previous values intact. A weight view
cloned before the update retains its immutable payload. Use Serde to save
the versioned checkpoint; restore requires the same checked program,
group layout, ties, gradient selection, precision, hyperparameters and
selected weight shapes. The checkpoint does not contain the batch or
other caller state.
