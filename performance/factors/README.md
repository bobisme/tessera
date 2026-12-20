# Learning a common factor from expanded formulas

Follow-up: [finding overlapping families](../groups/README.md) removes the need to group the training examples by hand.

Tessera recovered `(x−y)²` and `x²+3xy+y²` from two small collections of verified moment formulas. Trying both learned factors in either order solved **12 of 12** generated mixed-degree problems from those families within 13 observations. Neither learned factor worked on the six problems from a third family. A general polynomial fit recovered all 18 with 18 observations each.

## What the learner saw

Write `Sk` for the sum of the kth powers of the input. After normalization, the two entries in [book A](a.json) are:

```text
S0·S4 − 2 S1·S3 + S2·S2
S0·S6 − 2 S1·S5 + S2·S4
```

The learner gets these coefficients without the training expressions. Replace `Si·Sj` by `xⁱyʲ + xʲyⁱ` to get the symmetric interaction `H(x,y)`. A diagonal term contributes twice. The sum of `H` over ordered pairs is twice the original score. At `x=1` the two polynomials are:

```text
1 − 2t + 2t² − 2t³ + t⁴
1 − 2t + t² + t⁴ − 2t⁵ + t⁶
```

Their primitive polynomial GCD is `1 − 2t + t²`. Restoring the common total degree gives `x² − 2xy + y²`. Applying the same algorithm to [book B](b.json) gives `x² + 3xy + y²`. Neither factor was a complete training entry. The Rust implementation supplies the idea of looking for a homogeneous divisor. It learns the degree and coefficients. The experimenter grouped the examples into families.

## Using the result

```rust
let a = book_a.common_factor().unwrap();
let b = book_b.common_factor().unwrap();
let general = Factor::unit();
let search = Factor::discover_any(&[&a, &b, &general], 6, 24, |xs| {
    program.reference(xs).map(|v| v[0])
})?;
if let Some(fit) = search.fit {
    println!("factor: {:?}", fit.factor().coefficients());
    println!("quotient: {:?}", fit.quotient().collect::<Vec<_>>());
    if let Some(_plan) = fit.law.compile(&program) {
        let proof_source = fit.lean(&program)?;
        // Send proof_source to Lean before claiming certification.
    }
}
```

The [solver](../../src/indexed/laws/factor.rs) assumes a total degree bound, here six. A symmetric polynomial through degree six has 16 independent coefficients. Removing a quadratic factor leaves nine. The solver uses exact integer elimination to select independent input arrays before calling the oracle. It fits the quotient, expands the product and checks two additional arrays. Each distinct input is charged once across attempts. An insufficient budget or a nonintegral fit can leave the search without a conjecture.

`LawBook::common_factor()` requires at least two distinct normalized homogeneous shapes and a nonconstant symmetric divisor common to the whole book. Normalization can remove offsets and exponent strides. The result describes those normalized shapes. The search supports total degree through ten, bounded integer coefficients and checked elimination. It does not cluster mixed books or infer arbitrary mathematical concepts.

## Frozen comparison

The [protocol](protocol.md), [generator](draw.py), [runner](../../examples/factor_trial.rs) and books were frozen at `99320ca` before the [seed](seed.txt) was drawn. [A training sources](a.txt) · [A checks](a.tsv) · [B training sources](b.txt) · [B checks](b.tsv) · [18 expanded targets](first.txt) · [378 results](first.tsv).

| Search | Solved at 11 | Solved at 16 | Solved at 24 |
|---|---:|---:|---:|
| Earlier indexed pair search, either book | 0 | 0 | 0 |
| A alone | 6 | 6 | 6 |
| B alone | 6 | 6 | 6 |
| A then B, or B then A | 6 | 12 | 12 |
| Unit factor (general polynomial) | 0 | 0 | 18 |

With both factors, the first family tried took 11 observations per success and the second took 13. That totals 144 versus 216 for the general fit on the same twelve inputs. At budget 24, median search times on those twelve were 26.67 µs for A then B, 25.36 µs in reverse, and 58.29 µs for the general fit. On the six unseen-family cases, A then B spent 11 observations and a median 24.16 µs without finding a solution. The unit solver declines budgets below 18 before querying. These timings exclude book setup, proof checking and execution.

All 114 returned candidates passed; 264 attempts returned none. Lean checked 30 distinct proof files across the 18 targets. Each file proves the symmetric source interaction equals the proposed product, the moment identity for arbitrary integer lists and a checked-sum result conditional on prefix safety. The proofs cover the results, not the search procedure. Compilation still uses the original plan's arithmetic guards.

After the frozen trial, `discover_any` moved the shared cache into the public API and added a check against every cached answer. [Regression tests](../../tests/factors.rs) reproduce all 270 factor-arm decisions, formulas and query counts. Appending `Factor::unit()` recovered all 18 within budget 24 in those tests. This fallback was added after scoring and has no timing claim.

## Reproduce

```sh
cargo build --locked --release --example factor_trial
python performance/factors/draw.py 8768591106111781311 | cmp - performance/factors/first.txt
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/factor_trial \
  performance/factors/first.txt target/factor-proofs
cargo test --test factors
```

Use a fresh proof directory. For the original timing implementation, use revision `99320ca` with the generated input file from this revision.
