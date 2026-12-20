# Where do substantial Tessera authoring workflows incur repair and navigation costs?

**Final.** Case `case-2xd`, closed 2026-12-20. Answer `concl-188`, validated by a review in a separate session (`rev-29r`).

## Summary

In three scripted CPU workflows, a decoder edit produced the wrong gradients
without an error. The checked helper required a matching requirement on its
caller. Binding errors named a source line in both fixtures that used one.
In matched scripted edits, the full JSON views took more visible tokens than
the source arm. No matched participant data in this case.

**What to do:** Replay the [fixtures](../../../performance/authoring/README.md).
See the [separate agent pilot](../authoring-agent-trials/report.md) for
participant evidence.

## Findings

### 1. The decoder accepted a one-head scale change

The eight-call workflow compared the complete gradient output with a
two-head literal edit. The single-head change exited successfully but failed
that comparison.

`performance/authoring/baseline.txt` line 47 (`obs-kkp`):
```text
  one-head edit differs from the two-head reference
```

### 2. The checked helper required a caller change

The eight-call workflow modified both the caller and helper. The package
checker rejected the call until the caller stated the same length bound.

`performance/authoring/baseline.txt` line 16 (`obs-1bi`):
```text
    <scratch>/analysis/src/selection.tes:4: smallest: helper contracts: cannot establish line 1: requires input length ≥ 4 for %0
```

### 3. Statistics exposed the typo and the empty-input division

The five-call workflow located both failures. The empty-input error points
inside the mean helper.

`performance/authoring/baseline.txt` line 10 (`obs-1kl`):
```text
    statistics.tes: line 2: Div %3 %4: division by zero at index 0 (from %3)
```

### 4. Full view context dominated the token count

The direct quota edit used 324 total visible tokens in the source arm versus
2,652–2,661 total visible tokens across the three derived-view arms (`obs-2tg`).
The direct direction edit used 326 total visible tokens in the source arm
and 2,586–2,595 across the derived-view arms (`obs-19g`). All direct controls
passed. See the [per-arm output](../../../performance/authoring/matched.jsonl).

The forced repair ran one lookup in each derived-view arm, then two review
actions (`obs-3qh`). The source arm had no lookup and used one edit. All forced
repairs passed at the second submission. Those paths were prescribed.

## What else we considered

The hypothesis that shared parameters and direct navigation reduce repair
work (`hyp-gee`) is open. The replay makes the problems visible, but it
prescribes the edits and repairs.

## Limits

Three fixtures; faults were planted. Counts describe their CPU replays on
`ff0aaa02`. The decoder oracle uses the same compiler and checks
two weight sets. The helper check skips Lean. The prior agent pilot
(`obs-1z8`) used different tasks and compared Rust, Tessera pipelines and
synthesis. The ranking controls measure the raw service payload, including
the source dictionary, using `o200k_base`. They do not measure editor
rendering, repeated model ingestion, or human effort.
Scripted edits do not establish human or agent first-pass success. The
measured derived-view cost includes the full JSON response.

## What would change this

Independent review can catch errors in what the replays assert. Matched
participant runs can establish whether these costs matter during actual
authoring, and whether the views reduce them.

---
Terms: A checked helper declares conditions on its inputs and result. A gradient describes how the loss changes as a parameter changes.
