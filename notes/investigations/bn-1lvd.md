# Do repeated Tessera trace scans justify an owner-local SQLite index?

**Final.** Case `case-28l`, closed 2026-12-20. Answer `concl-nh5`, validated by independent review (`rev-rax`).

## Summary

Keep the directory scan for `trace last`. Its median wall time was 1.15 to
2.67 ms in warm CLI calls over 1 to 1,024 small snapshots (`obs-2l7`).
SQLite sped up a separate cross-run count proxy after import (`obs-vaw`,
`obs-2pz`). The proxy does not establish the cost of a production index.

**What to do:** Use the directory scan for the current command. Measure a
representative repeated cross-run query against its latency target before
adding a database.

## Findings

### 1. Finding the latest snapshot has a small absolute cost here

`trace last` scans names and file metadata, then reads and validates one
snapshot. `trace query FILE` reads and validates the same snapshot directly.
The benchmark verified byte-for-byte identical output for each pair.

| Retained snapshots | Direct median (ms) | Latest median (ms) | Paired ratio (95% bootstrap interval) |
| ---: | ---: | ---: | ---: |
| 1 | 1.130 | 1.154 | 1.023 (1.018–1.027) |
| 128 | 1.089 | 1.296 | 1.191 (1.183–1.198) |
| 1,024 | 1.156 | 2.673 | 2.348 (2.329–2.387) |

`Initial attachment` line 15 (`obs-2l7`):
```text
CLI direct vs last 1024: 1155997 vs 2672761 ns/query; paired ratio 2.348 (95% bootstrap 2.329–2.387)
```

### 2. Repeated aggregation may benefit from saved summaries

The Python proxy counted failed runs by decoding each artifact's JSON. It
compared that with summing one failure flag per artifact in an open SQLite
connection. Both produced the same count. Import decoded the source files and
inserted the rows in one transaction. At 1,024 snapshots, the measured import
and query savings suggest a break-even near three unchanged queries for
this proxy alone.

`Initial attachment` line 18 (`obs-vaw`):
```text
Proxy JSON scan vs SQLite count 1024: 18316173 vs 25364 ns/query; paired ratio 0.001 (95% bootstrap 0.001–0.001)
```

`Initial attachment` line 17 (`obs-2pz`):
```text
Transactional proxy import 1024: 44098311 ns; 16384 bytes
```

## Limits

One shared x86-64 Linux host, CPU 18, ext4 and a debug build with debug
symbols off. The warm fixtures copied two sealed `day1` snapshots of
3,285 and 3,763 bytes. The [harness](../../performance/observation/history.py)
ran five warmups and 30 randomized pairs per size. Raw pairs are retained
with the case. Only warm, tiny files were measured. There is no cross-run
service latency target. Cold storage, busy writers and near-quota histories
were not measured. The SQLite proxy omits full Tessera validation,
permissions and refresh; no production break-even is established.

## What would change this

A representative, authorized cross-run query repeatedly misses its latency
target, and an index meets it after counting import, permission rechecks
and expiry.

---
Terms: A snapshot is one sealed trace file. A warm query runs after the
files have been read. A paired ratio divides the times from adjacent
measurements of both methods. A proxy tests only part of a proposed feature.
