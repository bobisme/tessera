# Tessera

An experimental array language. The first Rust interpreter runs the named pipeline from [the design notes](notes/brainstorm.md#one-program-three-views).

```sh
cargo run -- run examples/day1.tes examples/day1.txt
# ⟨most: 186276, least: 193050⟩
cargo run -- inspect examples/day1.tes examples/day1.txt
cargo test
```

The [ergonomics corpus](corpus/README.md) lists 24 tasks and the edge cases driving the next additions.

Omit the input path to read whitespace-separated signed 64-bit integers from stdin. `inspect` shows each graph node, its source, shape and full value. Both Day 1 branches read the same ordered counts. Ties retain first appearance in either direction.

Try saving this as `pair.tes`:

```tessera
pair(values) ← values → take 2 → product
```

Integer vector stages: `frequencies` (follow with `keysByCount(asc)` or `keysByCount(desc)`), `take N`, `product`, `reverse`, `sort`, `positive` (keep values > 0). `sum` and `length` also accept real vectors. The graph checks stage types before reading input. Length checks happen at runtime: `take` requires at least N elements. Input is numeric, so `01` and `1` are the same key.

Arithmetic supports `+`, `-`, `×` (`*`), `÷` (`/`) and postfix `²`. Multiplication and division bind before addition and subtraction; pipelines come last. Scalars broadcast, but two vectors must have equal lengths. Integers use checked i64 arithmetic. Division and mixed operations use f64, so large integers can lose precision. Division by zero and nonfinite results fail. Empty sums and products are 0 and 1; mean on an empty input fails at division.

## Functions and shared values

```tessera
mean ← sum ÷ length

variance(xs) ←
  μ ← mean xs
  mean ((xs - μ)²)

stats ← ⟨mean: mean ∥ variance: variance⟩
```

```sh
cargo run -- inspect examples/stats.tes examples/stats.txt
# ... ⟨mean: 3, variance: 2⟩
```

Start each definition in column one and indent local bindings. The last definition runs on the input. With no explicit parameter, bare functions receive that input: `mean` divides its sum by its length. With an explicit parameter, write `mean xs`, `mean(xs)` or `xs → mean`. Repeated calls to the same helper on the same graph node share the result. The population variance above reuses the input mean.

This spike expands reachable, nonrecursive unary helpers with single numeric or counts results. Only the entry point supports record outputs and the compact glyph form. Unused helper bodies are not checked. Inputs are still integer vectors; real values arise during computation.

## Two ways to write Day 1

```tessera
solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻
```

Read right to left. `⊕⧻` computes ordered frequencies once. Both branches of `⟨… ∥ …⟩` receive those counts. `⍖` ranks keys by descending count and `⍏` by ascending count. `↑3` takes three keys and `∏` multiplies them. Try `cargo run -- inspect examples/day1-glyph.tes examples/day1.txt` for the same trace as the named program.

The compact form supports a chain or a single fork with an optional shared chain. `⊕⧻` is currently one operation.

## Inspect an optimization

```sh
cargo run -- plan examples/day1.tes
cargo run -- plan examples/day1.tes --lean
```

`run` keeps just the best `k` entries when a ranking feeds only one strict `take k` and `k ≤ 16`. A second consumer or output can observe the full ranking, so the interpreter retains the full sort in that case. `inspect` always runs the reference graph to show every value. The cutoff is a provisional cost heuristic.

`plan --lean` prints local proof obligations. The [verification trial](verification/README.md#spike-2-stable-bounded-ranking) checks them against a Lean theorem. Ordinary runs require only Rust and do not invoke Lean. The theorem covers a list model; the Rust kernel and the translation from the graph are tested separately.
