# Statistics across two packages

The source edition defaults to `"1"` in each package. Set `edition = "1"`
under `[package]` in `tessera.toml` to make it explicit. Each dependency
uses its own manifest. This toolchain accepts only edition 1 and rejects
unknown editions before lowering, including in dependencies.

For standalone sources, use `tessera run examples/stats.tes examples/stats.txt
--edition 1`. A command-line override cannot change a package's grammar.
`modules --json`, `exports --json`, `spec --json` and `check --explain-reuse`
report the source edition. It participates in source identity. Lockfile
format versions and reusable theorem receipts have separate versioning.

From the repository root, run these commands with `tessera` on your path
(or substitute `cargo run --quiet --` for `tessera`):

```sh
tessera exports examples/packages/stats
tessera modules examples/packages/analysis --json
tessera check examples/packages/analysis --no-lean
tessera run examples/packages/analysis examples/stats.txt
tessera inspect examples/packages/analysis examples/stats.txt
tessera plan examples/packages/analysis
tessera build examples/packages/analysis -o /tmp/analysis
```

The input `1 2 3 4 5` produces `⟨mean: 3, variance: 2⟩`. The trace computes
the input mean once. Compare it with [the single-file program](../stats.tes).
The example runs on CPU without fetching anything.

The [consumer](analysis/src/main.tes) imports `mean` as `μ` and uses
`s.variance` through a namespace alias. Its [manifest](analysis/tessera.toml)
resolves `../stats` relative to the manifest directory. The library's
[public interface](stats/src/lib.tes) re-exports `mean`, `variance` and `ordered`.
Inside [spread](stats/src/spread/mod.tes), `super.basic` selects a sibling.
`center` stays private. Adding `use stats (center)` to the consumer will
report a missing export. `tessera exports examples/packages/stats --json`
shows the declarations that the consumer can import and their origins.

The [selection module](analysis/src/selection.tes) imports the documented
[`ordered` contract](stats/src/basic.tes). It promises that sorting preserves
all observations, including duplicates. The consumer requires at least
three observations before it takes the first three:

```sh
tessera spec examples/packages/stats/src/basic.tes --only ordered
tessera check examples/packages/analysis/src/selection.tes --no-lean
tessera run examples/packages/analysis/src/selection.tes examples/stats.txt --only smallest
```

Expect `⟨result: [1, 2, 3]⟩`. To diagnose an import error, compare the
requested spelling with `tessera exports examples/packages/stats`. For
example, `center` is absent because it belongs to `spread` privately.
Use `variance` from the public interface instead.

To split an existing unannotated unary helper out of a file, move it to
`helper.tes`, add `pub` to the definition, and add `use helper (name)` to
the caller. Use `use helper (*)` for all public names. `tessera fmt` handles
imports, inline signatures, indented `spec` clauses and `← ?` holes.
`exports` displays these declarations. `check` on a directory checks every
module in the package, including unused ones, and follows imports into
dependencies. Checking a file follows its imports only. Use `--only NAME`
on an explicit file to run a private definition. A package runs `main`
in `src/main.tes`; standalone files prefer `main` and otherwise run their
last definition. Reachable holes prevent execution.

## Check and fill a vector contract

Save this as `selection.tes` in a scratch directory:

```tes
pub smallest(items) : Vec Int n → Vec Int 3
  spec
    requires n ≥ 3
    ensures length result = 3
    ensures nondecreasing result
    ensures smallestOf(result, items)
  ← ?
```

```sh
tessera spec selection.tes --only smallest
tessera synth selection.tes --only smallest --write --no-lean
tessera check selection.tes --no-lean
echo '4 2 7 1' | tessera run selection.tes -
```

The result is `[1, 2, 4]`. The write command replaces only `?` after
checking that the edited definition resolves to the synthesized graph.
It accepts self-contained expressions and multiline bodies, including
the [frequency summary](../specs/frequency-summary.tes). A search helper
that needs an import requires a separate review.
`--no-lean` skips proof checking. Imported contracts currently require
linear vector helpers supported by the existing checker. General typed
array contracts and nullary execution remain unsupported.

## Typed helpers

