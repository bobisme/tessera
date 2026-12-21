# Finding pair formulas from unseen families by preferring small coefficients

**Scored once, decision met.** Case `case-3fy` (note `ann-swx`). The rules
are in [the protocol](bn-2vaf/protocol.md), fixed before the search was
written and amended once before the scored draw. Reviewed by a subagent in
the same session, not independently; see *Review* below.

The earlier searches spend about one observation per unknown coefficient.
A law book helps only when it already holds the right pieces. The new
[search](../../src/indexed/laws/shortest.rs) uses no book. It treats each
answer as one linear equation in the 36 unknown integer coefficients of
`sum c(i,j) S(i) S(j)`. It keeps the lattice of integer solutions reduced
and guesses the shortest one. The guess is accepted only after it has
correctly predicted answers that separate it from its rivals by 20 bits.

## Result

Seed `0x1670760f4ad2fb5e`, the first 16 hex digits of commit `1670760f`,
which contains the finished search. 12 cases from each family plus the six
earlier controls. Solved means that the expansion check and Lean both pass.

| family | cold | bookA | bookB | short | short9 | short3 |
|---|---|---|---|---|---|---|
| trees | 0/12 | 0/12 | 0/12 | 12/12 | 12/12 | 8/12 |
| powers | 4/12 | 4/12 | 4/12 | 12/12 | 12/12 | 1/12 |
| dense | 0/12 | 0/12 | 0/12 | 12/12 | 12/12 | 10/12 |
| scaled | 0/12 | 0/12 | 0/12 | 12/12 | 2/12 | 0/12 |
| outside | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| controls | 0/6 | 0/6 | 0/6 | 6/6 | 6/6 | 6/6 |

*Solved at 11 observations.* All budgets are in
[the summary](bn-2vaf/scored/summary.md). Raw rows are in
[results.tsv](bn-2vaf/scored/results.tsv).

The decision's three conditions:

1. At 11 observations `short` solves 48 of 48 held-out cases. The best
   earlier arm solves 4. At 6 observations `short` solves 39 and the best
   earlier arm solves 1.
2. No `outside` case yields an accepted `short` formula.
3. Every accepted `short` formula passes the expansion check and Lean.

At 64 observations every arm except `short3` solves all 48 held-out cases,
so the gain is in observations, not reach. At budget 64, accepted `short`
runs used a median of 3 observations (at most 9) and rejected a median of
1 guess. The earlier arms' accepted runs used a median of 45. See
[the audit](bn-2vaf/scored/audit.md).

## What it costs

* **Time.** The median `short` search took 8.2 ms against 26 µs for
  `cold`, about 300 times slower, with a maximum of 55 ms. The lattice
  reduction is plain floating-point LLL on a 37-dimensional basis and has
  not been tuned.
* **Large inputs.** `short` asks about arrays with entries up to 47 at
  first, then up to 500 as room allows, so each answer carries up to 56
  bits. Inputs up to 9 (`short9`) keep most of the gain. Inputs up to 3
  (`short3`) lose it and are unsafe; see below.
* **Precision.** On `outside` cases `short` stops after 26 to 34
  observations because the lattice update fails. In one traced development
  case this happened when basis entries reached 81 bits and the weighted
  reduction ran out of scale. The scored rows do not record which failure
  stopped each run. Stopping counts as no formula, which is the right
  answer here, but it is a limit of the arithmetic, not a proof that no
  formula exists.

## Every wrong accepted formula comes from `short3`

All 73 failed checks are `short3` rows: 33 `outside`, 24 `scaled`, 8 `dense`,
4 `powers` and 4 `trees`. Of the 29 distinct wrong formulas, 26 agree with
their source on every array of two or three integers from -3 to 3. That is
every array `short3` can ask about, so no rule for when to accept could have
caught them. The other 3 are real misses. The evidence count is a
heuristic: it adds the bits of the largest residual among the basis rows.
So a close rival, possibly the true formula, can agree with the guess on
an input that still earns bits. With small answers the 20 bits come from
many weak predictions. Development seed 1 shows the same
pattern (23 of 30). `short` and `short9` accepted no wrong formula on either
seed.

## What changed to get here

* **The search had stopped after one observation.** The reduction measured
  each row with a truncated, so nonlinear, extra column. Size reduction then
  could not settle, and the stored Gram–Schmidt data stopped describing the
  rows. The measure is now linear, and the row is reorthogonalized after
  size reduction.
* **No `scaled` case could pass Lean in any arm.** Coefficients are spelled
  by doubling, so the Lean export wrote one `let` per copy, about 25 000 per
  case, and hit the recursion limit. The export now names each distinct
  subexpression once ([evidence.rs](../../src/indexed/laws/evidence.rs)).
  This affects every arm alike. Existing law tests, including Lean, pass.
* Lean 4.36.0 is pinned in `mise.toml`. [run.sh](bn-2vaf/run.sh),
  [summarize.py](bn-2vaf/summarize.py) and [audit.py](bn-2vaf/audit.py)
  reproduce the run.

Both fixes and the protocol amendment were made after seeing development
seed 1 and before drawing the scored seed.

## Limits

* The space is fixed: pair formulas of degree at most 10. `outside` tests
  only degree 11 and 12.
* The families were written by the previous agent and known before the
  draw. "Held out" means that no case was used to tune the search. The
  search uses no training data at all.
* Accepting the shortest consistent vector is an Occam bet. Correctness
  comes from the expansion check and Lean, not from the search.
* `report check` and `report submit` are not installed on this machine, so
  this report has not been checked or submitted.

## Review

A subagent in the same session reviewed it, so this is not independent
review. It found these hold:

* Every basis change is unimodular, so reduction keeps exactly the integer
  solutions. Removing the one broken row is correct whatever its residual.
  Untested beyond the argument; the unit test checks only one small case.
* A formula is accepted only after correct predictions of answers it had
  not yet absorbed. Asking for the answer before comparing is equivalent to
  predicting first, because the guess is fixed beforehand.
* The Lean export's sharing is a sound renaming.
* The numbers in this report match `results.tsv`.
* The audit parser matches Python's evaluation on all 66 scored sources.

Latent issues it found, which do not affect these results, are tracked
separately: a failed checked update can leave a half-changed row; an empty
basis would panic; stop causes are not recorded; and `audit.py` treats
unknown tokens as `x[j]`.
