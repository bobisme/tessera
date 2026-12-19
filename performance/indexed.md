# Indexed reductions: performance spikes 19–24

The [previous experiment](second-round.md) accepted a small expression language. The experimental Tessera frontend now reads [this program](../examples/moments.tes):

```tessera
energy(xs) ← ∑i xs[i]²
distance(xs) ← ∑i,j (xs[i] - xs[j])²
pairProduct(xs) ← ∑i,j xs[i] × xs[j]
report(xs) ←
  ⟨energy: energy(xs) ∥ distance: distance(xs) ∥ product: pairProduct(xs)⟩
```

```sh
cargo run -q -- inspect examples/distance.tes examples/stats.txt
cargo run -q -- plan examples/moments.tes
cargo run -q -- run examples/moments.tes examples/stats.txt
# ⟨energy: 55, distance: 100, product: 225⟩
```

## 19. Meaning of the source

Every index independently traverses the entire input, left to right. Two indices include both orders and the diagonal. The first index is the outer loop. The body extends through the arithmetic expression. Empty sums return zero. Reads, parentheses, `+`, `-`, `×` or `*`, and postfix `²` operate on signed 64-bit integers. Multiplication binds tighter than addition. Each intermediate and each running sum is checked. `inspect` prints the scalar expression graph for each field and runs those exact loops. Be careful with large pair domains.

This describes the original standalone [frontend](../src/indexed/parser.rs), available through `tessera::indexed::Program::parse` in Rust. Its definitions take one vector, helpers call earlier reductions with the unchanged vector, and only the entry point may return a record. The CLI now uses the [mixed graph](composite.md) for `run`, `inspect` and plain `plan`. It retains the standalone `--lean` and `--rust` exports described below for the original fragment.

## 20 and 22. Select and share a plan

The [planner](../src/indexed/plan.rs) expands each expression into monomials. With `Sk = Σ xᵏ`, a two-axis term `c xᵃ yᵇ` contributes `c Sa Sb`. The two axes traverse the same input, so swapping them preserves the total. Combine symmetric terms and cancel zeros. For the report above this leaves:

| Output | Result |
| --- | --- |
| Energy | `S2` |
| Distance | `2 S0 S2 − 2 S1²` |
| Pair product | `S1²` |

The plan computes all powers from zero through the largest required exponent across the fields. Here it stores three integers: length, sum and sum of squares. The optimized runtime scans for a magnitude bound, then constructs one shared summary. `run` evaluates that plan in Rust; `plan --rust` emits standalone specialized source for offline compilation.

**Why the guard?** For `M = max(1, max |x|)`, a read costs at most `M`. Propagate an absolute bound `scale × M^degree` before cancellation. Addition and subtraction add scales and take the larger degree; multiplication multiplies scales and adds degrees. Both components are monotone from each operand. Multiply by the number of evaluations (`n` or `n²`) to cover every partial sum. For nonempty input this also covers the powers, their sums and the absolute contributions of the separated terms. Empty input visits no lanes. Saturating arithmetic on the bound rejects excessive estimates.

