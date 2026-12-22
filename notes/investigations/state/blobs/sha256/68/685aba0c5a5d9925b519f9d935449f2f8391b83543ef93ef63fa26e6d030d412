# Should Tessera suggest rules for typed code? Protocol

Written before any suggestion was generated. Covers `bn-35wq`.

## Question

Given existing functions, can a search over short terms find rules worth
keeping, and does it find ones an agent would not simply write by hand? Earlier
trials (`bn-2iyf`, `bn-2bl0`) skipped the second half and misled us.

## Material

Seven modules in `modules/`, each flattened to one file from the repository.
`seq` is for developing the search. The other six are held out: `report`,
`arguments`, `summary`, `csv`, `text`, `stats`. The search is frozen in a commit
before it first runs on them.

## Three sets of rules, at most 10 per module

- **Suggested**: terms built from the module's functions and a fixed list of
  built-ins, evaluated on random inputs. Equations and orderings that hold on all
  of them are pruned and ranked by the search's own automatic mutations.
- **By hand**: a separate agent reads each module and writes properties. It
  does not see suggestions or bugs.
- **Crash only**: call each function and require only that it does not fail.

Rules use Tessera's `property` syntax. A rule that fails on the original module
is dropped and counted.

## Bugs

Another separate agent plants 8 realistic bugs in each held-out module, without
seeing any rules. A bug counts only if random calls to some function give a
different result from the original. A bug is caught when a rule that passes on the
original fails under any of seeds 0, 1 and 2.

## Pass mark

Recommend building it only if all of these hold on the six held-out modules:

1. Suggested rules catch at least half of the counted bugs.
2. Suggested and hand-written rules together catch at least 10 percentage points
   more than hand-written rules alone.
3. At least 90% of suggested rules still hold on 20 further seeds.
4. A reviewer who does not know the source of each rule would keep at least half
   of the suggested ones.

If only the second fails, the search works but agents do not need it: do not
build it. Results are reported whichever way they fall, with every run kept.
