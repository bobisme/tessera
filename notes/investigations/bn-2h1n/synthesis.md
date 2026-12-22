# Can Tessera produce parts of tstat from their properties?

Written before any of these parts exists. Each is attempted with `synth`
first and then written by hand. The point is to test synthesis on code a real
program needs, so the parts were chosen by `tstat`, not by what `synth` can do.

## 1. Quantile

For nonempty `xs` and `0 ≤ p ≤ 1`, with the type 7 rule:

* reordering `xs` does not change the answer
* `quantile(xs, 0)` is the minimum and `quantile(xs, 1)` is the maximum
* at `p = k / (n - 1)` the answer is the item at offset `k` of the sorted input
* between those points it is linear in `p`

Median is **not** a fresh test. `examples/specs/median.tes` already
synthesizes one. It is reported separately.

## 2. Mergeable summary

A summary of a chunk, `summarize`, and a function `merge`, such that

* `summarize(a ++ b) = merge(summarize(a), summarize(b))` for every split
* count, sum, minimum and maximum can be read from a summary
* so can the variance, up to a stated rounding error for `Real`

The author does **not** say which fields the summary needs. Finding the
missing one (a sum of squares or equivalent) is the test. On `Int` inputs the
equality is exact. On `Real` it is not, because addition is not associative.

## 3. Regression verdict

`verdict(before, after, tolerance)` is `Faster`, `Same` or `Slower`:

* swapping the runs turns `Faster` into `Slower` and leaves `Same` alone
* multiplying both runs by the same positive number changes nothing
* `verdict(x, x, t)` is `Same`
* raising `after` never moves the verdict towards `Faster`

These do not determine one rule: `Same` everywhere satisfies all four. A
useful result here is a question that tells the remaining rules apart.

## What to record for each

Whether `synth` can state the properties at all, whether it returns a program,
what it proves, lines and minutes for the properties and for the hand-written
version, and speed of both.

## Stop rule

If none of the three is synthesized, or stating the properties costs more than
writing the code in all three, record that as evidence against the current
approach on `bn-2gs6` before more synthesis research starts. An unsupported
property counts as a failure, with the missing feature filed as a gap.
