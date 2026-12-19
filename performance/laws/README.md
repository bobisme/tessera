# Discovering identities from observations

**The blind exam found six correct identities and zero successful transfers.** Discovery worked on new expressions. Trying the saved patterns increased median discovery time. The earlier replay showed a benefit on three familiar tasks.

## A specification with two answers

```sh
cargo run -q --example conjecture
cargo run -q --example conjecture -- --pairwise
cargo run -q --example conjecture -- --pairwise --lean | mise x lean@4.36.0 -- lean --stdin
```

Suppose spread is invariant under permutation and translation, vanishes on constants, scales quadratically and returns 1 on `[0,1]`. Write `Sk` for the sum of the kth powers, with `S0` the length. Both `D = S0·S2 − S1²` and `(S0 − 1)·D` satisfy these requirements. On `[0,0,1]` they give 2 and 4. [Lean checks both examples](../../verification/Spread.lean). The first command stops at the ambiguity.

`--pairwise` explicitly adds a condition: the interaction of two readings is independent of the other readings. If `F` is the answer, `a` and `b` the new readings and `xs` the others, then

```text
F(a :: b :: xs) − F(a :: xs) − F(b :: xs) + F(xs)
  = F([a,b]) − F([a]) − F([b]) + F([])
```

Translation, scaling and normalization determine `F([a,b]) = (b−a)²`. Empty and singleton answers are zero. [Pairwise uniqueness](../../verification/Conjecture.lean) now determines all longer lists by induction. This theorem quantifies over arbitrary integer-valued functions on integer lists, with no degree bound.

The [example](../../examples/conjecture.rs) uses the recurrence to answer small queries. The search rejects two candidates and conjectures `S0·S2 − S1²` after 12 distinct observations. The third command proves that exact conjecture for all lists satisfying the specification. The property vocabulary, recurrence and general proof lemmas were supplied by hand. The search discovers the coefficients and exponents. The proof generator uses a known witness for spread to connect the unique specification to the discovered expression.

## What transfers

The [search](../../src/indexed/laws.rs) only sees an evaluation callback. It subtracts the singleton effects from each observed pair, interpolates the resulting symmetric interaction using mixed forward differences and converts falling factorials to ordinary powers. It tries total degrees zero through ten. Symmetric terms combine into products of moments. Diagonal coefficients must be halved; fractional moment coefficients are outside the current grammar. Six additional probes can reject candidates and provide counterexamples. Passing probes alone establishes no guarantee.

For indexed sources, `Conjecture::compile` independently expands the original syntax and requires exact equality after symmetry folding. It returns the existing guarded plan. The [Lean exporter](../../src/indexed/laws/evidence.rs) instead proves equality of the two symmetrized interactions, lifts that equality to every list and separates the candidate into products of sums. The checked fold theorem assumes exact terms and valid prefix evidence. Rust checks arithmetic bounds and replays the original computation when needed.

`LawBook::learn` requires a matching expansion. It divides out the common coefficient factor, subtracts the smallest exponent and divides exponent differences by their common divisor. On a new task it tries `k ↦ offset + stride·k` and fits a signed integer multiplier. A [test](../../tests/laws.rs) transfers squared distance to a product-weighted squared difference of squares in six observations. Loaded templates are untrusted suggestions; every application needs its own check. The exam also requires Lean acceptance before adding a training example. The library API itself does not launch Lean.

## Blind exam

The [runner](../../examples/law_trial.rs), [protocol](protocol.md), [training set](training.txt) and [book](book.json) were frozen at `e9a2960`. Two independent agents each supplied three new expressions without inspecting the repository or seeing training examples. The [six original submissions](blind.txt) were committed at `8bc8a94` before scoring. Cases 1–3 are from author A and 4–6 from author B. Neither author supplied proofs or hints. No task was edited or dropped. We did not record author token counts, so this comparison measures oracle calls and machine time, with no estimate of author effort.

| Observation limit | Empty book | Experienced book | Median search, empty | Median search, experienced |
|---|---:|---:|---:|---:|
| 16 | 0/6 | 0/6 | 3.83 µs | 15.16 µs |
| 64 | 6/6 | 6/6 | 18.36 µs | 29.98 µs |

