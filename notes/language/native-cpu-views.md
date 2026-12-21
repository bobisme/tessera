# Native array view slice

Native SSA array launchers support `flatten` as a read-only, row-major view
of an admitted canonical input or materialized intermediate. It changes the
logical shape to one dimension without copying or releasing the root. Multiple
slots can retain the same root with different shapes. Guards and kernel
arguments use the slot's shape and logical range; the root remains live through
result rendering. Reshape supports fixed, inferred, direct symbolic and bounded
product dimensions when each dynamic factor has an already-admitted shape
witness. Scalar/buffer reshapes are not admitted.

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

The first native reverse slice accepts a single F32 or Real input, a scalar
loss `sum(x * x)`, and one gradient result with respect to that input. A
single shared flatten view between the input and square is also supported.
The generated reverse kernel accumulates both multiplication edges in order
into the same target, including the reference's signed-zero behavior. The
complete forward graph runs before the reverse kernel; its input and scalar
loss remain live and the launcher refuses reuse for the entire plan. Each
generated reverse kernel is checked in an isolated SSA module against a
read-loan/private-write storage contract before admission. That check does
not certify the whole launcher's lifetime or allocation policy.

Noncanonical raw input strides, directly retained noncontiguous views,
scalar/buffer reshape, shape expressions without prior direct witnesses, other
reverse rules, multiple gradient results and general retained tapes remain
unsupported. These reject before native entry; the production Rust backend
remains the reference. `bn-388n` tracks broader view layouts; `bn-2qto` tracks
reverse passes and tape-aware ownership.
