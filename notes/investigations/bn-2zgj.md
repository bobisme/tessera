# What does bounded effect observation cost for real directory reads?

**Final.** Case `case-3c1`, closed 2026-12-20. Answer `concl-2u8`, validated by a review in a separate session (`rev-2yi`).

## Summary

On one pinned CPU, 1% sampling retained every selected effect record.
The sampled p99 was within 10% of capture off for both warm workloads.
Recording every call added about 3% to warm 4 KiB reads and about 13% to
warm missing-file lookups. A queue with no consumer preserved the
application results and reported the expected loss (`obs-nsm`).

| Warm workload | Sampling off → 1%, median ns/call | Paired ratio (95% interval) | p99 off → 1% | Evidence |
| --- | ---: | ---: | ---: | --- |
| 4 KiB read | 2,918 → 2,920 | 1.0008 (0.9938–1.0057) | 4,057 → 3,455 ns | `obs-3kf` |
| Missing file | 635 → 639 | 1.0045 (1.0027–1.0164) | 932 → 951 ns | `obs-1vg` |

**What to do:** Keep recording opt-in. Review the [raw pairs and program](../../performance/observation/README.md#paired-ordered-provider-io)
before using these estimates as a performance gate.

## Findings

### 1. Sampling recorded every selected call at ordinary capacity

Each batch sampled four of 400 calls. The warm read retained 16 records;
the missing-file lookup retained 12. The lost-record counters stayed zero.
The harness used the same ordered plan and directory provider in both arms.
Before timing, it checked that both arms returned the same value.

`Paired Linux directory provider results / intervals.tsv` line 2 (`obs-3kf`):
```text
warm-4k	sampled	30	2918.4	2920.0	1.0008	0.9938	1.0057	4057	3455	80	30	16	396	0	0
```

`Paired Linux directory provider results / intervals.tsv` line 5 (`obs-1vg`):
```text
missing	sampled	30	635.2	638.7	1.0045	1.0027	1.0164	932	951	70	30	12	396	0	0
```

### 2. Tracing every call cost more for missing files

Warm reads increased from 2,881 to 2,978 ns per call (paired ratio 1.0346).
Missing-file calls increased from 635 to 718 ns per call (ratio 1.1277).
Median trace setup was 85 and 70 ns per batch, respectively. Walking and
acknowledging the queued records took 541 and 450 ns per batch.

`Paired Linux directory provider results / intervals.tsv` line 3 (`obs-29k`):
```text
warm-4k	detail	30	2880.8	2978.0	1.0346	1.0242	1.0397	4416	4367	85	541	1600	0	0	0
```

`Paired Linux directory provider results / intervals.tsv` line 6 (`obs-29k`):
```text
missing	detail	30	634.7	717.9	1.1277	1.1246	1.1404	791	1072	70	450	1200	0	0	0
```

### 3. A stalled consumer filled the queue and lost the excess records

With no consumer progress, 32 records survived each batch. The recorder
dropped the remaining 1,568 warm-read records and 1,168 missing-file records.
The timed workload completed every call. The separate regression fixture
checks unchanged results and effect order even when a consumer stops.

`Paired Linux directory provider results / intervals.tsv` line 4 (`obs-nsm`):
```text
warm-4k	stalled	30	2936.2	3014.4	1.0333	1.0212	1.0378	4376	4357	90	20	32	0	1568	0
```

`Paired Linux directory provider results / intervals.tsv` line 7 (`obs-nsm`):
```text
missing	stalled	30	634.5	710.0	1.1186	1.1170	1.1275	671	952	70	20	32	0	1168	0
```

## What else we considered

- **Open:** Shared-host timing noise could explain the apparent p99 benefit
  on the sampled warm read (`hyp-1d1`). The median ratio interval includes
  no change, and the p99 figures are point estimates.

## Limits

The p99 comparison is descriptive; no cold storage or external collector
transport was measured. The sampled p99 observations do not establish a
general tail latency bound (`rev-2yi`). The experiment used a warm ext4 fixture on one
shared Linux host. It did not measure disabled cost relative to the
pre-instrumentation binary. The stalled test withheld drain calls, so
there was no filesystem writer to block. The results include the ordered
interpreter and value rendering.

## What would change this

Repeat the paired tail measurements on an isolated core. Measure cold
reads separately and use a real external consumer for a delivery stall.

---
Terms: p99 is the 99th percentile of individual call times. A paired
ratio compares the time for two neighboring batches. A rate drop is a
record refused by the per-window budget.
