# Native array view slice

Native SSA array launchers support `flatten` as a read-only, row-major view
of an admitted canonical input or materialized intermediate. It changes the
logical shape to one dimension without copying or releasing the root. Multiple
slots can retain the same root with different shapes. Guards and kernel
arguments use the slot's shape and logical range; the root remains live through
result rendering. Reshape supports fixed, inferred, direct symbolic and bounded
product dimensions. A dynamic factor comes from an already-admitted shape, or
from the dimensions that the entry bound if no shape has it as an axis: `b` in
`Vec F32 b*c`. Every reshape still compares the element counts at run time.
Scalar/buffer reshapes are not admitted.

The launcher still admits only canonical native inputs and materializes
transpose/swap outputs. Existing SSA kernels receive initialized, contiguous
read-only operands and disjoint writable staging. A slice on any axis retains
its owner when the selected logical range is contiguous. Noncontiguous slices
are materialized in row-major order to satisfy the existing contiguous kernel
ABI; unlike the stock view, that materialization can fail at allocation. Empty
slices share their owner without staging.

Integer vector `take k` is a leading-prefix view of the same owner; it
never copies. Before any later stage runs, it checks that the source has at
least `k` elements. A shorter source fails with the interpreter's bounds
message, authored span, `(from %n)` source slot and element counts. The
count is a static nonnegative integer up to `usize::MAX`; the parser rejects
negative or unrepresentable counts, and the checker rejects statically
impossible takes. Unselected helpers that use unsupported operations are not
lowered or linked. Reaching one from `main` still refuses the build.

Flatten, reshape, slice and take all refuse
the opt-in reuse planner for the whole plan, even after a view's last use.
Fusion treats each view as a barrier and accounts for source and shape witnesses.

## Reverse passes

`grad` lowers the interpreter's own reverse plan. The first `grad` of a loss
runs one generated driver. The driver seeds the loss with 1 and calls one
kernel per step that has an adjoint, in descending slot order. Every other
`grad` of that loss publishes another result of the same driver. A program
can differentiate several losses and several inputs, and use the gradients in
later stages.

These operations have a native reverse rule, for F32 and Real unless noted:

- `+`, `-`, `*` and `/`, with broadcasting
- `sum`, `sumAxis`, `abs`, `sqrt`, `einsum`, and matrix product
- `flatten`, `reshape`, `compact`, `transpose`, `swapAxes` and `sliceAxis`
- `softmax` and `layerNorm`; `exp` and `attention`, for Real
- `causalSoftmax` and `crossEntropy`, for F32

Values, signed zeros, the first failure and its source span match the
interpreter. Each adjoint starts at +0 and takes one checked addition per
contribution, in the interpreter's order. Tied operands share one adjoint
buffer. No contribution is fused or reassociated.

The tape is the set of forward values that the rules read. A rule that only
moves or adds adjoints retains no value, and a product retains only the
operand it needs. The launcher keeps every forward buffer until the result is
printed, so the tape needs no copies. Three checks protect it:

- Each kernel's storage contract comes from what its arguments are: a
  retained value or incoming adjoint is a read loan; an outgoing adjoint or
  scratch buffer is an exclusive private write. The storage verifier checks
  the driver and every kernel it calls against these contracts before the
  build is admitted. It rejects a store into a loan, an access without a
  bounds check, and a call that passes one buffer as both.
- Fusion counts every retained value, and every shape the reverse pass
  reads, as a use at the `grad` step. The launcher decoder independently
  rejects a pass that reads a later slot or one hidden by a fused region.
- The reuse planner refuses the whole program.

The pull of `embedding` adds rows in token order, so repeated tokens round as
in the interpreter. Programs that use `sign` are refused, before anything is written,
with or without `grad`, because the forward operation has no native lowering.

Noncanonical raw input strides, directly retained noncontiguous views,
and scalar/buffer reshape
remain unsupported. These reject before native entry; the production Rust
backend remains the reference. `bn-388n` tracks broader view layouts.
