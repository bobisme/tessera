# Tessera — Consolidation and Language Direction

## Objectives

- Remain a general-purpose functional array language with built-in assurance.
- Maximize functionality implemented in Tessera itself.
- Minimize domain-specific compiler knowledge.
- Prioritize agent effectiveness, semantic consistency, and native performance.
- Prefer general language mechanisms that enable multiple library abstractions.

## Language Core

- Generalize symbolic dimensions into kinded parameters: `Type`, `Nat`, `Identity`, and `Shape`.
- Support symbolic shape sequences and statically specialized rank polymorphism.
- Support explicit polymorphic higher-order function signatures, including callback effects.
- Support generic constructors, typed empty collections, and expected-type inference.
- Generalize scoped identity generation with rigid identities and escape checking.
- Extend affine ownership to generic buffers, collections, and closures.
- Support restricted structural reflection for typed record traversal and construction.
- Make contracts compositional across ordinary functions and modules.
- Retain explicit state transitions and bounded iteration; defer general recursion until justified by concrete workloads.

## Array Programming

Preserve Tessera's array-oriented character as general-purpose functionality expands.

- Generalize `map` and `mapRows` into multi-argument `mapCells` with explicit cell ranks and broadcast-compatible frames.
- Introduce generalized axis permutation and zero-copy window views.
- Implement composable modifiers in the standard library: `each`, `rows`, `matrices`, `rank`, `lift`, `along`, `outer`, `windows`, `stencil`, `segments`.
- Initially require explicit rank lifting for user-defined functions.
- Support uniform structured results and explicit ragged results.
- Preserve checked failures, evaluation order, effects, and shape constraints through modifier composition.
- Extend optimization, verification, and differentiation across these compositions.

## Standard Library

Audit every intrinsic and classify it as:

1. Essential language primitive.
2. Trusted runtime or host operation.
3. Optional native acceleration.
4. Workaround for a missing general language feature.

Migrate category 4 into ordinary Tessera as the necessary features become available.

Priority migrations:

- `std.origin` — implement using opaque types, phantom parameters, and generative identities.
- `std.parse` — eliminate dummy values and type witnesses through better generic inference.
- `std.json` and `std.bytes` — replace domain-specific construction intrinsics with generic owned buffers.
- `std.collections` — implement grouping and updates using generic collection primitives.
- `std.segmented` — implement reference semantics using generalized array operations.
- `std.schema` — implement codecs using restricted structural reflection.
- `std.time` — move duration arithmetic and conversions into Tessera.
- `std.machine` — express state-machine combinators through ordinary generic functions.
- `std.workflow` — expose durable activities, waits, recovery policies, and typed continuations directly in Tessera.

Keep narrow trusted primitives for actual host interaction, scheduling, cryptography, storage, and enforcement.

## Compiler Architecture

- Consolidate semantic elaboration and execution around shared typed IR and SSA.
- Close feature gaps between the checker, interpreter, editor, and native CPU compiler.
- Generalize specialized optimizations into reusable transformation families.
- Represent optimized kernels as accelerations of defined reference semantics wherever possible.
- Generate primitive documentation and target-support information from authoritative definitions.
- Preserve explicit distinctions between proven, tested, assumed, and unknown guarantees.

## Assurance

- Extend hidden-precondition detection across ordinary functions.
- Generalize refinement predicates, resource contracts, and temporal invariants.
- Preserve authority, information flow, and observable failure semantics during optimization.
- Keep implementation changes independently reviewable against accepted specifications and policies.
- Ensure migrated library implementations retain or improve existing assurance.

## Application Milestone: `tstat`

Build a standalone benchmark-analysis CLI in Tessera and use it for Tessera's own performance experiments.

Features:

- CSV and JSONL ingestion.
- Streaming, validation, and structured errors.
- Grouping, joins, and statistical summaries.
- Benchmark comparisons and regression detection.
- Bootstrap confidence intervals.
- Text and JSON reporting.
- Native compilation, packaging, and deployment.

Use this application to discover genuine language and standard-library gaps. Avoid application-specific Rust implementations or intrinsics.

## Acceptance Criteria

- Ordinary third-party packages can use the same general mechanisms as the standard library.
- Migrated implementations preserve behavior, failure semantics, and performance.
- Core language features work consistently across CPU execution paths.
- Agents can develop applications without needing extensive knowledge of backend limitations.
- New language features justify themselves through concrete workloads and reusable abstractions.

## Defer

- Authoritative graph storage and custom semantic editing DSLs.
- Full dependent types and unrestricted higher-rank polymorphism.
- General-purpose metaprogramming.
- Additional bespoke optimization families before investigating generalizations.
- Further distributed runtime expansion before durable workflows are expressible directly in Tessera.
- Additional GPU scaling until core language consistency improves.
