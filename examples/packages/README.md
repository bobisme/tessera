# Statistics across two packages

From the repository root, run these commands with `tessera` on your path
(or substitute `cargo run --quiet --` for `tessera`):

```sh
tessera exports examples/packages/stats
tessera modules examples/packages/analysis --json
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
`exports` displays these declarations. Execution rejects reachable holes,
signatures and contracts until the typed module frontend supports them.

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
`tessera update stats` advances that direct dependency; review the lockfile
diff for transitive changes. Normal runs, builds and inspection only read
local files. `tessera fetch --offline --locked` checks that the locked
sources are available. Set `TESSERA_CACHE` to choose the cache directory.
Only regular `.tes` files and manifests are materialized. There is no
checkout, installation step or submodule initialization.