The original distance guard requires `4 M² n² ≤ i64::MAX`. A failed guard is inconclusive: `[i64::MIN]` has zero distance. The interpreter now supports [adaptive widths and prefix bounds](../verification/README.md#spike-42-accumulator-selection) before ordered replay. Expansion beyond degree 32 or the coefficient budget still falls back. The exported Rust kernel retains its original guard and returns `None` to request replay.

```sh
mkdir -p target
cargo run -q -- plan examples/moments.tes --rust > target/moments.rs
MOMENTS_RS="$PWD/target/moments.rs" rustc -O -C target-cpu=native performance/indexed.rs -o target/indexed-bench
taskset -c 8 target/indexed-bench
```

[Benchmark](indexed.rs) on a Threadripper 9970X, rustc 1.100.1. Median ns per complete three-output call, nine samples of at least 15 ms. Inputs repeat `73i mod 255 − 127`. The direct Rust baseline shares a pair loop and uses inputs known to fit. The exported kernel includes the magnitude scan and guard. Both see hot in-memory slices; allocations for input, compilation, CLI and formatting are excluded.

| n | Direct Rust | Generated Rust |
| ---: | ---: | ---: |
| 16 | 109.4 | 32.9 |
| 256 | 3,011.5 | 51.5 |
| 4,096 | 607,028.8 | 261.2 |

The large gap measures quadratic versus linear work. Hand-written Rust using the same identities can do the same linear work. These numbers do not measure CLI latency.

## 21. Check the actual coefficients

```sh
cargo run -q -- plan examples/moments.tes --lean > target/Moments.lean
mise x lean@4.36.0 -- lean target/Moments.lean
mise x lean@4.36.0 -- cargo test --test indexed -- --include-ignored
```

The [export](../src/indexed/proof.rs) includes the [integer laws](../verification/Indexed.lean) and one theorem per output, in order. First prove pointwise polynomial expansion, then distribute the sum, separate independent factors and check the normalized coefficients. Lean 4.36 checked all three and reported `propext`, `Classical.choice` and `Quot.sound`. A deliberately altered coefficient fails. The test also checks cubic cancellation, a zero polynomial, a unary sum and an unused axis.

Lean proves equalities for mathematical integers. `fitsSigned` gives a sufficient range condition assuming an envelope covers the value. The proof does **not** establish that the Rust guard covers every intermediate, that parsing and export preserve source meaning, or that an executable implements its graph. No verification receipts are issued. The CLI emits proof text; check it with Lean. Large terms can exceed the export limit or Lean's resources.

Additional differential tests compare 432 generated programs on nine inputs each with the direct interpreter, compile and exercise the exported report on 48 vectors, and test guard rejection, arithmetic failure and successful fallback.

## 23. Edit or slide the same summary

The incremental interface is a Rust API. `Plan::live` owns a fixed-length input. `replace` removes the previous value's powers and inserts the new ones. An erroneous replacement leaves the previous state intact. `Plan::windows` applies the same operation in order and returns one row per full window.

```rust
let program = tessera::indexed::Program::parse("d(xs) ← ∑i,j (xs[i] - xs[j])²")?;
let plan = program.plan().unwrap();
let mut live = plan.live(vec![1, 2, 3]);
assert_eq!(live.values()?, [12]);
assert_eq!(live.replace(1, 1)?, [16]);
assert_eq!(plan.windows(&[1, 2, 4], 2)?, [vec![2], vec![8]]);
```

Cost per guarded edit depends on degree and number of terms, independent of input length. The retained magnitude is a conservative high-water mark. When a guard fails the implementation rebuilds or replays the original slice; replay can be quadratic. Width zero fails, and a width greater than the input length yields no rows. Tests compare 128 edits and multiple window sizes with full evaluation, including transitions in and out of the safe range.

## 24. Which summaries survive deletion?

```sh
rustc --edition 2024 --test performance/summaries.rs -o target/summaries
target/summaries
```

The [standalone experiment](summaries.rs) uses an ordered binary tree with one item per leaf. Edits rebuild the ancestor path. Each workload is compared with a direct implementation after every edit for lengths 0–32.

- **Frequency and grouped totals:** merge counts and sums, retaining left-to-right first appearances. `[1,2,1]` and `[1,1,2]` have identical summaries. Deleting their first item yields different key orders. Counts and first-seen order alone cannot implement that deletion.
- **One bracket type:** store net depth and minimum prefix depth. Merge `(a,b)` with `(c,d)` as `(a+c, min(b,a+d))`. The result is balanced when net depth is zero and the minimum is nonnegative. Swapping the children can change the answer.
- **Reachability:** on eight vertices, merge by taking transitive closure of the union of child relations. A direct edge `0→2` is invisible when `0→1→2` exists. After removing `0→1`, the previously redundant edge matters. Retaining the tree lets us recover this distinction.

Tree height bounds the number of merges, not the cost of each merge. Frequency maps can grow with cardinality and closure can be expensive on larger graphs. These are candidate library laws and counterexamples, not new built-in operations.