At the smaller budget every search stopped without a candidate. At the larger budget both arms consumed 260 observations across the six tasks. The four degree-eight cases took 39 observations each and the two degree-ten cases took 52 each. Each pair of successful runs produced the same formula. Lean accepted all six distinct exports in 874–2,076 ms each. Execution on 256 readings took 560–698 ns per call. [Every outcome, formula and timing](blind.tsv).

For example, case 6 gave the search only array evaluations. It recovered `2·S0·S10 − 22·S2·S8 + 52·S4·S6`. The independent source check and Lean proof connected this to the original nested expression. The source's ordered pair loop takes quadratic work; the recovered formula uses a fixed set of linear sums.

The library can move exponents and rescale coefficients, but cannot change their relative ratios or combine several templates. None of the six new formulas matched its stored patterns. The extra attempts slowed discovery on five cases at the larger budget. These results support testing whether learned structural properties can reduce the number of observations even when a whole formula fails to transfer. They do not demonstrate that accumulating more templates improves generalization.

## Supplemental submissions

The [six additional expressions](supplement.txt) were recorded verbatim at `6257231` after the original blind run. The same frozen judge and unchanged book scored them separately. Repeated postfix squares mean repeated squaring. [All 24 outcomes](supplement.tsv) are included.

| Observation limit | Empty book | Experienced book | Total observations, empty / experienced |
|---|---:|---:|---:|
| 16 | 1/6 | 4/6 | 90 / 65 |
| 64 | 6/6 | 6/6 | 181 / 124 |

At 16 observations both methods solved case 4. Templates also solved 1, 2 and 5 in six observations each. Case 1 is mathematically identical to training case 3. Cases 2 and 5 both reduce to `2·S2·S4 − 2·S3²`, also seen in replay A2: squaring `xy(x−y)` gives `x²y²(x−y)²`. The two source trees can overflow at different steps, so each retained its own guards and proof. The six submissions therefore represent five distinct mathematical answers. Among the three cases with answers absent from both training and replay (3, 4 and 6), neither method gained a solve over the other.

At 64 observations both methods produced identical formulas for each case. All six source-specific Lean proofs passed (673–1,598 ms each), and every successful run matched ordered execution. The experienced book reduced observations by 31%, but the sum of mean search times rose from 65.3 to 76.5 µs. Failed template searches on cases 3, 4 and 6 outweighed the savings on the other three.

## Replay of earlier independent submissions

The [frozen runner](../../examples/law_trial.rs) at `e9a2960` trained on [six sources](training.txt) and exported a [book](book.json) after [six successful Lean checks](train.tsv). The [protocol](protocol.md) limits observations, including probes. The [replay inputs](replay.txt) are the previous [rolling exam](../state/README.md) in A1–B3 order. They were already known during development.

| Observation limit | Empty book | Experienced book |
|---|---:|---:|
| 16 | 0/6 | 3/6 |
| 64 | 6/6 | 6/6 |

All six distinct proofs passed. A1, A2 and B2 each used six observations with the book, down from 19, 28 and 28. At the larger budget the total fell from 181 to 124 observations. The three failed transfers added enough work to raise the sum of the six mean discovery times from 64.2 to 72.4 µs. Proof checking took 824–1,013 ms per distinct statement. Identical proofs were replayed once per case. Both methods returned the same guarded implementation wherever both succeeded. [All replay rows](replay.tsv).

```sh
cargo build --release --locked --example law_trial
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial train \
  performance/laws/training.txt target/law-training
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial exam \
  performance/laws/replay.txt target/law-replay performance/laws/book.json
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial exam \
  performance/laws/blind.txt target/law-blind performance/laws/book.json
mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial exam \
  performance/laws/supplement.txt target/law-supplement performance/laws/book.json
```

Use fresh output directories. The runner stores generated Lean files there and prints TSV to stdout. A dash means no measurement. `same` means that the judge reused a byte-identical statement's result. `rejected` counts probe counterexamples, excluding shapes discarded before testing and nonintegral interpolants.
