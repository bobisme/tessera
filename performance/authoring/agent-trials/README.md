# Matched agent pilot

On 2026-12-20 the trial operator ran eight fresh `openai/gpt-6.2-sol`
sessions, one per task and arm. The operator reports that agents were
instructed to use only the harness actions and were not given the judge
or solution. The logs capture the harness exchange; they do not include
the complete model prompt or verify activity outside the harness.
There were no human trials.

| Trial | Task | Arm | First submission | Calls / replies | Format errors | Context | Requests | Replies | Total visible | Final source |
|---:|---|---|---|---:|---:|---:|---:|---:|---:|---:|
| [0](trial-0.jsonl) | Quota | Source | Pass | 3 / 3 | 1 | 163 | 153 | 93 | 409 | 64 |
| [1](trial-1.jsonl) | Quota | Pipeline | Pass | 4 / 4 | 1 | 2,209 | 38 | 435 | 2,682 | 64 |
| [2](trial-2.jsonl) | Quota | Glyph | Pass | 3 / 3 | 0 | 2,202 | 27 | 423 | 2,652 | 64 |
| [3](trial-3.jsonl) | Quota | Graph | Pass | 4 / 4 | 1 | 2,211 | 38 | 435 | 2,684 | 64 |
| [4](trial-4.jsonl) | Direction | Source | Pass | 3 / 3 | 1 | 166 | 151 | 93 | 410 | 63 |
| [5](trial-5.jsonl) | Direction | Pipeline | Pass | 4 / 4 | 1 | 2,212 | 38 | 366 | 2,616 | 63 |
| [6](trial-6.jsonl) | Direction | Glyph | Pass | 3 / 3 | 0 | 2,205 | 27 | 354 | 2,586 | 63 |
| [7](trial-7.jsonl) | Direction | Graph | Pass | 3 / 3 | 0 | 2,214 | 27 | 354 | 2,595 | 63 |

All eight first **submissions** passed the exact edit check and all 33
judge cases. There were no resubmissions, post-submission repair actions,
source lookups or view refreshes. Five trials did have a pre-submission
repair: the first request nested its parameters under the action name,
and the harness required a top-level `action` field. This is a request
format error, with no judgment about the Tessera edit. No trial used the
public sample action.

Tokens count the full context, requests and replies in the recorded JSON
with `tiktoken 0.12.0/o200k_base`. The initial source has 64 tokens in
every arm. Source tokens are reported separately. Backend setup, workflow
and judge RPC counts are in each log. The measurement excludes the
external agent prompt, shim invocation, provider accounting, reasoning
and private judge traffic. It is not a model billing or editor UI measure.
The full derived view context accounts for most of its visible cost.
One run per cell does not establish an accuracy, error-rate, or effort
difference across views.

The transcript files are the unchanged safe harness logs from the eight
trials. All replayed byte-for-byte with the starter source SHA-256 recorded
in the logs, seed `2903`, and compiler `ff0aaa02`. To recheck, follow the
[build and tokenizer setup](../README.md), then run:

```sh
target/authoring-venv/bin/python performance/authoring/agent-trials/replay.py \
  target/debug/tessera
```

See the [separate investigation](../../../notes/investigations/authoring-agent-trials/report.md).
