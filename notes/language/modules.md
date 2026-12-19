# Modules, packages and contracts

Design resolution for `bn-2ddy`. Examples use proposed syntax. Implement
under `bn-mop6` after reviewing these defaults.

## A library and its consumer

```text
stats/tessera.toml          analysis/tessera.toml
stats/src/lib.tes           analysis/src/main.tes
stats/src/basic.tes         analysis/src/weighted.tes
stats/src/spread/mod.tes
stats/src/spread/sample.tes
```

```toml
# analysis/tessera.toml
[package]
name = "analysis"
version = "0.1.0"
edition = "1"

[dependencies]
stats = { path = "../stats" }
```

`stats` has the same package fields with its own name and no dependencies.

```tessera
# stats/src/basic.tes
pub mean(xs) : Vec Real n → Real
  spec
    requires n > 0
  ← sum xs ÷ length xs
```

```tessera
# stats/src/spread/mod.tes
use super.basic (mean)

pub variance(xs) : Vec Real n → Real
  spec
    requires n > 0
    ensures result ≥ 0
  ←
    μ ← mean xs
    mean ((xs - μ)²)
```

```tessera
# stats/src/lib.tes
pub use self.basic (mean)
pub use self.spread (variance)
```

```tessera
# analysis/src/main.tes
use stats (mean, variance)
use weighted (mean as weightedMean)

main(xs) ← ⟨center: mean xs ∥ spread: variance xs⟩
```

`weighted.tes` could export `pub mean(xs, weights) ← sum (xs × weights) ÷ sum weights`.
The alias is unused here; warn and offer removal. For `[1,2,3]` expect 2
and approximately 2/3. For `[]` the first failing obligation is `mean`'s
`n > 0`; show both the call and the originating declaration. On extreme
finite inputs the sum can still fail. The guarantee applies to successful
returns under the selected numerical policy.

## Resolution algorithm

1. Resolve the explicit entry path once. Find the nearest owning manifest
   above it. A nested manifest starts a separate package. Anchor all
   subsequent paths to the importer or its manifest, never the shell.
   For a file outside a package use its directory as a synthetic root.
   Use the same canonical identities for editor overlays and disk files.
2. `src/lib.tes` provides the package's external interface. `src/main.tes`
   is a sibling root for running the package. Both see `src` as their
   child directory. `a.tes` and `a/mod.tes` denote the same logical module
   `a`; precisely one may exist. A leaf `a.tes` can have children in `a/`.
   No implicit directory interface. Reserve `lib`, `main` at the package
   root and `mod` as layout names. Filesystem paths match case exactly.
3. `self` starts at this module, repeated `super` ascends one logical
   level each, `package` starts at `src`, `std` selects the toolchain.
   In `spread/sample.tes`, `super` denotes `spread` and `super.super.basic`
   denotes `basic`. Going above root is an error. Bind bare first segments
   against **siblings**, direct dependency keys and, at a root, root
   children. More than one distinct candidate is an error. Disambiguate
   via `package.x` or a manifest alias. No ancestor search, implicit globs,
   implicit transitive dependencies or parsing the import as a field access.
4. Within a package allow module paths to reach public names. Across a
   package boundary expose only the library interface, including explicit
   namespace re-exports (`pub use self.spread as spread`). A dependency
   cannot import `stats.basic` just because that file exists. A package
   without a library cannot be a dependency.
5. Collect headers first. Bind `use m`, `use m as s`, `use m (f as g)`,
   `use m (*)` and `pub use` with the same rules; wildcard imports only
   immediate public names. Identical resolved bindings may coalesce with
   a warning. Reject conflicting bindings including wildcard collisions
   even if unused. Keep origin and re-export paths. Locals shadow after
   their initializer; duplicate parameters and duplicate locals in one
   block are errors.
