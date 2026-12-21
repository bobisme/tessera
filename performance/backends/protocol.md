# Native backend trial (bn-iho)

Freeze these programs before timing: `tests/fixtures/backends/sum-int.tes`,
`performance/backends/squares.tes`, `tests/fixtures/backends/f64.tes`, and
`examples/field-count.tes`. Specialize the last to printable ASCII with a
comma separator. Restrict floats to finite, exactly representable integer
inputs and exact intermediate results in the trial. Use independent Python
answers, Tessera interpreter and stock builds for differential checks.

Compare three emitters on the same pre-lowered loop, System V ABI, prebuilt
driver and system link. Include a separate stock `tessera build` control for
the real frontend, generated runtime and linker. Warm tools and filesystem;
use fresh output files. Rotate order on one pinned CPU. Collect five samples
per build and input. Record elapsed time, peak RSS and stripped file sizes.
Time repeated kernel calls on resident inputs separately from process launch
and input parsing. Include small and large numeric arrays, short and long
records, overflow, empty and boundary cases. Keep failed checks visible.
Avoid attributing stock vs prototype differences solely to LLVM.
