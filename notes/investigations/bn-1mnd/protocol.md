# Can Tessera discover how to split a calculation into chunks?

Rules fixed before any search code exists and before the held-out cases are
read. Later changes are listed at the end with the reason.

## Question

Given only an ordinary calculation `f` over a sequence, find

* `summary(xs)`, a fixed number of values for one chunk,
* `merge(a, b)`, and
* `answer(s)`,

so that `answer(merge(summary(a), summary(b))) = f(a ++ b)` for every `a`
and `b`. The author writes nothing except `f`.

## Method to be tested

Take the update step of `f` as a function of its running state. Start with
the output. Ask what it depends on after one more element, add those
quantities, and repeat until nothing new appears. A chunk is then the
combined effect of its elements on those quantities, and merging is
composition. If new quantities keep appearing up to a fixed limit, decline.

The search holds **no list of known statistics or merges**. It does hold the
kinds of arithmetic it can reason about, and the report must name them.

This closure method is known for polynomial and weighted automata. The test
is whether it works on ordinary Tessera programs, with small summaries and
proofs, and no help from the author.

## Cases

* **Development:** written by me, visible throughout. Never counted as evidence.
* **Repository:** every fold in `stdlib` and `examples` outside tests whose
  input is a sequence, collected by a rule and not chosen by hand. These show
  whether real programs benefit.
* **Held out:** 24 calculations by a separate agent that is told what a
  mergeable calculation is, but not the method or its limits. At least six
  should have no small fixed-size summary. I commit the file unread, by hash,
  and score it once after the search is committed.

## Scoring

Each case ends as one of:

* **found**: a summary and merge that pass every check below
* **declined**: a stated reason, and no summary
* **wrong**: an accepted summary that fails any check

Checks for an accepted answer:

1. Agrees with the original program, run by `tessera`, on 2,000 random splits,
   including empty and single-element chunks.
2. Lean accepts a proof, for all integer lists, that the merged answer equals
   the original calculation.
3. The number of values kept does not grow with the input.

Report the number of values kept. A correct but larger summary than needed is
still **found**, with the smallest known size beside it.

Overflow is outside the exact-integer claim. Splitting can change when a
checked operation fails, so record it separately. `Real` cases are counted as
declined unless a rounding bound is proved.

## Decision

Continue towards a language feature only if all hold:

* no **wrong** answer in any set
* at least half of the held-out cases that have a small summary are found
* at least one found case needs a quantity that is absent from its source
* at least one repository program outside tests gains a merge

Stop if any answer is wrong because of the method rather than a slip in the
code, or if fewer than a quarter of the solvable held-out cases are found.
Anything between is reported as partial, with the failed cases grouped by
cause.

## Amendments

Made before the held-out file was opened:

* A summary that passes the splits but whose proof Lean does not accept within
  120 seconds is **unproved**, and counts as not found.
* A crash counts as not found.
* The method grew during development from two batches of my own cases: facts
  that hold in every reachable state, counters with few values, and thresholds
  a constant apart. Known misses at the freeze: `peaks`, which needs a
  different shape for one-element chunks, and the proof for `second-largest`.
