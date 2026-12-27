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

## Kernels with several buffers

`einsum`, `softmax`, `layerNorm`, `attention` and `causalSoftmax` run as kernels whose
buffers and extents the launcher reads from metadata. Values, signed zeros, the first
failure and its source span match the interpreter. The storage contract of a kernel
comes from what its arguments are: an operand is a read loan, a result or a scratch
buffer an exclusive private write. The storage verifier checks every kernel against its
contract before the build is admitted. It rejects a store into a loan, an access without a
bounds check, and a call that passes one buffer as both. Fusion counts every operand of
such a kernel as a use, and the launcher decoder rejects a kernel that reads a later slot
or one hidden by a fused region.

Noncanonical raw input strides, directly retained noncontiguous views,
and scalar/buffer reshape
remain unsupported. These reject before native entry; the production Rust
backend remains the reference. `bn-388n` tracks broader view layouts.
