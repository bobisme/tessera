# Which input should Tessera try next?

Run `cargo run --release --example active` to see [two decisions](../../examples/active.rs). In case 6, two answers leave twelve possible formulas. Asking about `[-3,-3,-1]` leaves six. Changing the last value to `1` leaves just one. In case 9, only one formula fits the opening answers, yet a third question rules it out.

## How to read the trace

`LawPairs::experiment()` prepares an [experiment](../../src/indexed/laws/pairs/active.rs) for a book of 2–128 expanded patterns. It searches 322 sorted arrays of length 2–4 over integers from −3 to 3 for two inputs on which every pair of patterns has a nonzero determinant. Preparation fails if no such pair exists or a pattern prediction exceeds `i64`.

Given the two answers, solve for the integer multipliers of each pair. Allow zero multipliers, discard coefficients outside `i64` and merge identical polynomials. Each trace entry records `[input, answer, remaining formulas]`. A null count means fitting hasn't started. Zero means the observations refute the entire candidate set. Multiple survivors at the budget limit yield no conjecture.

* `fixed` orders later questions by how well they distinguish individual patterns before fitting.
* `active` groups surviving formulas by predicted answer on each unused input. It minimizes the sum of squared group sizes, which minimizes the expected survivor count under a uniform prior. It stops if no question separates the survivors.
* `challenged` adds the highest-ranked unused fixed question if the two opening answers leave a single formula. With only two questions available it withholds that guess.

All three are opt-in. A unique candidate depends on the assumed grammar. The [judge](../../examples/law_trial.rs) checks exact source coefficients before requesting a Lean proof and comparing ordered execution. Oracle errors propagate. No observed fit authorizes compilation by itself.

## How much did adaptation help?

The [protocol](protocol.md) and code were frozen at `bc0c889`. Each run used two books on 22 tasks: eight combinations from each book plus six unrelated mixtures. The table selects the relevant book for each of the 16 combinations. It measures a controlled setting where the experimenter knows which library applies.

| Method | Solved by 3 / by 6, each run | Total observations, each run | Median search µs, replay / draw |
|---|---:|---:|---:|
| [Indexed pairs](../retrieval/README.md) | 0 / 16 | 96 | 4.27 / 4.11 |
| Fixed order with early stopping | 15 / 16 | 42 | 10.37 / 10.66 |
| Adaptive order | 16 / 16 | 41 | 10.45 / 10.93 |

The fixed order captured 54 of the 55 saved observations. Adaptation saved one more on the same formula in both runs. Three of the 16 generated formulas repeated the replay. The indexed method has a different fitting rule and ran faster. Preparing the two opening questions and ordering the rest took about 2.84 ms for A and 0.84 ms for B, excluded from search time.

With the books swapped, each method solved one of 16 cases per run. None solved the unrelated mixtures. Fixed and active each proposed four incorrect formulas on replay and seven on the draw, all after two questions. Source checks rejected every one. Indexed pairs made no incorrect proposals.

[Replay](replay.tsv) · [Preparation](replay-index.txt) · [Seed](seed.txt) · [Draw](first.txt) · [Results](first.tsv) · [Preparation](first-index.txt)

## What does a third question buy?

The [follow-up](challenge.md) was frozen at `1ece07a` after inspecting those errors. Each row below covers all 44 book/task combinations, including 16 matched ones. Six of the 16 follow-up formulas appeared in at least one earlier active trial. All runs reuse the six unrelated controls.

| Run | Correct, active → challenged | Incorrect, active → challenged | All observations | Matched observations |
|---|---:|---:|---:|---:|
| Replay of first draw | 17 → 17 | 7 → 0 | 103 → 117 | 41 → 48 |
| Follow-up draw | 17 → 17 | 5 → 0 | 103 → 114 | 42 → 48 |

The third question turned every observed false fit into an abstention. Other incorrect formulas could survive three questions. Each of the four runs checked 16 source-specific proofs in Lean, reusing identical proof text within a task. These generated combinations test familiar components; generalization to independent tasks remains open.

[Replay](challenge-replay.tsv) · [Preparation](challenge-replay-index.txt) · [Seed](challenge-seed.txt) · [Draw](challenge.txt) · [Results](challenge-first.tsv) · [Preparation](challenge-first-index.txt)

## Reproduce

```sh
cargo build --release --locked --example law_trial
python performance/composition/draw.py 795635192884957994 | cmp - performance/active/first.txt
python performance/composition/draw.py 8502792718299114686 | cmp - performance/active/challenge.txt
trial() {
  mise x lean@4.36.0 -- taskset -c 8 target/release/examples/law_trial "$1" "$2" "target/$3" \
    performance/laws/book.json performance/composition/book-b.json
}
trial active performance/composition/first.txt active-replay
trial active performance/active/first.txt active-first
trial challenge performance/active/first.txt challenge-replay
trial challenge performance/active/challenge.txt challenge-first
```

Use fresh output directories for generated proofs. Timings and traces go to stdout, preparation costs to stderr.
