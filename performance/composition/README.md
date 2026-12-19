# Does the content of the law book matter?

Follow-up: [indexed retrieval](../retrieval/README.md) reduces search time while preserving the first exact match. The measurements below use the original exhaustive traversal.

**Yes for new combinations of known components.** At a 16-observation limit the same search solved 16/16 combinations with the relevant books and 5/16 after swapping books. Neither book solved any of the six unrelated mixed-degree controls at that limit. This is a controlled crossover. The learner does not know which book supplied an input, but the experimenter does. The 16/16 figure combines the two matched groups; it is not the accuracy of a single deployed model.

## How it works

`LawBook::pairs()` builds a reusable [index](../../src/indexed/laws/pairs.rs) of the book's exponent transformations through total degree ten. Each entry stores a candidate formula and its predictions on the same six probes used by [ordinary discovery](../laws/README.md).

`index.discover(budget, oracle)` looks for two prediction vectors `a` and `b` and signed integer multipliers `u` and `v` such that `u·a + v·b` equals the observed vector. It solves two independent equations exactly, checks all remaining probes and combines the moment coefficients. It skips dependent vectors and arithmetic overflow. If there is no match, [structural search](../structure/README.md) gets the remaining budget and the cached observations.

The reported `parts` column gives each multiplier and zero-based pattern position. For instance `2*2,1*74` means twice pattern 2 plus pattern 74. Call `index.pattern(i)` to inspect a component. A fit is a conjecture. Different formulas can agree on all probes. `Conjecture::compile` still needs the source and requires exact equality to its independently expanded coefficients. The judge rejects a wrong fit without retrying. Each distinct successful formula must also pass Lean and match ordered execution.

## Crossover results

The [protocol](protocol.md), [draw](draw.py), [judge](../../examples/law_trial.rs) and books were frozen at `dd70c6e`. [Book A](../laws/book.json) came from the original [six examples](../laws/training.txt). [Book B](book-b.json) came from [six different examples](training-b.txt), all [checked in Lean](train.tsv). The [seed](seed.txt) produced eight signed combinations per book plus the previous six mixed-degree cases. The first sixteen resulting formulas are distinct from earlier training, replay, blind, supplemental and structural trial answers.

| Solved at 16 observations | A combinations | B combinations | Unrelated mixtures |
|---|---:|---:|---:|
| Untrained, homogeneous first | 1/8 | 4/8 | 0/6 |
| A without composition | 1/8 | 4/8 | 0/6 |
| B without composition | 1/8 | 4/8 | 0/6 |
| A with composition | **8/8** | 4/8 | 0/6 |
| B with composition | 1/8 | **8/8** | 0/6 |

At 64 observations every arm solved all 22 cases. Matching books needed six observations per combination, 96 in total versus 419 with untrained homogeneous-first search. Book A also composed case 9 from B in six observations; that case was already solvable by the untrained algorithm within 16. All 22 source-specific Lean checks passed in 872–1,665 ms each. [Inputs](first.txt) · [All 220 rows](first.tsv) · [Index construction](index.txt).

**Fewer observations can still take longer.** A expanded to 87 patterns in 132 µs; B expanded to 15 in 21 µs. Search tries up to `n(n−1)/2` pairs. At the larger budget the median on A's own cases rose from 9.75 µs untrained to 30.26 µs with A. On B's cases the median fell from 29.21 to 9.37 µs with B. On unrelated controls A took 126.15 µs versus 52.30 µs untrained. These search times exclude index construction and proof checking. No timing gain is claimed for execution of the final program.

## Reproduce

```sh
cargo build --release --locked --example law_trial
python performance/composition/draw.py 17878678584512869648 | cmp - performance/composition/first.txt
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial compose \
  performance/composition/first.txt target/composition-run \
  performance/laws/book.json performance/composition/book-b.json
```

Use a new output directory. The runner writes generated proofs there, prints TSV to stdout and reports index construction on stderr.
