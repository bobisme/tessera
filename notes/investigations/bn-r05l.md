# Which repeated work do Tessera programs do, and can we remove it?

**Final.** Case `case-3ng`, conclusion `concl-7mt`. Validated by
self-review in the same session (`rev-3he`). Covers `bn-2wda` (survey) and
`bn-r05l` (fix).

Repeated scans, which `bn-29n3` sped up, are rare. The common quadratic work
is **updating a map in a loop**, because every update copied the whole map.
The interpreter now updates it in place when nothing else needs the old one.
The existing word-count program runs 3.1 times as fast on 100,000 words,
with no source changes (`obs-esa`).

## Survey

The [rules](bn-2wda/protocol.md) were fixed before counting. The tool walks
typed graphs, so work inside helpers is found. It was checked on eight small
programs with known answers. An earlier version missed appends, which was
fixed before the final count.

| Work repeated on every loop step | Independent programs |
|---|---:|
| `mapInsert` on loop state | 5 |
| Slice of a captured sequence | 2 |
| `jsonPush` and slice on loop state (one library parser) | 1 |
| Append, or filter, on loop state | 1 each |
| Fold or map over a captured sequence | 1 each |

Counts exclude tests (`obs-15c`). **Five is exactly the threshold** set in
advance, and all five are examples. Only 267 of 534 files compiled an entry.
The rest are mostly array-notation programs, specifications without a body
and library files, so their work is not counted here.

## Fix

A loop slot keeps its last value until it is written again. An old map
therefore had references nobody would read, and the update had to copy.
Before an update, the [planner](../../src/composite/scalars/data_plan/owned_tables.rs)
now clears loop slots that are written again before their next read, or that
nothing left on the selected path reads. `Arc::make_mut` still copies if any
other reference remains.

`tryFold` and typed parameters also visited map entries on each step to
compare array shapes, for example when the values were strings. They now
skip kinds that cannot hold an array.

## Timing

[Three runs](bn-2wda/timings.txt), each the best of three, including about
20 ms of startup and linking (`obs-3dp`). The machine was busy, with a load
average up to 22.

| Loop | Entries | Before | After |
|---|---:|---:|---:|
| Insert integer keys | 64,000 | 50.2–52.4 s | 40–41 ms |
| Insert string keys | 16,000 | 4.4–4.5 s | 25–30 ms |
| Map in a record, `tryFold` | 16,000 | 5.1–5.5 s | 36–38 ms |
| Set insert | 16,000 | 2.0–2.1 s | 23–25 ms |
| Keep every version | 16,000 | 5.7–5.9 s | 5.7–5.8 s |
| Sequence append | 16,000 | 2.2–2.3 s | 2.1–2.4 s |

[Medians with alternating order](bn-2wda/programs.txt) (`obs-esa`):

| Program | Time relative to before |
|---|---:|
| Word count, 1,000 words | 0.904–0.909 |
| Word count, 100,000 words | 0.320 |
| Map with 8 keys, 256,000 updates | 0.608–0.640 |

Appends of 1,000 items first looked 5–9% slower. With alternating order and
40 rounds the ratio was 0.986–0.998.

## Tests

Random loops keep, return and re-read old maps. All 120,000 long-run
executions matched reference execution, with 1,580,680 updates in place and
11,446 failures (`obs-qjc`). Extending the generator to match guards exposed
a crash in the first version of the planner, now fixed.

Four faults were planted in the planner. Three were caught. The fourth
removes a check on block results that no program tried here reaches,
probably because the compiler copies returned slots into their own step.

## Limits

* The rule for dead slots is tested and not proved.
* Sequence appends, and loops that keep every old map, still copy.
* Inspection, limits, flow policy and strict mode still copy tables. Native
  builds get the shape-check change, but not in-place updates.
* The word-count example allows 128 distinct words, so it gains a constant
  factor. The largest gains need large maps, which the examples do not use.

Any result or failure that differs from reference execution would overturn
the conclusion.

## Reproduce

```sh
cargo test --release --lib owned_tables -- --include-ignored --nocapture
git apply notes/investigations/bn-2wda/survey.patch   # on ff3348475669
cargo test --release --lib survey:: -- --include-ignored --nocapture
```
