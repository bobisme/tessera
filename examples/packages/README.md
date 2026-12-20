# Statistics across two packages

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
[public interface](stats/src/lib.tes) re-exports just two functions.
Inside [spread](stats/src/spread/mod.tes), `super.basic` selects a sibling.
`center` stays private. Adding `use stats (center)` to the consumer will
report a missing export. `tessera exports examples/packages/stats --json`
shows the declarations that the consumer can import and their origins.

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
It currently accepts self-contained single-expression candidates.
`--no-lean` skips proof checking. Imported contracts currently require
linear vector helpers supported by the existing checker. General typed
array contracts and nullary execution remain unsupported.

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
