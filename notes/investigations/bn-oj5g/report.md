# When does incremental editor preview beat full recomputation?

**Final.** Case `case-2af`, closed 2026-12-20. Answer `concl-1ff`, validated by a self-review in the same session (`rev-34o`).

## Summary

Incremental previews saved time on the repeat, quota edit and contract edit in the large ranking session. Full recomputation won on the tiny repeat. Both modes agreed on exact ordered output, the first structured failure and the missing-source error (`obs-2r2`, `obs-1bi`, `obs-2mz`, `obs-jes`, `obs-2y2`). These are two fixed sessions on one shared host.

| Workload | Median whole turn, full → incremental (CPU 18) | Incremental cache |
| --- | ---: | ---: |
| Three-int repeat | 44.567 → 45.839 µs (`obs-2y2`) | 328 B |
| Ranking repeat | 4.311 → 3.704 ms (`obs-1bi`) | 656,136 B |
| Ranking quota edit | 4.024 → 3.523 ms (`obs-2mz`) | 656,160 B |
| Ranking contract edit | 3.958 → 3.178 ms (`obs-jes`) | 656,168 B |
| Ranking input edit | 3.599 → 3.562 ms (`obs-1z7`) | 656,168 B |

**What to do:** Keep both modes available. Use full execution to compare new sessions before choosing any automatic cutoff.

## Findings

### 1. Reusing the frequency table saves more time than tracking slots costs

On the repeat, all five slots were reusable. The quota change kept the frequency table and the independent size calculation. It invalidated three slots starting at the ranking operation because the optimized ranking choice changed. Reuse reduced the ranking repeat's execution time from 744 to 40 µs on CPU 18. The whole-turn gain was smaller because source setup and transport still ran. CPU 5 reproduced the wins on repeat, quota and contract edits (`hyp-2pp`, `obs-2gi`).

`performance/previews/cpu18.tsv` lines 21–22 (`obs-1bi`):
```text
ranking	repeat	full	934.435	744.028	4310.991	0	0	0
ranking	repeat	incremental	960.274	39.930	3703.918	656136	5	0
```

`performance/previews/cpu18.tsv` lines 23–24 (`obs-2mz`):
```text
ranking	quota-edit	full	811.510	739.491	4023.999	0	0	0
ranking	quota-edit	incremental	894.846	91.758	3523.377	656160	2	3
```

### 2. Full execution is cheaper for the tiny repeat

The tiny repeat reused both slots. Full execution still took 0.430 µs, versus 1.322 µs on CPU 18 and 1.372 µs on CPU 5 with reuse. The small input edit also favored full execution. The large input edit invalidated all five slots and had nearly equal execution times on both CPU pins (`obs-2y2`, `obs-2gi`, `obs-1z7`, `obs-27f`).

### 3. Failure order and current source matched throughout the replay

With the same adversarial input, putting `sum` first yielded arithmetic overflow; putting `take 3` first yielded a bounds failure. The full structured failures matched in both modes. Editing a transitive dependency also invalidated the old source snapshot without changing the entry buffer version. Removing that dependency returned an error, and putting it back on disk recovered the current result even without a watcher event (`obs-2r2`).

`performance/previews/cpu18.tsv` lines 1–3 (`obs-2r2`):
```text
# Linux-7.3.8-arch1-1-x86_64-with-glibc2.44; 41 paired rounds after one warm-up
# Compared exact ordered fields, full structured first failures, and missing-source errors.
# Stale document version and transitive source snapshot requests returned -32801.
```

## What else we considered

- **Open:** Shared-host timing variation could explain the small differences on turns without reuse (`hyp-14o`). The two pins did not isolate scheduler or frequency variance.

## How the answer changed

The changed-input comparison now cites each CPU run separately (`obs-1z7`, `obs-27f`). That correction did not change the result.

## Limits

- Retained bytes estimate cache allocation capacity, excluding peak RSS and transient work.
- Two fixed sessions on one shared host do not establish an automatic cutoff or a latency percentile.
- The prototype still resolves and reparses on each request. Reuse covers the pure checked integer graph, one successful entry and one complete input vector. The replay does not measure per-cell delta algorithms, typed arrays, effects, GPU or proof reuse.

## What would change this

A loss on additional expensive unchanged-input workloads, or equivalent gains with no reusable slots, would change the basis for the observed ranking wins. Isolated repeat measurements would clarify the near ties.

---
Terms: A slot holds the value produced by one graph operation. A whole turn includes the request, any edit and diagnostics, and the decoded reply. RSS is resident set size.
