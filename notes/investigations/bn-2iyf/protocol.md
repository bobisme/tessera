# Do chunk summaries help real Tessera programs?

Rules fixed before the survey runs and before the reader is extended.
Follows [bn-1mnd](../bn-1mnd.md), whose survey was too weak to answer this.

## Questions

1. How many reductions in `stdlib` and `examples` can be split into chunks?
2. Can `tstat`'s statistics be split, for whole-number data?
3. Does splitting make a real calculation faster?

## Survey

A **reduction** is a graph step that reads a whole sequence and returns
something: a fold, `tryFold`, segmented fold, `sum` or `product`, a table of
frequencies, or the length of a filtered or split sequence. Every definition
that compiles is examined, with library files loaded as part of the library.
A reduction reached from several definitions counts once, by source position.
Tests and specifications without a body are excluded.

Each reduction gets one outcome:

* **found**: a summary and merge, tested and proved as in `bn-1mnd`
* **declined**: read, and the search gave up
* **unread**: the reader does not support it, with the operation named

It also gets one source: **data** if its sequence depends on the program's
arguments or on something it reads, or **fixed** if it is a literal in the
source. Only **data** reductions can count as a benefit.

Definitions that do not compile are listed by reason, never counted as "no
benefit".

## Change to the reader

A value that does not depend on the running state is an unknown fact about the
element. The proof then covers every value it could have. Maps and filters
before a reduction become part of its update step. The search itself may change
only for defects, and every change is listed below.

## tstat statistics

Count, sum, mean, population variance, minimum, maximum and range, on whole
numbers, written the natural way. Then the same per group, over records with a
key. Mean and variance divide only at the end, so the exact integers before the
division are what is merged. Median is included and should be declined.

## Speed

For one repository or `tstat` calculation, write the discovered summary and
merge as Tessera source and compare it with the original on the same data:
one chunk, then several in parallel. Report cases where it is slower.

## Decision

Propose a feature only if all hold:

* no accepted summary is wrong
* at least three **data** reductions, from at least two repository programs, are
  found, and at least one of them is more than a plain count or sum
* every whole-number `tstat` statistic except the median is found
* the chunked version is at least twice as fast on some realistic size

Otherwise record what is missing. Stop this direction if fewer than three
**data** reductions are found.

## Amendments

Made while building the reader, after seeing the repository's reductions:

* Repository cases were proved but not also run on random splits. Their facts,
  such as "this line contains ERROR", cannot be computed outside Tessera.
* A failed `tryFold` is read as "the state before the failing element, and which
  element failed". The error itself is recomputed from those.
* A table is read as one fold per key, if a step touches only the key taken from
  its element.
* `bn-1mnd/search.py` skipped starting values that are not literals instead of
  crashing, and `lean.py` gained names for element facts. Neither changes how
  shapes are searched.
* The speed results use a fixed Tessera (`bn-3o5e`). The results before the fix
  are kept in `results/speed-before.tsv`.