6. Reject module and package cycles, including re-export cycles, with an
   ordered edge witness. No top-level I/O or code execution during import.
   Parse, resolve and type-check every definition in loaded modules, even
   unused ones. `check` on a package additionally visits all source modules
   in sorted logical order. Only reachable code needs target support.
   A hole is a valid declaration; an unknown name is an error.

Examples of proposed diagnostics (each includes source ranges):

```text
M01 ambiguous module stats: src/stats.tes and dependency stats; qualify package.stats or rename the dependency
M02 duplicate binding mean: stats.mean and weighted.mean; use weighted (mean as weightedMean)
M03 module spread has two sources: spread.tes and spread/mod.tes
M04 private helper center in stats.basic; import an exported definition
M05 cycle: a.tes:2 → b.tes:1 → a.tes:2
M06 super escapes package root in src/main.tes
```

Resolve symlinks before checking containment. A declared path dependency
may name a sibling; files within it must stay inside that canonical root.
Reject Git dependencies whose path dependencies escape the checkout.
Deduplicate canonical source instances in a diamond. Keep distinct locked
revisions distinct, including their nominal types. Report conflicting
identities even if names and fields happen to match.

## Entries, contracts and synthesis

| Invocation | Selection |
|---|---|
| `run` or executable `build` on a package | Require `main` in `src/main.tes`; never guess a library function. |
| Explicit standalone file | Prefer `main`, otherwise the last local value definition. Imports, types, tests and re-exports never count. A final hole errors; never skip back. |
| Explicit module file in a package | Require `main` or `--only name` for execution. Allow selection of a local private definition for development. |
| `check`, `exports`, `fmt` | No executable entry required. Check all definitions in scope, expose only public exports, format only requested source. |
| `spec`, `synth` | `--only` resolves a local declaration. Without it require exactly one eligible contract or hole respectively. List ambiguous candidates. |

`main()` receives no implicit host input. A parameterized entry uses the
existing typed input convention; reserve CLI arguments for an explicit
host capability. For standalone `.tes` pipelines preserve the implicit
input convention. An explicit `--only` never edits dependencies.

Use one definition AST for bodies, contracts and holes. Resolve preconditions
in parameters and shape variables, postconditions additionally in `result`.
Reject name collisions and references to locals, effectful predicates or
non-Boolean clauses. Evaluate clauses in source order, once per boundary;
a predicate failure is distinct from a false result. Report proof status
per clause, with conditional dependencies propagated transitively. A
reachable hole anywhere in the conservatively selected call graph blocks
execution, including a dynamic branch. Unrelated holes do not block it.

For `smallest` with a contract and `← ?`, `synth --only smallest --write`
works against a snapshot. Eligible helpers are explicitly selected, pure,
implemented and supported; require their preconditions and preserve their
postconditions. Keep `--use name=file` as an explicit search-only binding
to one unambiguous checked export and `--learn DIR` as a sorted scan of
eligible public definitions in `.tes` files. No ambient search or execution.
Reject conflicting aliases and circular candidates. Require resolvable
imports in the edited file; offer an import edit separately. Reparse,
recheck the candidate and its stated evidence, compare snapshot, then
atomically replace only the hole. On ambiguity, stale source, failed checks
or incomplete dependencies leave the file intact.

Migrate the 14 example and three performance `.spec` files directly.
Use a distinct reference module when a candidate already has the same
stem. Preserve clause order, result fields, source documentation and
the distinction between reference and candidate. Include repair fixtures,
embedded strings, glob patterns, editor activation and CLI help in the
migration. No extension-based fallback.

## Acceptance

Resolve the sibling example from both directories and the editor; rename a
dependency alias and compare definition origins. Edit `basic` in an unsaved
buffer: invalidate dependent types, proofs and plans without publishing
overlay results to disk caches. Repeat with a locked Git checkout and
network disabled. Move a tag, remove one cached revision and verify the
[lock rules](expansion.md). Adding a new private helper must never silently
change a package entry. A directory-wide implicit export would violate the
external interface rule; a last-definition package entry would be equally
fragile.
