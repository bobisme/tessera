# What did the five matched repair tasks cost each agent view?

**Final.** Case `case-llo`, closed 2026-12-21. Answer `concl-1vx`, validated by a self-review in the same session (`rev-1js`).

## Summary

All 20 first submissions passed. Source used the fewest visible tokens
across the five tasks (`obs-286`). Each task and view had one Sol session.

## Findings

The source sessions used 2,684 tokens in total. Each other view used
more than 8,400. The totals include the initial context and both sides of
each harness exchange.

`performance/authoring/repairs/pilot/totals.txt` lines 1–4 (`obs-286`):
```text
source: 5/5 passed, 5/5 first submissions passed, 2684 visible tokens, 12 calls, 0 initial buffers fell back to source.
pipeline: 5/5 passed, 5/5 first submissions passed, 8876 visible tokens, 19 calls, 6 initial buffers fell back to source.
glyph: 5/5 passed, 5/5 first submissions passed, 8801 visible tokens, 18 calls, 6 initial buffers fell back to source.
graph: 5/5 passed, 5/5 first submissions passed, 8407 visible tokens, 17 calls, 6 initial buffers fell back to source.
```

## Limits

Each derived view fell back to source on six of ten initial files. These
trials measure that mixed experience. They cannot establish a general
ranking. The totals exclude model and operator overhead.

## What would change this

A replay mismatch or a correction to the token counts could change this
result. Repeat with complete view coverage before attributing the cost
difference to notation.

Terms: A buffer is one file in the editor. A call is one agent request
to the trial harness. A token is a unit counted by the o200k_base tokenizer.
