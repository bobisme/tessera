# Discovering homogeneous pair scores

At 16 observations, a new interpolation rule solved **five of six** previously seen exam cases and **ten of sixteen** new coefficient combinations. The original whole-template search solved none at that budget. An empty book forced to try the new rule matched the trained strategy. The gain comes from the interpolation algorithm; these results give no evidence of an additional training advantage.

## Where the observations go

`LawBook::discover_structured` measures how many stored shapes have a common total degree within each shape. Five of the [six frozen templates](../laws/book.json) do. With at least two such shapes and a strict majority, the search tries homogeneity first. `discover_homogeneous_first` exposes the same rule unconditionally for comparison. The original `discover` API remains available.

The [algorithm](../../src/indexed/laws/homogeneous.rs) probes whether doubling both readings multiplies the score by `2^d`. That suggests a degree `d` between 1 and 10. Write `H(x,y) = F([x,y]) − F([x]) − F([y])` for the interaction after removing self contributions. For homogeneous pair scores it suffices to recover `P(t) = H(1,t)`. Symmetry gives `P(t) = t^d P(1/t)` for nonzero `t`. In particular the coefficients read the same forwards and backwards.

For degree eight this leaves only five coefficients. Interpolate at `0,1,2,3,4`. For each node `i`, multiply `(t−j)(1−jt)` across the other nodes `j`, then divide by the product's value at `i`. Each factor vanishes at the other node and its reciprocal when defined. For odd degree, include `1+t` before normalization. Combine these basis polynomials with the observed interactions using exact fractions. Half the middle coefficient gives the square term for even degrees.

The degree probe is fallible. The search checks the candidate against the cached readings and six probes, then falls back to the earlier methods within the same budget. The [judge](../../examples/law_trial.rs) requires independent source expansion, Lean proof and ordered execution agreement. Lean checks the resulting identity; the interpolation algorithm is outside that proof.

## Measurements

The [protocol](protocol.md), [generator](draw.py) and code were frozen at `07c006e`. [Seed](seed.txt) · [Generated programs](first.txt) · [Fresh timings](first.tsv) · [Earlier exam replay](replay.tsv). This replay is retrospective. The generated tasks use known polynomial families. The original [blind scores](../laws/blind.tsv) are unchanged.

| Cases | Solved at 16: cold / templates / forced / structural | Observations at 64: cold / structural | Median search µs at 64: cold / structural |
|---|---|---|---|
| Earlier six | 0 / 0 / 5 / 5 | 260 / 108 | 18.27 / 3.56 |
| Ten fresh homogeneous | 0 / 0 / 10 / 10 | 352 / 104 | 28.92 / 7.26 |
| Six fresh mixed | 0 / 0 / 0 / 0 | 254 / 254 | 48.00 / 70.11 |

All four arms solved every case at 64 observations. The 16 fresh cases required 606 observations with cold search and 358 with structural search. Median discovery time fell from 30.18 to 9.47 µs. The mixed-degree regression matters: the forced control took 52.64 µs at the median, and the trained strategy also paid for failed template attempts. All 22 source-specific Lean exports passed, taking 831–2,089 ms each. Identical proofs were checked once per task.

```sh
cargo build --release --locked --example law_trial
python performance/structure/draw.py 17597960436267897913 | cmp - performance/structure/first.txt
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial structure \
  performance/structure/first.txt target/structure-first performance/laws/book.json
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial structure \
  performance/laws/blind.txt target/structure-replay performance/laws/book.json
```
