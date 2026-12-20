# What are the bounded scheduler replay costs and losses compared with ordinary tracing?

**Draft.** Case `case-1h3`, active. Answer `concl-3lw`, validated by a self-review in the same session (`rev-2qc`). Not final: the case is active, not closed. Full case: `case/index.html`.

## Summary

Dedicated recording added 4.8–9.5% to median scheduler run time on two fixed workloads. Ordinary tracing stayed within 1.2% of baseline. Forcing timer trace drops left the dedicated replay transcript complete (`obs-3e9`, `obs-1fi`, `obs-11u`). These are in-process measurements from one pinned logical CPU.

**What to do:** Use the benchmark to recheck these costs after scheduler changes. The result does not set a shipping overhead threshold.

## Findings

### 1. Recording cost more than the unobserved run in each launch

Each row gives the range across three launches, in microseconds per workload run. Each launch used 24 measured runs per mode after four warm-ups.

| Rounds | Baseline | Ordinary trace | Dedicated recording | Replay |
| ---: | ---: | ---: | ---: | ---: |
| 64 (`obs-3e9`) | 38.42–38.86 | 38.40–38.94 | 42.05–42.55 | 36.48–37.20 |
| 512 (`obs-1fi`) | 298.65–308.93 | 299.83–307.75 | 318.90–323.70 | 284.80–289.54 |

The ordinary trace captured two timer diagnostics per round. The dedicated transcript covered dispatch, timer and network activity. Playback used an already prepared transcript and did not draw new dispatch choices. Its lower measured medians do not establish an end-to-end speedup.

### 2. Diagnostic drops and replay gaps had different outcomes

With ordinary trace capacity set to eight, the two workloads dropped 120 and 1,016 timer records. The dedicated transcripts held all 322 and 2,562 events and replayed to completion. Removing the terminal record caused strict replay to reject both runs. The modeled packet losses were separate inputs.

`notes/investigations/bn-3lv5/benchmark.txt` line 12 (`obs-11u`):
```text
rounds=64 trace_retained=8 trace_capacity_drops=120 replay_retained=322 replay_missing=0 full_replay=complete missing_finish=rejected modeled_losses=64
```

`notes/investigations/bn-3lv5/benchmark.txt` line 17 (`obs-11u`):
```text
rounds=512 trace_retained=8 trace_capacity_drops=1016 replay_retained=2562 replay_missing=0 full_replay=complete missing_finish=rejected modeled_losses=512
```

## What else we considered

- **Ruled out for these runs:** Saturating the ordinary trace also creates a gap in the scheduler replay transcript (`hyp-2bc`). All dedicated events survived the forced drops (`assess-2if`).
- **Open:** Host timing noise can affect the mode ratios (`hyp-2vu`). The small trace-only delta changed sign across launches (`assess-3r2`).

## Limits

The release build ran on logical CPU 12 of one Threadripper 9970X. Both workloads had one root task. Timings exclude setup, transcript preparation, serialization, and I/O. These results do not extend to other workloads, machines, or end-to-end replay.

## What would change this

Repeat the comparison with more runnable tasks or a different host to test how well the timings carry over. A combined run with missing replay events under ordinary diagnostic-buffer pressure would change the loss finding.

---
Terms: A round is one block, timed notification, and two-copy packet send. A transcript is the ordered replay metadata for a scheduler run. A modeled packet loss is a scripted delivery result, independent of whether either recorder drops data.
