# Filling missing readings with two scans

Suppose a reading can increase by zero, one or two at each step. An underscore marks an unknown value.

```sh
cargo run -q --example fill_readings -- 10 _ _ 16
cargo run -q --example fill_readings -- 10 _ _ 14
cargo run -q --example fill_readings -- 10 _ _ 17
```

The first sequence must be `[10, 12, 14, 16]`. The second admits both `[10, 10, 12, 14]` and `[10, 12, 14, 14]`. The third requires a rise of seven in three steps, which is impossible.

The [example](../../examples/fill_readings.rs) calls `tessera::bounds::scan(windows, steps)`. Each window gives the inclusive range for one output, each step the inclusive range for the difference from its predecessor. Limits can vary at every position. The empty sequence has one solution.

## How Tessera recognizes a scan

For general [relative constraints](README.md), use `BoundsPlan::compile(inputs, outputs, rules)` and inspect `strategy()`. Only output-to-output relations connect unknowns. The planner intersects parallel edges, reverses bounds when needed, and visits children before parents. It preserves the original output numbering. Input values supply local bounds or checks. Paths use `Scan`, [branching forests](tree.md) use `Tree`, and a cycle selects the existing dense `BoundsProgram` for the entire problem.

For paths the planner and evaluator each take linear time and space in the number of outputs and rules. The standalone `scan` skips graph construction. Neither requires the dense matrix. The planner rechecks returned arrays against the original constraints. An ambiguous answer includes the first output with the widest range. The two extremes are valid complete solutions; arbitrary combinations may break a step constraint.

## Why two passes suffice

With current range `[a,b]` and step `[s,t]`, intersect the next window with `[a+s,b+t]`. An empty range or reversed step rules out every completion. On the return pass, a next range `[c,d]` restricts its predecessor to `[c−t,d−s]`. Intersect that with the saved forward range. At the end, reading all lower endpoints together, or all upper endpoints together, gives a feasible sequence.

```sh
mise x lean@4.36.0 -- lean -DwarningAsError=true verification/BoundsScan.lean
```

The [Lean proof](../../verification/BoundsScan.lean) covers feasibility and both extreme sequences for every nonempty chain of integer intervals. It applies independently to each path. Rust handles the empty case, graph recognition, interval conversion and widened arithmetic; those implementation steps are outside the proof. [Tests](../../tests/bounds_scan.rs) compare both entry points with dense closure and include reversed edges, disconnected paths, contradictory bounds, integer limits and a long chain.
