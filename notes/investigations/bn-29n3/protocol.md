# Protocol, frozen before the implementation

Question: can ordinary quadratic folds run on sorted prefix sums in the
interpreter with identical results and failures?

Workloads are the entries of examples/pair-loops.tes. `quadratic` compares
y*y with x and is outside the supported form, so it must run unchanged.

* Inputs: 2, 8, 16, 64, 512 and 4096 values from -10000..10000.
* Real data: gaps between the 4,096 most recent event timestamps in
  .bones at 0541a5cb (microseconds), which stresses the overflow bound.
* Fallback: values near the Int limits, where the source loop fails.
* Paths: disabled optimization, optimized, direct Rust loop, Rust with
  sorted prefix sums. Execution is timed with JSON input and rendering.

Correctness: random fold bodies from a generator, on ordinary and extreme
integers, comparing the complete result or failure with reference execution.

Stop or revise if any result or failure differs, or if inputs of 8 or fewer
values, `quadratic`, or the overflow fallback slow down by more than 5% in
repeated runs.
