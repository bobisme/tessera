# When does a wavelet matrix repay construction on irregular slice queries?

**Final.** Case `case-1d7`, closed 2026-12-20. Answer `concl-2ld`, validated by a reviewer in a separate session (`rev-12w`).

## Summary

The same wavelet matrix can win on long rank queries and lose on short ones, even at the same query count (`obs-3pg`, `obs-25i`). Counting window visits alone missed the 96-query win and chose slow plans for 256 contrast queries (`obs-1ta`, `obs-1ux`, `obs-2nu`). These are two synthetic draws on one shared host.

| Workload | Tuned direct → forced index | Scope |
| --- | --- | --- |
| Tail, 384 long windows | 4.648 → 1.044 ms per batch | First draw, one core (`obs-3pg`) |
| Tail, 384 short windows | 0.060 → 1.053 ms per batch | First draw, one core (`obs-3pg`) |
| Contrast, 2,048 queries | 2.720 → 2.550 ms per batch | First draw, one core (`obs-1f9`) |
| Contrast, 2,048 queries | 0.730 → 2.521 ms per batch | First draw, four cores (`obs-2mk`) |
| Tail, one query with process launch and text I/O | 0.766 → 1.667 ms per process | First draw, one core (`obs-2wg`) |

**What to do:** Keep this index opt-in. Use the [benchmark and fixtures](../../performance/representation.md) to evaluate a guard that distinguishes ranked selection from contrast and accounts for worker count.

## Findings

### 1. Request count alone does not predict payback

The guard stayed direct at 96 rank-band requests. It missed a win on both draws, although the second win was small. At 16 the forced index still lost. With 384 requests, shortening the windows reversed the winner.

`holdout-2-single.tsv` lines 22–28 (`obs-1ux`):
```text
# tail-medium n=32768 q=96 window_visits=702665 workers=1 guard=direct bits=10 index_bytes=62040 index_buffers=21
simple	4476279	4493635	4508568
tuned	1039133	1044279	1050950
guarded	1033474	1037319	1043388
validate	60	60	61
range_guard	1195	1214	1225
forced	975857	997740	1004430
```

### 2. Fast resident contrast queries can still lose after building the index

At 256 contrasts the guard selected the index with 12-bit and 4-bit data. Both lost. At 2,048 queries the build paid off on one core. On four cores the tuned direct plan won on both draws (`obs-2mk`, `obs-3tf`).

`holdout-1-single.tsv` lines 72–81 (`obs-1f9`):
```text
# contrast-many n=65536 q=2048 window_visits=69096924 workers=1 guard=index bits=12 index_bytes=148176 index_buffers=25
simple	3167752	3172880	3232891
tuned	2713469	2720380	2832679
guarded	2533129	2550494	2579268
validate	1840	1846	1960
range_guard	1952	1969	1990
forced	2540509	2549854	2577404
pack	2622	2641	2668
resident	197388	199043	203005
build	2321730	2335901	2376803
```

### 3. Launching a new process does not hide the one-query loss

The first holdout's single tail query still lost after paying for launch, text parsing, and formatting on both paths.

`process-tail.tsv` lines 1–7 (`obs-2wg`):
```text
# tail-cold seed=8552819025718546966 input_bytes=145375
arm	min_ns	median_ns	max_ns
noop	296366	305339	370017
simple	785151	818080	873873
tuned	742726	765771	808886
forced	1618533	1666926	1761368
guarded	746702	776307	860714
```

## What else we considered

- **Ruled out:** Request count alone predicts payback (`hyp-btn`). The winning plan changed with window length at 384 requests on both draws.
- **Open:** Host scheduling or frequency variation affects the small one-core contrast win (`hyp-mdo`). Affinity fixes the eligible cores; it does not isolate them or fix their frequency.

## Limits

This synthetic helper benchmark ran in native Rust on a shared host. It does not establish a general Tessera compiler speedup or a portable crossover. The benchmark compares direct plans with one index. Memory figures count vector payload capacities rather than process memory. The reviewer checked the existing measurements and did not collect new ones.

## What would change this

Repeat on isolated cores with fixed frequency to test the small contrast margin. Compare with another indexed baseline and hold out whole workload families to see whether the guard transfers.

---
Terms: A rank is an element's position in sorted order, counting from zero. A wavelet matrix stores bit layers that support order and count queries on slices. Resident means the index is already built.