An imported `rev(xs) : Vec Int width → Vec Int width` can be called on
different lengths in the same expression. Each call binds `width` to its
own argument. A helper declared `Vec Int 2 → Int` needs a known length of
two at the call site. `Vec UInt8 n → Int` similarly requires a proven
element range. The checker rejects an unknown bound before execution.
Use `tessera plan` to compare the shared operations with an inline program.
Higher-rank helpers and contracts on restricted input types still require
additional compiler support.

## Recheck after edits

`tessera check --batch --explain-reuse` reads one path per line. Each
request reloads its imports, sample file and `--against` program. The
`Resolved source` digest identifies the selected definition and its
reachable declarations, including signatures, contracts, package metadata
and canonical origins. It stays stable across changes of working directory.
A changed contract triggers fresh call checks. Lean can reuse a receipt
when the newly derived theorem and checker environment still match.

In an editor connected to `tessera lsp`, open the consumer and jump from
`μ` to its definition. Hover shows the defining module and documentation.
Unsaved buffers for existing files take precedence over disk. Closing a
buffer restores its saved contents for importers. For external renames or
deletions, the editor must send file change notifications or save an open
document to refresh diagnostics.

## Git dependencies

For a library published at the repository root, the dependency entry can
instead look like this (replace the example URL):

```toml
[dependencies]
stats = { git = "https://github.com/example/stats" }
```

Run `tessera fetch` in the consumer directory and commit `tessera.lock`.
The first fetch resolves the default branch. Optionally add one selector:
`branch = "stable"`, `tag = "v1.0.0"` or `rev = "<full commit ID>"`.
Keep credentials out of the URL. Local test repositories use absolute
`file:///` URLs.

`tessera fetch --locked` restores missing snapshots without changing pins.
`tessera update stats` advances that direct dependency and reports changed
edges. Unchanged transitive selectors retain their pins. Normal runs,
builds and inspection only read
local files. `tessera fetch --offline --locked` checks that the locked
sources are available. Set `TESSERA_CACHE` to choose the cache directory.
Only regular `.tes` files and manifests are materialized. There is no
checkout, installation step or submodule initialization.

## Toolchain standard modules

The edition 1 toolchain embeds `std.array`, `std.math`, `std.stats`,
`std.linalg`, `std.nn`, `std.text`, `std.bytes`, `std.collections` and `std.json`.
They work in standalone files and packages without a manifest dependency,
lockfile entry or fetch. The local `stats` package above illustrates package
mechanics; `std.stats` is available wherever Tessera is installed.

```sh
tessera run examples/std-stats.tes examples/stats.txt
tessera inspect examples/std-stats.tes examples/stats.txt
```

The [program](../std-stats.tes) reports `⟨sum: 15, count: 5, mean: 3, variance: 2, stddev: 1.4142135623730951⟩`.
The trace shares the input sum, count, mean and variance across the
requested outputs. `variance` and `stddev` are population statistics:
they divide by the number of elements, so both return zero on a singleton.
All three statistics fail on empty input when the mean divides by zero.
The variance uses two-pass squared deviations and can still fail if an
intermediate result overflows.

In the integer-vector frontend, `mean` and `variance` start with a checked
`Int` sum, then return `Real` (F64). Use a `Vec Real n`, `Vec F64 n` or
`Vec F32 n` entry signature for floating-point inputs and all three
statistics, including `stddev`. The reductions, arithmetic and square
root use the precision selected by that signature. The rank-aware
`length` returns the count in the input element type, exactly within
the array size limit. Floating-point statistics currently run on CPU.

Use `use std.array (sum as total)` or `use std.math as math` and
`math.sqrt`: selective imports that overlap a prelude name need an alias.
`tessera modules examples/std-stats.tes --json` lists the embedded modules
and their defining source URIs.

Use [the attention example](../std-attention.tes) to see typed matrix
projection, row normalization, attention, and gradients through standard
module calls. See the [linear algebra and neural-network interfaces](../../notes/language/systems.md#linear-algebra-and-neural-networks)
for names, shapes, precision and checked failures.

Run `echo '["A a b!"]' | tessera run examples/std-word-count.tes` to try
`std.text` and `std.collections` on the CPU interpreter. See the
[standard text, bytes and collections interfaces](../../notes/language/systems.md#text-bytes-and-collections)
for Unicode behavior and the exported operations.

Other packages currently use explicit paths or Git URLs. Registry discovery
and publishing are outside this workflow. For a historical checkout, keep its
compiler, manifests and lockfile together.
