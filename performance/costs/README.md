# Learning when to specialize a rolling calculation

The [cost model](../../src/indexed/finite/costs.rs) picked a strategy within 5% of the fastest available strategy in **44 of 45 cases**. Most of the gain over the [previous heuristic](../domain/inference.md) came from using shared powers more often. Against always trying shared powers, the model won twice and tied 43 times. The default `Program::windows` remains unchanged. The saved measurements are specific to the interpreter and this machine.

## Try the saved model

```sh
python -c 'print(*([0,1,-1]*44000))' | cargo run -q --example domain -- \
  performance/state/b/3.tes 15 --costs performance/costs/model.json
echo '-1 0 1 2' | cargo run -q --example domain -- \
  performance/state/b/3.tes 3 --costs performance/costs/model.json --run
```

The first command prints estimated nanoseconds and the first strategy to try. The second evaluates two windows, returning `[516, 516]`. In Rust, load the model once with `indexed::WindowCosts::load(text)` and call `costs.windows(&program, &readings, width)`. `predict` returns estimates in `WindowStrategy::ALL` order; `select` includes the learned length cutoff. Missing estimates default to powers where available.

## What is learned

Each [calibration row](training.tsv) measures three policies, including the cost of building a plan:

1. Compute all required powers together and update their sums on each slide.
2. Infer the entire alphabet, skip lookup search and maintain a histogram and a quadratic score.
3. Infer the alphabet and search for a scalar lookup index within the one-shot budget. Try powers if no table fits.

All three retain the existing arithmetic and membership guards and automatic fallback. The model cannot authorize an optimization, change a proof or suppress an error. [Tests](../../tests/window_costs.rs) force each choice and introduce new readings and overflow beyond the sampled prefix.

`observe` stores median nanoseconds by six features: maximum power, number of readout terms, distinct values and spacing in the first 64 readings, input length and window width. Repeated keys replace the previous measurement. `save` persists at most 4,096 rows. For the same sampled cardinality and spacing, the nearest row minimizes relative differences in power, term count, length and width, weighting length three times. The predictor scales that row's times by the length ratio. This assumes approximately linear work and can misestimate fixed planning overhead.

Dispatch requires a predicted saving of at least 10% over powers. Below half the shortest training length meeting that margin it skips sampling entirely. In the [saved model](model.json), that cutoff is 65,536 readings. The margin and distance weights were chosen by hand. Calibration produced 84 power wins, six lookup wins and no histogram wins.

## Frozen trial

The [protocol](protocol.md), [runner](../../examples/cost_trial.rs), selector and model were committed at `127d918` before drawing the [test seed](seed.txt). All 225 scored arm executions matched ordered evaluation across every output. These cases varied length and width within one polynomial family, using the same five alphabets as training. Degree six was withheld from calibration.

| Cases | Comparison | Wins / ties / losses | Median learned / baseline |
|---|---|---:|---:|
| All 45 | Previous heuristic | 10 / 34 / 1 | 0.998 |
| All 45 | Shared powers | 2 / 43 / 0 | 0.999 |
| 15 long streams | Previous heuristic | 10 / 4 / 1 | 0.783 |
| 15 long streams | Shared powers | 2 / 13 / 0 | 0.999 |
| 15 degree-six cases | Previous heuristic | 3 / 12 / 0 | 0.994 |
| 15 degree-six cases | Shared powers | 1 / 14 / 0 | 0.999 |

[All timings and predictions](first.tsv). Wins and losses use a 5% tolerance. The table includes dispatch overhead; the 44/45 selection count compares each chosen policy's standalone time with the best of the three. The two lookup selections were on dense triples: degree six took 617 µs versus 778 µs for powers, and degree eight took 789 µs versus 1,051 µs. The one miss was a strided degree-eight input with 104,123 readings. Lookup was predicted to save only 4%, below the margin. Powers took 814 µs versus 702 µs for the previous heuristic.

For the long five-value degree-eight case, learned execution took 844 µs versus 1,271 µs for the heuristic and 848 µs for powers. The data support avoiding unnecessary specialization. They provide little evidence of a general advantage over powers alone.

## Reproduce

Use the checked-in model for the original decisions. The training command creates a separate calibration for the local CPU. Times are interpreter nanoseconds on one core, excluding parsing and model loading.

```sh
cargo build --release --locked --example cost_trial
taskset -c 8 target/release/examples/cost_trial score performance/costs/model.json 4765470163788298800
taskset -c 8 target/release/examples/cost_trial train target/local-costs.json
```
