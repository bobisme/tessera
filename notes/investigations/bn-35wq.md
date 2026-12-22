# Should Tessera suggest rules for existing code?

**Final.** Case `case-xib`, conclusion `concl-vba`, validated by `rev-gou`.

**No, not in this form.** On six modules with 48 planted bugs, rules suggested by
a search caught 12. Rules an agent wrote by hand caught all 48, so the suggestions
added nothing (`obs-3fs`). The better use of time is making rules easier to write.

This covers `bn-35wq`. The [protocol](bn-35wq/protocol.md) and pass mark were
committed before any suggestion was generated, and the search was committed before
it ran on the six modules. A separate agent reviewed the first version,
reran the scoring and the search, and reread the corrected report.

## What was compared

The modules come from `tstat` (`report`, `arguments`, `summary`) and the standard
library (`csv`, `text`, `stats`).

- **Suggested:** the search combines a module's functions into short terms, runs
  them on random inputs and keeps the equations and orderings that always hold. It
  ranks them by how many small automatic edits to the module they notice. The
  author supplied the search, the built-ins and types for generic functions.
- **By hand:** a separate agent wrote up to 10 rules for each module, without
  seeing the suggestions or the bugs.
- **Crash only:** call each function and check only that it does not fail.

Another separate agent planted eight bugs in each module, without seeing any rules.

## Results

Bugs caught, out of 8 per module, with seeds 0, 1 and 2:

| Module | Suggested | By hand | Crash only |
|---|---:|---:|---:|
| `report` | 3 | 8 | 0 |
| `arguments` | 1 | 8 | 0 |
| `summary` | 0 | 8 | 0 |
| `csv` | 1 | 8 | 0 |
| `text` | 3 | 8 | 0 |
| `stats` | 4 | 8 | no usable rules |
| **Total** | **12** | **48** | **0** |

Every rule the search found, not just the ten it chose for each module, catches
15 of 48 (`obs-1fb`, [output](bn-35wq/ceiling.txt)). Better ranking alone could not have reached the pass mark.

Suggestions finding bugs that hand-written rules miss (`hyp-uu9`) is ruled out for
these modules.

The crash-only baseline is weak. Of its 60 rules, 19 failed on the original code,
mostly on inputs the function does not accept, and were dropped. That includes all
eight for `stats`.

Against the pass mark, which needed all four:

| Requirement | Result |
|---|---|
| Suggestions catch at least half of the bugs | Failed: 12 of 48 |
| They add at least 10 points to the hand-written rules | Failed: 0 |
| At least 90% still hold on 20 more seeds | Unclear: 35 of the 36 scored rules (97%), or 35 of all 40 suggested (88%) |
| A blind reviewer would keep at least half | Not run, since the first two had already failed |

Four of the 40 suggested rules failed on the original code and were dropped. All 60
hand-written rules passed there, and two of them failed on the 20 further seeds.

## Why the suggestions were weak

This section is the author's judgement, not a blind review. Most suggestions look
true but accidental, for example:

    assert unquote(closed(closed(""))) = unquote("")
    assert isOk(start(defaults(), v10a)) = odd(1)

The clearest one worth keeping says that joining a list to itself does not change
its median. It caught all four of the `stats` bugs that suggestions caught.

Useful rules say how a result relates to the input: quoting can be undone, the
answer does not depend on where chunks end, every row is counted once. The
hand-written rules often needed a helper to say this. The search had only a few
general ones: length, append, sort, `isOk` and field access. In `report` it could
not find "unquoting a quoted field gives it back", because the module has no
`unquote`.

`summary` got no suggestions. The search found 17 rules that held, some of them
sensible, such as order not mattering. None noticed any of the 14 automatic edits,
so all were discarded. They would have caught two bugs.

## Limits

- The hand-written rules left no room for improvement, so the second requirement
  could not have been met on these bugs. The first failed regardless.
- The agent writing rules tested them against 37 edits of its own and improved one
  rule. It also used nine helpers for `csv`. A hurried author would do worse.
- The planted bugs came from one agent. Real bugs may be harder to catch.
- Terms had at most five parts, which gave at most 3,448 for a module. The search
  could not build `Ok(...)` or `Some(...)`, so it could not state an exact round
  trip through a `Result`. The trial rejects this search, not every possible one.
- The bugs, hand-written rules and scoring script were committed with the results.
  That the agents worked separately rests on the author's account.

## A correction after the first scoring

The first scoring counted only 5 catches. Six suggested rules used no variables,
which made an empty `for` line and stopped their whole file from loading. I gave
those rules an unused variable and scored again. This changed no rule's meaning
and helped the suggestions. It also changed one line of `suggest.py` after the
freeze. Both outputs are kept: [first](bn-35wq/score-before-fix.txt)
and [final](bn-35wq/score.txt).

## What it did turn up

- `tstat compare` prints no table when the first median is tiny and the second is
  huge, about 1e-300 and 1e300. The percentage overflows and the program stops
  with `non-finite Real value`. The agent writing rules found this.
- That agent reported spending much of its effort on language problems, not on
  deciding what to check. Those now have bones.

## Recommendation

Do not build this form of rule suggestion. Improve what rule writers struggled with: clearer
errors, missing sequence functions, and tests that expect a failure (`bn-16bj`).

Try again only if real code has bugs that an agent's own rules miss. In that case,
start from known kinds of rule, such as undoing, reordering and splitting the
input, and not from every short term.

## Files

[`suggest.py`](bn-35wq/suggest.py) is the search, [`score.py`](bn-35wq/score.py)
the scoring, [`ceiling.py`](bn-35wq/ceiling.py)
scores every rule found, and [`results.json`](bn-35wq/results.json) lists the rules that caught
each bug. [`hook.patch`](bn-35wq/hook.patch) is the prototype change to Tessera that
the search needs. It is not merged.
