# Model Checking and DST

## Direction

Unify model checking and deterministic simulation around a common
execution model. Treat simulation as exploration of a branching
execution space.

- Seeded simulation samples paths.
- Replay reproduces a specific path.
- Model checking systematically explores paths.
- Shrinking minimizes failing paths.

Reuse the existing machine verification, effect tracking, invariant
checking, and replay infrastructure.

## Required Runtime Changes

- Generalize `ChoiceLog` into a common decision interface covering
  scheduling, fault injection, network delivery, and modeled
  environmental nondeterminism.
- Separate enumeration of enabled alternatives from selection policy.
- Support seeded selection, strict replay, and prefix replay with
  deterministic fallback.
- Record stable decision identities, enabled alternatives, selected
  alternatives, and relevant transition metadata.
- Expose actual scheduler decisions to native simulation scenarios.
- Provide a harness-only primitive such as `sim.execute(scenario, prefix)`
  that runs an isolated world and returns a typed execution report.

## Implementation in Tessera

Implement as much of the exploration machinery in Tessera as possible:

- DFS/BFS over choice prefixes.
- Exploration budgets and strategies.
- Counterexample minimization.
- Reachable-state graph construction.
- Temporal predicates and monitors.
- SCC-based liveness checking.
- Partial-order reduction algorithms.

Introduce reusable `std.graph` and `std.explore` libraries. Migrate
existing Rust machine verification algorithms where practical.

The runtime should execute individual experiments. Tessera should
decide which experiments to execute next.

## Stateful Exploration

Initially use stateless exploration through deterministic re-execution.
Avoid requiring interpreter snapshots.

Later introduce canonical semantic state representations covering:

- Interpreter continuations and live values.
- Tasks, channels, timers, and pending operations.
- Virtual provider state.
- Fault counters and modeled randomness.
- Property monitor state.

Exclude diagnostic artifacts unless observable by the model. Do not
reuse telemetry or replay hashes as semantic state identities.
State merging must preserve relevant future behavior.

## State Space Reduction

Expose resource identities and conservative read/write/synchronization
dependencies at modeled operation boundaries.

Use these to support dynamic partial-order reduction, symmetry reduction,
and context/preemption bounds. Treat unknown dependencies conservatively.

## Assurance

- Reuse specifications across testing, simulation, model checking,
  proofs, and runtime monitoring.
- Produce strictly replayable counterexamples.
- Record scheduler semantics, provider versions, environmental
  assumptions, exploration bounds, and unexplored alternatives.
- Distinguish exhaustive verification, bounded verification,
  counterexamples, and inconclusive results.
- Establish fairness explicitly for liveness claims.
- Scope guarantees to the modeled execution semantics.

## Language Impact

No new syntax should be necessary.

Potentially useful general-purpose improvements:

- Structural equality and hashing for immutable composite values.
- Efficient functional collections and work queues.
- Harness-only capabilities for isolated execution.
- Explicit modeled nondeterministic choice.

## Implementation Priority

1. Prefix replay and systematic scheduler exploration.
2. Unified modeled decisions and Tessera-native exploration.
3. Shared graph and temporal verification libraries.
4. Semantic state deduplication and partial-order reduction.
5. Snapshot-based exploration and symbolic model checking if justified
   by measured limitations.
