# Deriving per-element scores from insertion behavior

**Final.** Case `case-pgq`, conclusion `concl-2ic`. Validated by
self-review in the same session (`rev-1tf`).

The [experimental Rust API](../../src/indexed/gaps/interactions.rs) takes
one explicit law and the cost of a pair, expressed as rates over distance.
For absolute distance, the entire specification is:

```rust
let plan = InteractionLaw::Stable.synthesize(&[(0, 1)])?.unwrap();
```

For `[7, -2, 7, 3]`, `plan.contributions` gives `[13, 23, 13, 13]` and
`plan.total` gives `31`. Each pair contributes to two positions and once
to the total. No reference loop or per-instance proof is required.

## What the caller approves

`Stable` says empty and singleton scores are zero and the interaction of
two insertions is independent of the other elements. Write `F(x:A)` for
the score after prepending x. Then

    F(x:y:A) − F(y:A) − F(x:A) + F(A) = F([x,y]).

Removing y therefore reduces the marginal of x by exactly the pair
score. Induction gives a sum over positions, including duplicates.
Repeating the argument gives the unordered total for symmetric costs.
Symmetry follows from the distance specification. The proof needs no
separate permutation axiom for F.

The [Lean proof](../../verification/Interactions.lean) also shows why the
law matters: a unit cost on arrays of length three vanishes on every
pair and violates the law (`obs-fsu`). `Unspecified` abstains.

## What Tessera derives

Each band sets the absolute slope from a given distance onward. Cost
starts at zero. Subtracting successive slopes gives weights on positive
parts. For `[(0,1),(3,0)]` this gives `d − max(d−3,0)`, capped at three.
For a threshold t, all readings below `x−t` contribute
`(x−t) × count − sum`. Reflecting the values gives the other direction.
The plan sorts indices once and restores results to input order.
With k slope changes this takes O(n log n + kn) time and O(n) extra space.
These are operation bounds; this trial measured no wall-time speedup.

Lean 4.36 checked generated total and contribution identities for absolute
distance, capped distance and zero (`obs-1zp`). The first export supplied
an unused addition lemma for a single term; specializing that proof fixed
the warning-as-error failure. [Tests](../../tests/interactions.rs) compared
both outputs to direct enumeration on all 1,093 arrays of lengths zero
through six over `{-4,0,2}` per cost. They also checked extreme i64 values
and rejection of overflowing i128 predictions (`obs-38y`).

The proof assumes valid permutations and partitions. Rust execution and
checked overflow are outside the proof. The search strategy was supplied
by hand. This API leaves ordinary Tessera execution unchanged. A failed
certificate or disagreement under the law would reopen the result.
`bn-1vko` asks whether search can discover the partitions and sufficient
statistics without a supplied sweep template.

## Reproduce

```sh
cargo run -q --example interaction
cargo run -q --example interaction -- --lean | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
mise x lean@4.36.0 -- cargo test --test gaps --test interactions -- --include-ignored --nocapture
```
