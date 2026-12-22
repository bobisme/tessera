# Inputs that show what a surviving change does (bn-12f3)

The pass marks and the hand sorting of the known cases were written on the bone before any search ran.

| | Known cases | Unseen modules |
| --- | --- | --- |
| Surviving changes | 20 | 12 |
| Truly different | 13 | 8 |
| Found by the search | 12 | 8 |
| Harmless | 7 | 4 |
| Wrongly reported as different | 0 | 0 |
| Found by 20 other seeds of the existing properties | 0 of the 18 tried | 0 |
| Added or total time | about 3 s added | 5.6 s in total, 4.8 s of it in `wrap` |

Every reported input was confirmed by editing the operator in the source text and running both versions (`confirm.py`; the one in `tstat` by a separate script).

- **Corrected check.** The first `confirm.py` compared error messages that held the names of two different files, so it could not fail, and six `csv` probes did not even compile. The present one asserts the original answer: that must pass on the source and fail at run time on the edited source. All 19 inputs in single files pass it, and the separate check of `tstat` was sound. `bn-1gbz` found the mistake.
- **Who sorted them.** I sorted the known cases, by reading. An agent that was not told the purpose wrote the unseen modules and their tests. Another agent sorted those 12 changes without access to the search.
- **Changes after the first run.** The first version found 9 of 13. One round of fixes added the program's Real constants, variations of inputs that came close, and a search through callers.
- **Change after the freeze.** The first run on `wrap.tes` did not finish: widths near 2^63 ran each input to the work limit. The search now allows the original 50,000 steps and stops after 200 slow inputs. No search result for the unseen modules had been seen by then.
- **Miss.** `stats.tes:39` differs only by rounding, when `high ÷ 2 - low ÷ 2` is exactly 8e307.
- **Seeds.** One textual edit (`csv.tes:202`, `and` to `or`) fails every seed only because the edit changes how the line groups. The unedited `report.tes` fails for six of the seeds because of bn-230b. Neither is counted.
- **Limits.** Small modules, one language model family for writing and sorting, and one operator changed at a time. For `compareLabels` in `version.tes` the search found an input for the inner function only, though its caller `compare` can show it.
