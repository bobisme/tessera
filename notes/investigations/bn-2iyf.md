# Do chunk summaries help real Tessera programs?

**Final.** Case `case-1zk`, conclusion `concl-1mn`, validated by `rev-1oa`. A
separate agent reviewed the first version. Its corrections are made here, but it
has not re-read this version or the fixes. Covers `bn-2iyf`.

**Only in simple ways, and not for `tstat`.** 26 of the 38 distinct reductions
over real data that the prototype could read can be split into chunks, each with
a Lean proof (`obs-1ee`). All 26 are counts, sums, per-key totals, or "stop at the
first invalid item". None needed the kind of discovery that
[bn-1mnd](bn-1mnd.md) showed is possible.

`tstat` was written while this work was under way. It reports a median for each
group, so it collects and sorts every value. No fixed-size summary replaces that.

The result passes every condition [fixed in advance](bn-2iyf/protocol.md) for
proposing a feature. I recommend against one, because those conditions were too
easy: they never asked whether an author would need help.

## What the repository contains

| Reductions over real data | Found | Not found |
|---|---:|---:|
| Counts | 17 | |
| Sums | 5 | |
| Per-key counts and sums | 2 | |
| Stop at the first invalid item | 2 | |
| Read, but no summary found | | 4 |
| Not readable by the prototype | | 8 |

About half of the counts are near copies of one log-filter example. One of the
two "first invalid item" cases always reads exactly four items, and one per-key
count is a built-in that I modelled by hand.

The four declined are a replicated register, an order state machine, and two
number parsers. The register has no fixed-size summary: whether a chunk fails
depends on every record version in it, not a fixed number of them. The
reviewer agreed with that argument, but nobody proved it.

The survey has large gaps. It read 430 of 829 definitions. About 50 of the 399
it could not read mention a reduction; 14 of those are array programs, mostly
model training on `Real` numbers. Others are complete small programs without a
type signature, such as `day1.tes` and `trends.tes`. It also left out `foldWhile`,
which appears at six places and also stops early.

## Whole-number versions of the tstat statistics

The real `tstat` uses `Real` values, which the prototype does not support. These
are programs I wrote before it existed.

| Statistic, on whole numbers | Result |
|---|---|
| Sum, minimum, maximum, range | Found |
| Mean and variance, from count, sum and sum of squares | Found |
| All of the above per group, in one table | Found, one key at a time |
| Library `mean` and `variance` | `sum` found for integers. `variance` is unread: it subtracts a `Real` mean |
| Median | Not a fold: it sorts everything |

For variance, using sums of squares was my choice, so
the search did not discover it. Count alone is `length`, which needs no search.

## Speed

With 20 groups, splitting a million rows is 2.3 times faster (`obs-3no`).

Per-group statistics on CPU, median wall time, in the interpreter. "Original" is
one fold; "chunked" uses the found merge with `parMap`. Times include reading the
input. All chunked answers matched, including key order.

| Rows | Groups | Reading input | Original | Best chunked |
|---:|---:|---:|---:|---:|
| 3,000 | 13 | 22 ms | 27 ms | 24 ms |
| 100,000 | 20 | 83 ms | 213 ms | 98 ms |
| 1,000,000 | 20 | 596 ms | 1,870 ms | 801 ms |
| 100,000 | 20,000 | 86 ms | 299 ms | 296 ms |

The best results used 16 chunks for 20 groups and 2 for 20,000. The million-row
run used about 3 cores on average and 29% more CPU time in total. With many groups, splitting does not help. The machine had 64 threads and
a load near 30.

**These times include a fix.** Tessera turned off its table optimizations inside
`parMap`, so each insert copied the whole table. Two chunks with 20,000 groups
took 19.3 s before the fix and 0.30 s after (`bn-3o5e`). That fix helps any
program that builds a table in `parMap`, whatever happens to this research.

## How far to trust it

* **The proofs cover unknown facts.** Anything that does not depend on the
  running state, such as "this line contains ERROR", is treated as an arbitrary
  value. The proof holds for every value it could have.
* **Translation is not proved.** Python turns the typed graph into Lean. I did
  not test each repository case on random splits, as `bn-1mnd` did. Only the
  per-group program was run both ways.
* **Failures are partly outside the proof.** Integers are unbounded there, so
  overflow is not covered. Neither is a failing helper, such as an index out of
  range: with chunks, a different failure could be reported first.
* **Tables are proved one key at a time.** Merging in chunk order also keeps
  first-seen key order. That was tested, not proved.
* **My reader had four mistakes that could prove the wrong fold.** The reviewer
  found them with hand-built examples. No result here depended on them. They are
  fixed, and `cases/traps.tes` keeps the examples. There may be others.
* The first version also proved the `ingestion-report` totals from an empty
  table, when the real one may already have entries. Its proof now allows any
  starting table.

## Recommendation

Stop this direction and add no language feature. The merges real programs need
are a few lines that an author can write directly.

Resume if a real program needs a merge that is hard to write by hand, or streams
data too large to keep in memory. The first step would then be a command that
prints the merge and its proof for the author to approve, with no new syntax.
Decimal sums would also need a rule for rounding.

## Reproduce

```sh
git apply notes/investigations/bn-2iyf/export.patch
MERGE_FILES=files.txt MERGE_OUT=graphs.jsonl cargo test --release --lib export_graphs -- --ignored
cd notes/investigations/bn-2iyf
mise x lean@4.36.0 -- python run.py graphs.jsonl results/repository
python speed.py TESSERA cases/chunked.tes DATA_DIR
```

`files.txt` is the output of `git ls-files 'stdlib/*.tes' 'examples/*.tes'`. It
needs the `z3` Python module.
