# Language design index

Start with [DESIGN.md](../../DESIGN.md) for the agreed direction. The
notes here propose concrete defaults where the language still had open
questions. Each row points to a design goal and its two tasks in dependency
order. The three existing design tasks have their own rows. See the
[implementation goals](#implementation-goals) for the work that turns
these decisions into running programs.

The [stable language](stable/WRITING.md) as decided in December 2026, not built yet, and
[every change against today](stable/CHANGES.md). Where the notes below differ from it, it counts.

## Foundations

| Design | Goal | Tasks |
|---|---|---|
| [Packages, entry selection and contracts](modules.md) | `bn-mop6` | `bn-2ddy` |
| [Tokens, layout and precedence](foundations.md#reading-source) | `bn-1m04` | `bn-2xtb`, `bn-1vwx` |
| [Scalars, text and collections](foundations.md#values) | `bn-32ef` | `bn-2204`, `bn-ac4p` |
| [Application, closures and lifting](foundations.md#functions-and-shapes) | `bn-7h8m` | `bn-j7zy`, `bn-16iy` |
| [Signature inference and aliases](foundations.md#measuring-the-signature-problem) | `bn-2hry` | `bn-1g9n` |
| [Symbolic dimension scope](foundations.md#rank-and-shape) | `bn-1grt` | `bn-16zh` |

## Execution

| Design | Goal | Tasks |
|---|---|---|
| [Branches, folds and streams](execution.md#control-flow) | `bn-2znc` | `bn-3dsj`, `bn-334s` |
| [Results and failure order](execution.md#error-boundaries) | `bn-34la` | `bn-2cix`, `bn-28op` |
| [Effect inference and enforcement](execution.md#effects-and-authority) | `bn-3j80` | `bn-1md4`, `bn-uy9w` |
| [Memory and gradients](execution.md#memory-and-differentiation) | `bn-67v7` | `bn-1nno`, `bn-1wwp` |
| [Resources and durability](execution.md#resources-and-durability) | `bn-1b3n` | `bn-1x5y`, `bn-3ia1` |

## Systems

| Design | Goal | Tasks |
|---|---|---|
| [Randomness and secure providers](systems.md#three-kinds-of-randomness) | `bn-3hi0` | `bn-1004`, `bn-1x7f` |
| [Standard library and host services](systems.md#standard-library) | `bn-1tsj` | `bn-q2kv`, `bn-15lu` |
| [Simulation and fault models](systems.md#deterministic-simulation) | `bn-20yq` | `bn-2285`, `bn-39gl` |
| [Native tests and verification](systems.md#native-tests) | `bn-3kqi` | `bn-2wvs`, `bn-358t` |

## Expansion and review

| Design | Goal | Tasks |
|---|---|---|
| [Parallelism and concurrency](expansion.md#concurrency) | `bn-2ddb` | `bn-3deo`, `bn-ofa2` |
| [FFI and embedding](expansion.md#foreign-interfaces) | `bn-3huq` | `bn-yb8o`, `bn-27yd` |
| [Constant evaluation and reflection](expansion.md#compile-time-evaluation-and-reflection) | `bn-2zbh` | `bn-3n6o`, `bn-10h1` |
| [Editions and compatibility](expansion.md#editions-dependencies-and-locks) | `bn-3ske` | `bn-18vm`, `bn-y7il` |
| [Executable API documentation](expansion.md#executable-documentation) | `bn-61d0` | `bn-1f2w`, `bn-3dc9` |
| [Seven applications and implementation gates](programs.md) | `bn-69oy` | `bn-3l0n`, `bn-35ql` |
| [Typed text patterns](text-patterns.md) | `bn-20zr` | `bn-2ug0`, `bn-14uc` |
| [Rules for adding features](adding-features.md) | `bn-3bgo` | `bn-3b6i` |
| [Synthesis for typed functions](typed-synthesis.md) | `bn-2gs6` | `bn-2bl0` |

The [observability review](../observability/README.md) defines the
shared evidence and replay formats. Concurrency semantics inform the
simulation design even though a single-task simulator can ship first.

## Implementation goals

See [the next application design](next.md) for the new implementation
goals, dependency order and acceptance workloads. The table below indexes
the earlier milestones. Check [target coverage](capability-matrix.md)
before selecting a backend.

```sh
bn list --label language-next --state open,doing -n 0 --format text
bn list --parent bn-1yed --all-states -n 0 --format text
bn show bn-3r7u --format text
```

| Area | Implementation goals |
|---|---|
| Modules, path and Git packages, unified specifications | `bn-mop6` |
| Syntax and formatting; values and collections | `bn-1rnz`, `bn-2jke` |
| Array composition; general functions and lifting | `bn-q067`, `bn-19qv` |
| Signatures and parameter groups; symbolic shapes | `bn-2hry`, `bn-1grt` |
| Control flow and streams; results and failures | `bn-18jt`, `bn-lwh1` |
| Effects and authority; storage and gradients; resource lifetimes | `bn-mi3r`, `bn-df18`, `bn-b5e6` |
| Randomness and secure providers; standard library and host interfaces | `bn-nk8s`, `bn-126n` |
| Structured concurrency; deterministic simulation | `bn-1zuw`, `bn-2058` |
| Native tests, property generation, fuzzing and mutation; coverage | `bn-1c3b`, `bn-29nh` |
| CPU recording; additional targets and queries; replay and regression tests | `bn-7ysd`, `bn-2sa7`, `bn-19b5` |
| Embedding and native calls; constant evaluation and reflection | `bn-ex4x`, `bn-3u02` |
| Editions and compatibility; executable documentation | `bn-3cft`, `bn-2lru` |
| Contract determination and shared holes; editable source views | `bn-1i4o`, `bn-1c1s` |
| Plan explanations and compiler fuzzing; deferred experiments | `bn-2bnt`, `bn-1j9x` |
| Cross-tool consistency; authoring measurements; seven application workloads | `bn-78uy`, `bn-sim5`, `bn-13cq` |
| Deferred GPU scaling | `bn-17u6` |

## Checking the examples

Run `python3 notes/language/check.py -v` for nine independent reference
checks. They pin example outputs, call-local shape constraints, shared
tie choices, current decoder signatures and small state transitions.
The header counts
describe the pre-migration examples; preserve that baseline when converting
the sources. They do not test a future parser, scheduler or filesystem.

The current CLI can already exercise several boundaries:

```sh
cargo run -q -- run examples/stats.tes examples/stats.txt
echo '1 2 3 4 5 6 7 8' | cargo run -q -- run examples/typed.tes -
seq 1 12 | cargo run -q -- inspect examples/matmul.tes - --dims m=2,n=2
seq 1 5 | cargo run -q -- inspect examples/matmul.tes - --dims m=2,n=2
```

Observed results: mean 3 and variance 2; rows `[10,26]` and power 204;
`k=3` and `[[58,64],[139,154]]`; then the expected rejection
`input length 5 cannot satisfy dimension k`. See the
[two-package example](../../examples/packages/README.md) and
[module tests](../../tests/modules.rs) for the executable subset.
