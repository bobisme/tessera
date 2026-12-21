# Can a formula be found from a family never seen? Rules fixed before the search was written

Earlier searches spend about one observation per unknown coefficient. The
law book saves observations only when it already holds the right pieces: it
solved 16 of 16 combinations of known formulas and 0 of 6 unrelated ones at
16 observations.

**Hypothesis.** Preferring the smallest integer coefficients that explain the
answers replaces the law book. One array of moderately large values gives an
answer with up to about 60 bits, so a few answers can determine many small
coefficients. No training data is used. Integer relation search by lattice
reduction is a known technique; its use here is what is being tested.

## Search space

Unchanged: `sum c(i,j) S(i) S(j)` with integer c, `i <= j`, `i + j <= 10`.
That is 36 unknowns. The search sees only an evaluation function.

A candidate is accepted when it correctly predicts the next answer before
that answer is requested.

*Amended before any scored draw:* with small inputs a wrong formula can match
one answer by luck. Correct predictions must therefore be able to separate
the remaining candidates by 20 bits in total. One large answer usually does.

The accepted formula must then match an
independent expansion of the source, and Lean must accept its proof.

## Families

[draw.py](draw.py) makes 12 cases from each family. None is used to train or
tune anything, and none was used in earlier trials.

* `trees`: random expressions
* `powers`: powers of sums, with large binomial coefficients
* `dense`: all monomials of degree 1 to 10, coefficients -2 to 2
* `scaled`: four monomials with three-digit coefficients
* `outside`: degree 11 or 12, where every answer in the space is wrong

The six earlier unrelated controls are scored separately as `controls`.
They are known to the author.

Seed 1 is for development. The scored seed is the first 16 hexadecimal digits
of the commit that contains the finished search. It is drawn once.

*Amended before the scored draw, after development on seed 1 only:*

* The Lean export names each distinct subexpression once. Coefficients
  spelled by doubling had made every `scaled` proof exceed Lean's recursion
  limit, so no arm could pass Lean on that family. This change affects
  every arm in the same way.
* [run.sh](run.sh) draws the cases, appends the six controls as the last six
  cases of [the composition run](../../../performance/composition/first.txt)
  and runs the trial. [summarize.py](summarize.py) makes the report.
  Lean 4.36.0 is pinned in `mise.toml`.
* "Held-out cases" in the decision means `trees`, `powers`, `dense` and
  `scaled`. The `short` search stopping early because its floating-point
  reduction runs out of precision counts as no formula.

Development results on seed 1 are in [dev-seed1](dev-seed1/summary.md).
They are not scored.

## Arms, on identical cases at budgets 6, 11, 16, 24 and 64

* `cold`: homogeneous interpolation, then general interpolation, no book
* `bookA`, `bookB`: the earlier law books with pair composition
* `short`: the new search, inputs up to 500 in magnitude
* `short9` and `short3`: the same search with inputs up to 9 and up to 3

The small-input arms show how much of any gain comes from large inputs.
An oracle error, such as overflow, counts as one observation.

## Report

Solved cases by family, arm and budget. Every wrong accepted formula. Search
time, including where the new search is slower. All rows are kept.

## Decision

Continue only if `short` solves more held-out cases at 11 observations than
the best earlier arm, no `outside` case yields an accepted formula, and every
accepted formula passes the source check and Lean.
