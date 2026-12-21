# Shared SSA trial

Use one optimized prototype compiler with the production frontend, a shared
prebuilt driver and the same system linker. Compare Cranelift speed mode
and clang -O3 with native CPU settings. Include production Rust compilation
as a separate baseline with the stock runtime and runtime dimension binding.
Specialize the trial at build time. Use the same concrete inputs throughout.

Time five builds per path with fresh destinations after one warmup. Rotate
order. Measure five process invocations (stdin to exit) and five warm kernel
samples for the two new paths. Each warm sample repeats for at least 30 ms.
Use one pinned logical CPU. Include checked sum, integer and F64 energy,
fused arithmetic, dot, matrix multiplication, positive filtering, a helper
with a lazy branch and Unicode scalar counting. Check values and failure
categories against the interpreter, plus targeted priority, boundary, and
unsupported cases. Report failures. Do not infer general backend rankings
from unmatched runtime implementations or from these nine workloads.
