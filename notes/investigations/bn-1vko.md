# Finding prefix formulas from pair costs without a sweep template

**Final.** Case `case-2h2`, conclusion `concl-310`. Validated by
self-review in the same session (`rev-3uv`).

Tessera can now find the partition and prefix statistics of a pair cost by
reading its values. It uses no hinge basis, reflection or notion of
distance. On 100 random costs it had not seen, Lean certified 52 laws.
The grammar of cuts, polynomials and sorted prefix sums was supplied by
the author, so this is search within a chosen family.

```rust
let cost = PairCost::parse("(if (< y x) (* (- x y) (- x y)) (* 3 (- y x)))")?;
let found = PrefixLaw::discover(|x, y| cost.eval(x, y).ok_or("overflow".into()))?;
```

This finds one cut, `y < x`, and three statistics: the count, sum and sum
of squares over a sorted prefix.

## How it works

The [search](../../src/indexed/prefixes.rs) receives only a function from
`(x, y)` to a cost.

1. Read 11 complete rows and split each into the fewest polynomial runs.
2. Fit an integer line `y < a*x + b` through the possible positions of each break.
3. Solve for each piece's integer coefficients and check every sample.
4. Factor the coefficient matrix. Its rank is the fewest products
   `g(x) * h(y)` that sum to that polynomial, and each `h` becomes a
   prefix statistic. Pieces share equal statistics.
5. Test the candidate at distant pairs. Widen the window if it fails.

The minimum in step 4 applies to one piece with its cuts fixed. Lean does
not prove it.

## What Lean proves

One [theorem](../../verification/Prefixes.lean) covers sorted prefix
evaluation for every law of this form (`obs-1xd`). A certificate only has
to show that the cost equals its pieces at each integer pair. `bn-92gw`
assumed a valid sort and valid partitions; both are now proved. The
insertion result still needs the approved `Stable` law. Rust arithmetic
and the Rust evaluator are outside the proof.

## Results

The [protocol](bn-1vko/protocol.md) and [costs](bn-1vko/cases.tsv) were
committed before the search was written.

| Test | Result |
|---|---|
| Solvable frozen costs, first version | 11 of 13 |
| Solvable frozen costs, revised version | 13 of 13 |
| Negative cases, both versions | 4 of 4 |
| Fresh random costs, revised version | 52 certified, 1 refused, 47 no law |
| Cut moves that change a value | 35 of 35 refused |
| Cut moves that change nothing | 10 of 10 accepted |

The first version missed `reflected` and `magnitude` (`obs-1fm`). Both
costs vanish at `x = 0`, which hides the cut on that row. The revision
fits cuts on the rows with the most pieces. Those two cases informed the
fix, so they no longer count as held out.

Of the 52 certified random costs, only 14 have a cut (`obs-2vj`). The
others are single polynomials. Every accepted law agreed with enumeration.
The refused law also agreed on the tested arrays, so the proof step
appears to have been too weak. Many costs with no law branch on `x` alone
or have cuts that cross, which this grammar cannot express.

Searches read a median of 423 pairs in 0.2 ms. Each Lean check took a
median of 431 ms (`obs-xdb`).

## Run time

Median nanoseconds for per-element absolute distance on CPU 11, across
three runs (`obs-2rf`). The machine was busy, with a load average near 14.

| Elements | Discovered | `bn-92gw` template | Direct Rust loop |
|---:|---:|---:|---:|
| 16 | 1,086 | 205 | 107 |
| 64 | 4,240 | 861 | 1,569 |
| 256 | 16,935 | 3,756 | 24,707 |
| 1,024 | 69,153 | 15,633 | 406,885 |
| 4,096 | 313,500 | 86,725 | 6,427,267 |

The discovered evaluator is slower than the template at every size, by
3.6 to 5.3 times. It also loses to the direct loop at 64 elements and below.

## A discarded run

The second set of trials was started alongside a rebuild and used the
first version's binary. Its random results are kept as
[random-first.tsv](bn-1vko/random-first.tsv) and its mutations as
`mutations-first.tsv`. Its timings overlapped the build and were discarded.
Seeds 0 to 99 were therefore seen before the revised run; seeds 100 to 199
were not.

## What would change this

An accepted law that disagrees with enumeration, or a grammar term specific
to distance, would overturn the conclusion. Ordinary Tessera execution is
unchanged. `bn-29n3` tries this on ordinary programs with quadratic loops.

## Reproduce

```sh
cargo build --release --example prefix_trial
mise x lean@4.36.0 -- target/release/examples/prefix_trial cases notes/investigations/bn-1vko/cases.tsv
mise x lean@4.36.0 -- target/release/examples/prefix_trial random 100
mise x lean@4.36.0 -- target/release/examples/prefix_trial mutate notes/investigations/bn-1vko/cases.tsv
taskset -c 11 target/release/examples/prefix_trial time
mise x lean@4.36.0 -- cargo test --test prefixes -- --include-ignored
```

[Summary of all runs](bn-1vko/summary.txt)
