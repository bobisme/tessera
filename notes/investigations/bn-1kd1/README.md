# Do written tests catch real bugs?

Tests `tessera test --mutate --write` (`bn-1gbz`) on bugs that other projects really had. Bone: `bn-1kd1`.

## Result

Both marks are missed once catches unrelated to the upstream bug are removed.

| 31 real bugs that the project's own tests missed | Mark | Caught by the scoring rule | About the actual bug | Random functions, same number | Same functions, random inputs |
|---|---|---|---|---|---|
| Guard: write tests from the correct code, then put the bug back | one third | 10 (32%) | **9 (29%)** | 3.7 | 8.0 |
| Expose: write tests from the buggy code; does one record an answer that the fixed code contradicts? | one quarter | 9 (29%) | **7 (23%)** | 3.7 | 7.1 |

- The mark of 1.5 times the control is met as it was defined, with random functions. But when random inputs go to the same functions that the written tests use, the ratio is only about 1.25 before exclusions. The reviewer added that comparison after the results (30 seeds). So most of the gain comes from which function is tested, and little from the search for an input.
- Five times as many random tests of random functions catch 11.5 and 9.25. That is understated: where no test was written (3 guard and 6 expose bugs) the control also gets none.
- An exposed bug is visible only to someone who reads the test and sees that its answer is wrong. That was not measured. The runs from buggy code wrote 191 tests.

Excluded, after independent review:
- `scrapy-1`, both directions: the bug is `None` in the list of domains; the tests use a URL entry, which the same commit also changed.
- `youtube-dl-7`, expose: the input has no escaped quote. The fixed port stops with an error only because `slice(1, 0)` does, where Python's `v[1:-1]` does not.

The decision rules in the bone cover neither outcome exactly. Decision: describe `--write` as protection against later changes and a way to close mutation gaps, not as a way to find bugs, and stop improving its input search for that purpose.

## Method

The marks were set in the bone before any result, and the briefs, scorer and ports were committed before the run. There was one scoring run.

- This repository's history holds one real behaviour fix in Tessera code, so the bugs come from BugsInPy and Defects4J. Agents walked each project in ID order and logged every skip (`ports/*-log.md`). They were not told the purpose, but all four guessed it. They ported 32 fixes; I compared each with the upstream patch.
- `tqdm-2` was dropped because its existing tests catch the bug.
- Control: the same number of recorded answers, for random typed functions of the file on random inputs from the same generator, averaged over 20 seeds. It is applied by `control-hook.patch`, which is not in the product.
- A test that does not compile on the other version, because the fix renamed or retyped a function, is not counted as a catch. This was decided after reading the first 8 ports and before scoring. It affects the control too, up to 59% of its tests for `lang-10`, and it made `cli-1` impossible to catch when guarding.

## Correction

`score.py` kept one status per test table, so it could miss that existing tests catch a bug. The real set was not affected. In the planted set 9 bugs were wrongly kept. `confirm.py` uses the exit status of the ordinary test command and reruns every catch alone: all 19 real catches by the scoring rule hold.

Planted bugs of `bn-35wq`, corrected: ordinary tests written by an agent missed 10 of 48 (one, `stats-1`, never compiled). Guard catches 1 of the 10 and expose 2. This set decides nothing.

## Limits

- Ports are not the original programs. They are small and pure; bugs in large functions, I/O and recursive code were skipped.
- Upstream tests were capped at 25 cases, so some of those left out might have caught a bug.
- 31 bugs from 8 projects, so a difference of one or two bugs means little.
- The author of the feature ran and scored this trial. An independent agent then reran all 31 bugs, got the same counts, and corrected the conclusion.

`python3 confirm.py results.json` needs the ports and planted pairs in the paths named at its top.
