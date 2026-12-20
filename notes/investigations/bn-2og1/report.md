# How does withholding bodies affect the bounded HTTP service queue in simulation?

**Draft.** Case `case-2og`, active. Answer `concl-38q`, candidate.

## Summary

When the first request withheld its body for 20 or 60 virtual ticks, the
fifth request waited 22 or 62 ticks for a worker. The baseline was 2 ticks
(`obs-2ue`, `obs-1ca`, `obs-17w`). Every run reached four active connections
and sixteen waiting connections before accept paused (`obs-2nv`).

| Request 1 body hold | Request 5 queue wait | Handler time per request |
| ---: | ---: | ---: |
| 0 ticks (baseline) | 2 ticks | 2 ticks |
| 20 ticks | 22 ticks (+20) | 2 ticks |
| 60 ticks | 62 ticks (+60) | 2 ticks |

**What to do:** Use this schedule as a regression when the transport and
deadline APIs are bound to the service.

## Findings

### 1. The queue gains one tick per tick of body wait in this schedule

Reproduce the three samples from the repository root:

```sh
for hold in 0 20 60; do
  echo "$hold" | tessera run examples/packages/http-service/src/workload.tes -
done
```

A worker becomes free when the first response finishes. Only then can the
fifth request start and the transport admit connection 21.

`bn-2og1-workload.txt` line 1 (`obs-2ue`):
```text
⟨result: Some(⟨saturated: ⟨working: 4 ∥ queued: 16 ∥ accepting: false ∥ stopped: false⟩ ∥ resumedAccepting: true ∥ queued21: true ∥ first: Some(⟨id: 1 ∥ status: 200 ∥ queueTicks: 0 ∥ bodyWaitTicks: 0 ∥ handlerTicks: 2⟩) ∥ fifth: Some(⟨id: 5 ∥ status: 400 ∥ queueTicks: 2 ∥ bodyWaitTicks: 0 ∥ handlerTicks: 2⟩) ∥ closed: 20 ∥ stopped: true⟩)⟩
```

`bn-2og1-workload.txt` line 2 (`obs-1ca`):
```text
⟨result: Some(⟨saturated: ⟨working: 4 ∥ queued: 16 ∥ accepting: false ∥ stopped: false⟩ ∥ resumedAccepting: true ∥ queued21: true ∥ first: Some(⟨id: 1 ∥ status: 200 ∥ queueTicks: 0 ∥ bodyWaitTicks: 20 ∥ handlerTicks: 2⟩) ∥ fifth: Some(⟨id: 5 ∥ status: 400 ∥ queueTicks: 22 ∥ bodyWaitTicks: 0 ∥ handlerTicks: 2⟩) ∥ closed: 20 ∥ stopped: true⟩)⟩
```

`bn-2og1-workload.txt` line 3 (`obs-17w`):
```text
⟨result: Some(⟨saturated: ⟨working: 4 ∥ queued: 16 ∥ accepting: false ∥ stopped: false⟩ ∥ resumedAccepting: true ∥ queued21: true ∥ first: Some(⟨id: 1 ∥ status: 200 ∥ queueTicks: 0 ∥ bodyWaitTicks: 60 ∥ handlerTicks: 2⟩) ∥ fifth: Some(⟨id: 5 ∥ status: 400 ∥ queueTicks: 62 ∥ bodyWaitTicks: 0 ∥ handlerTicks: 2⟩) ∥ closed: 20 ∥ stopped: true⟩)⟩
```

## Limits

This is one repeatable ordering of events. The fixture runs the JSON handler.
Handler completion is scheduled two ticks after parse start. These are event
timestamps, with no wall-clock throughput or handler benchmark.

## What would change this

A replay of these same events that produces different queue times or accepts
connection 21 before a queue slot opens would refute the result.

---
Terms: A tick is one unit of virtual time. Queue wait is from admission to
worker assignment. Body wait is from worker assignment to complete receipt.
Handler time is from complete receipt to the handler's result.
