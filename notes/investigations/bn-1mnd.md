# Can Tessera discover how to split a calculation into chunks?

**Final.** Case `case-2xi`, conclusion `concl-p73`, validated by `rev-c48`. A
separate agent reviewed the first version and asked for corrections, which are
made here. It has not re-read this version. Covers `bn-1mnd`.

**Yes for most of the small integer calculations tested. Whether real programs
would benefit is still unknown.** Given only an ordinary fold, the search worked out what each
chunk must remember and how to merge two chunks. On 24 unseen calculations it
solved 11 of the 16 that have a small summary, each with a Lean proof. It
accepted nothing wrong, and returned nothing for the 8 that have no small
summary (`obs-ti4`).

Under the [rules fixed in advance](bn-1mnd/protocol.md) this is a **partial**
result: they also required one real repository program to benefit, and the
prototype could not read any fold in the repository.

## What it discovers

The author writes only the calculation. For example, case 11 is the largest
fall from an earlier peak, and its program keeps the peak and the worst fall.
The search found that a chunk must also keep its **lowest** value, which the
program never mentions: the worst fall may start in one chunk and end in the
next. Other quantities it found that are missing from the source:

| Case | Calculation | Found |
|---|---|---|
| 06 | Sum of daily closing balances | The number of days |
| 20 | Battery charge clamped to 0–100 | The chunk's own lower and upper limits |
| 23 | Ordered view, cart, order triples | Counts of the partial sequences |

## Results

| Set | Has a small summary | Found and proved | No small summary | Declined |
|---|---:|---:|---:|---:|
| Development (mine, not evidence) | 26 | 24 | 4 | 4 |
| Held out (another agent's) | 16 | 11 | 8 | 8 |

For the 11 found cases, search took 66 ms at the median and 241 ms at most, and
Lean took 0.6 s at the median and 10.4 s at most.

Four of the 11 summaries were as small as the case author's best. The others
kept one to four extra values, such as 6 where 2 are enough in case 07.

**Declining says little.** It is not a proof that no summary exists, and the
reasons given do not separate the two groups: solvable case 08 stops for the
same reason as unsolvable 02, 05, 13 and 19. Two of the 8, cases 15 and 24, use
maps, so my reader refused them and the search never ran. The five solvable
misses:

| Case | Why it was missed |
|---|---|
| 03 Variance, rounded down | My reader refused the final division by the count. The sums themselves are within reach |
| 08 Second highest distinct value | Compares one state value with several chunk values |
| 09 Unmet demand | Needs a limit form the search cannot combine |
| 10 Interior peaks | One-element chunks need a different shape. Known before scoring |
| 18 Hash modulo 1,000,003 | No modular arithmetic |

## How it works

A chunk is treated as a function from the state arriving on its left to the
state leaving on its right. The search writes one update as a shape that
depends on the incoming state, filled in with numbers that depend only on the
chunk. It composes the shape with another update and generalises any number
that changed. When the shape stops growing, those numbers are the summary, and
composing two shapes gives the merge.

There is no list of statistics or merges. The supplied knowledge is
arithmetic: polynomials, maxima and minima of linear forms, comparisons,
equality, true/false state and small counters. The Z3 solver helps rewrite
conditions, but nothing depends on trusting it, because Lean checks the result.

Building merges by composing functions is known work, as is this kind of
closure for polynomial automata. I did not do a literature review, so I make no
claim that the combination is new.

## How far to trust it

* **The proofs carry the result.** They cover any number of chunks of any
  length, merged in any grouping, and use only Lean's three standard axioms.
* **Random splits are a weak check.** I damaged each of 46 merge formulas in
  turn. Two-chunk splits caught 19, and the proof failed for all 46 (`obs-23w`).
  Most damage shows only with three or more chunks: with those, the reviewer's
  own test caught 45. The last one, `07.p4`, affects only a state the program
  never reaches, so it would not give a wrong answer.
* **Translation is tested, not proved.** Python turns Tessera's typed graph
  into the Lean source. Each case also matched `tessera run` on 2,000 splits.
* **Integers are unbounded in the proof.** Tessera's are 64-bit and checked. A
  chunk can overflow where the original does not. For example, reading digits
  into a number makes each chunk keep a power of ten, which overflows after 19
  digits even if they are all zero. A real implementation needs a fallback.
* **Real numbers are not covered.** Splitting changes their rounding.
* **Changes after opening the cases.** My test wrapper had assumed the parameter
  was called `xs`. After review I added the theorem for any grouping. The
  search has not changed since the freeze.
* **Order of events.** The held-out programs were compiled to graphs about two
  minutes before the freeze was committed. The search was last edited before
  both, but the record is less strict than the rules asked for.
* The case author was another agent, told what "mergeable" means but not the
  method. Its cases may still resemble textbook problems.

## What the repository survey shows

Very little. Of 814 definitions in `stdlib` and `examples`, 526 failed to
compile in the exporter, 235 of them because it loaded library files outside
their package. Of the rest, 59 contain a fold, and the prototype could read none
of them. Most take several inputs; others fold over events or JSON, or run a
fold inside another loop (`obs-1ha`).

The survey also looked only for folds. Programs that count or sum with array
operations, such as `examples/log-filter.tes`, were not examined and may be
better candidates.

## Recommendation

Do not add a language feature yet. The next test should come from `tstat`:
count, sum, mean, variance, minimum and maximum per group, over records. That
needs a reader for records and whole-array operations such as `sum`, and a
decision about `Real` rounding. Stop if `tstat` never needs to process a file
in chunks.

A wrong accepted merge, or a proof that depends on a mistranslated program,
would overturn this result.

## Reproduce

```sh
git apply notes/investigations/bn-1mnd/export.patch   # on 91408c8c59cb
MERGE_FILES=files.txt MERGE_OUT=graphs.jsonl cargo test --release --lib export_graphs -- --ignored
cd notes/investigations/bn-1mnd
mise x lean@4.36.0 -- python trial.py graphs.jsonl results/heldout --main
mise x lean@4.36.0 -- python audit.py graphs.jsonl results/heldout
```

`files.txt` lists program paths, one per line. `trial.py` expects a `tessera`
binary at the path set in `TESSERA`. It needs the `z3` Python module.
