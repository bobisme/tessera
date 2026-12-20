# Finding overlapping families of laws

Follow-up: [preparing the interpolation systems](../prepared/README.md) reduces the cost of testing multiple factors and measures when setup pays off.

`LawBook::factor_families()` finds shared factors in a mixed library. In a controlled test it recovered both [previously hand-grouped factors](../factors/README.md). Adding two verified examples from a third family let it solve six more problems within 16 observations. Adding two other examples left the score unchanged.

## What changed

The [implementation](../../src/indexed/laws/factor/families.rs) takes normalized moment coefficients. It splits each symmetric interaction into homogeneous components, removes monomial weights and computes the polynomial GCD across the components. A factor must divide **every** component of the law. The algorithm then takes GCDs between pairs of laws and finds every law supporting each candidate. Proportional copies count once.

Groups can overlap. For example, in the [recorded membership lists](mining.txt), entry 9 belongs to both the `(x−y)²` group and the `x⁴+y⁴` group. The learner keeps symmetric divisors supported by at least two distinct shapes. It ranks them by `(support − 1) × floor(degree/2)`, breaking ties by support and then coefficients. This is a heuristic for reuse, not a learned estimate of search time. Pairwise GCDs need not enumerate all shared subfactors. Bounded arithmetic can also omit a suggestion.

```rust
let groups = book.factor_families();
let unit = Factor::unit();
let factors = groups.iter()
    .map(|g| &g.factor)
    .filter(|f| f.coefficients().len() <= 7) // total degree at most six
    .chain([&unit]) // optional general fallback
    .collect::<Vec<_>>();
let result = Factor::discover_any(&factors, 6, 24, oracle)?;
```

The fit still requires independent source verification. The [judge](../../examples/factor_trial.rs) checks the source expansion, runs Lean on the learned product and moment identity, and compares the guarded plan with ordered execution.

## Does the content of the library matter?

We pooled 16 entries from four earlier books, sorted by serialized shape. No single divisor explained the whole book. Mining found seven overlapping groups. The equal-size control added [earlier cases](../factors/first.txt) 1 and 7, increasing support for existing groups. Adding cases 13 and 14 instead produced an eighth group with factor `x²+xy+y²`, ranked sixth. Both examples have mixed degrees.

The [protocol](protocol.md), [generator](draw.py) and judge were frozen at `bd744ae` before the [seed](seed.txt) was drawn. Six [inputs](first.txt) per family use a quadratic factor `x²+mxy+y²` and a new mixed-degree residual. Family labels are used only to generate and score targets. Cases 2 and 5 give the same formula; all 24 attempts per arm were retained. None of the 23 distinct formulas appeared in the previous factor trial.

| Search | Solved at 11 | At 16 | At 24 |
|---|---:|---:|---:|
| Hand-grouped A and B | 6 | 12 | 12 |
| General polynomial only | 0 | 0 | 24 |
| Pooled 16 | 6 | 12 | 12 |
| Pooled + two familiar examples | 6 | 12 | 12 |
| Pooled + two third-family examples | 6 | 18 | 18 |
| Highest-ranked factor only | 6 | 6 | 6 |
| All eight factors, then general fit | 6 | 18 | 24 |

At 16 observations, the eight-factor search solved all cases with `m = −2, 3, 1` in 11, 13 and 13 observations respectively. It missed every case with `m = 5`, which was absent from training. The highest-ranked factor covered only `m = −2`. The algorithm discovers relationships within a supplied class of polynomial factors; these generated tasks do not establish open-ended concept discovery.

### Cost of trying more factors

At budget 24 the combined search used 330 observations versus 432 for the general solver alone. Median search time increased from 66.56 to 73.51 µs overall. The main regression was on the unseen family, where trying all eight factors before falling back took 151.37 µs versus 71.16 µs. On the first family the same strategy took 24.17 µs versus 60.49 µs. One-time group discovery took 178–260 µs. Search timings exclude mining, proofs and execution.

The [504 rows](first.tsv) include 222 successful results and 282 abstentions. There were no source mismatches or failed proofs. Lean accepted 42 proof files, with identical text reused within each task. Lean certifies the resulting identities; group selection and ranking remain untrusted.

## Reproduce

```sh
cargo build --locked --release --example factor_trial
python performance/groups/draw.py 12073597004446903294 | cmp - performance/groups/first.txt
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/groups/first.txt target/group-proofs groups
cargo test --test factors
```

Use a fresh proof directory. The runner writes TSV to stdout and group memberships and setup times to stderr.
