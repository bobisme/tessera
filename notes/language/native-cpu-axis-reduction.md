# Native ordered axis reduction

The native ranked-array launcher supports `sumAxis` on canonical dense inputs
of rank two through eight, for Int, F32 and Real. Transpose and noncontiguous
slices are materialized before the reduction. A fresh output buffer is
initialized even when the reduced axis is empty.

The verified SSA kernel visits result cells in row-major order, then visits
the reduced axis in increasing order. Checked arithmetic reports the
corresponding logical index in the input to `sumAxis`, not the result-cell
index or an earlier failure from an interleaved traversal. Previous stages
and their guards retain schedule priority.

The operation is a fusion boundary and refuses the opt-in reuse planner for
the whole schedule. Rank-one-to-scalar axis reductions, noncanonical external
strides, and execution profiles not admitted by the native launcher remain
unsupported. This is not a general effect or flat-launcher extension.
