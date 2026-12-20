# What did eight matched agent authoring trials show about correctness and visible tool cost?

**Final.** Case `case-s1s`, closed 2026-12-20. Answer `concl-3bj`, validated by a review in a separate session (`rev-37s`).

## Summary

Eight agents passed on their first submission. Five corrected a request format
error before submitting. The full derived-view JSON exchanges cost 2,586–2,684
visible tokens versus 409–410 for source. One run per cell and no human trials.

**What to do:** Use the [full trial logs and replay](../../../performance/authoring/agent-trials/README.md)
to reproduce the pilot. Keep the human comparison open.

## Findings

### 1. Every first submission passed the judge

The quota trials passed in source (`obs-2bh`), pipeline (`obs-2qy`), glyph
(`obs-yya`) and graph (`obs-20u`). The direction trials also passed in source
(`obs-27z`), pipeline (`obs-1j6`), glyph (`obs-2gg`) and graph (`obs-1d6`).
Each passed all 33 cases and the exact edit check, with no resubmissions,
post-submission repairs, or explicit navigation. Calls and replies each
ranged from three to four.

### 2. Five agents corrected the shape of their first request

The source trials, both pipeline trials, and the quota graph trial sent
one incorrectly structured request each. This was a harness format error
before scoring. For example, the pipeline quota trial sent:

`performance/authoring/agent-trials/trial-1.jsonl` line 2 (`obs-1ml`):
```text
{"kind":"request","tokens":11,"text":"{\"prepare\":{\"operation\":3,\"value\":2}}"}
```

### 3. The derived-view context dominated visible token cost

Quota: source 409, pipeline 2,682, glyph 2,652, graph 2,684 visible tokens
(`obs-2bh`, `obs-2qy`, `obs-yya`, `obs-20u`).
Direction: source 410, pipeline 2,616, glyph 2,586, graph 2,595 visible tokens
(`obs-27z`, `obs-1j6`, `obs-2gg`, `obs-1d6`).
The [per-trial table](../../../performance/authoring/agent-trials/README.md)
gives separate context, request, reply and source counts. The counts include
the full JSON view dictionary where the harness supplied it.

## Limits

One run per cell and no human trials. The trial operator reports that fresh
GPT-6.2 Sol sessions received only the harness interaction task and no
judge or solution (`obs-2e1`). The logs establish what entered and left the
harness; they do not contain the full model prompt. Harness-visible tokens
exclude provider and editor costs. These measurements do not estimate an
accuracy, error-rate or effort difference between views.
One model and one trial per cell; no inference about humans or general
success rates.

## What would change this

A transcript mismatch would change the evidence for this pilot. Repeated
trials, a rendered or filtered interface, or human trials would test how
far these results transfer.

---
Terms: An arm is the starting representation assigned to a trial. A visible token is a unit counted by the fixed tokenizer from the harness exchange.
