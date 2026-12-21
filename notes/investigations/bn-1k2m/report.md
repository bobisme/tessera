# What do current CLI and editor interfaces cost on the five frozen multi-package repairs?

**Final.** Case `case-14y`, closed 2026-12-21. Answer `concl-wxs`, validated by a self-review in the same session (`rev-2qe`). Full case: [export](exports/case/index.html).

## Summary

All first submissions passed. The CLI used 4,560 visible tokens and the
editor used 8,851, compared with 2,684 for frozen source (`obs-21h`).
Most of the extra tokens came from initial context. Each cell had one
session, and the source sessions used an older executable.

[Per-task transcripts](../../../performance/authoring/repairs/interface-trials/README.md)
give these token totals, including verification:

| Task | Frozen source | Current CLI | Current editor |
|---|---:|---:|---:|
| Shape | 790 | 895 | 1,764 |
| Contract | 467 | 914 | 2,253 |
| Sharing | 419 | 792 | 1,951 |
| Numerical | 497 | 1,027 | 927 |
| Multi-edit | 511 | 932 | 1,956 |

**What to do:** Start repairs with source. Measure warm refresh costs on
repairs that need repeated view requests.

## Findings

### 1. Initial context accounts for most of the increase

The editor delivered four full graphs. Six buffers fell back to source.
The CLI supplied a context page alongside the two source buffers.

`performance/authoring/repairs/interface-trials/totals.txt` lines 1–3 (`obs-21h`):
```text
Frozen source: 5/5 first submissions passed; 2,684 visible tokens (1,784 cold, 900 warm), median 497, range 419–790; 12 actions, no harness errors.
Current CLI: 5/5 first submissions passed; 4,560 visible tokens (3,866 cold, 694 warm), median 914, range 792–1,027; 11 actions, no harness errors.
Current editor: 5/5 first submissions passed; 8,851 visible tokens (7,689 cold, 1,162 warm), median 1,951, range 927–2,253; 18 actions, one checked overflow on a public sample.
```

### 2. Verification cost was equal across the three cohorts

The private judge ran the same case counts and package checks.

`performance/authoring/repairs/interface-trials/totals.txt` line 4 (`obs-3b5`):
```text
All three cohorts: 155 judge commands each (149 runs, five package checks and one graph inspection); 120 visible submit tokens each; no resubmissions.
```

## What else we considered

Warm view savings (`hyp-1w3`) were ruled out as an explanation here
because no participant asked for a warm view (`obs-8q5`).

## Limits

The relay failed seven CLI calls before they reached the trial
(`obs-2en`). Three participants resumed in the same sessions. Shell
command and output tokens, including failures, are counted separately.
One session per cell and a historical source baseline limit inference.
No warm view was requested. The private judge checks behavior on the
supplied cases and uses no Lean proof.

## What would change this

A replay mismatch or token-count correction could change these results.
A concurrent replication with more sessions and more navigation could
change which surface costs less.

---
Terms: Cold means the initial context. Warm means requests and responses
after that context. A token is a unit of text counted by `o200k_base`.
