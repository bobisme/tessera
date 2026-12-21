# Five repair tasks, four views

The [checked report](../../../../notes/investigations/bn-2fyh/report.md)
covers 20 fresh `openai/gpt-6.2-sol` sessions in OpenCode, one per task
and view. Each cell below links to the transcript and lists visible tokens
and calls. All first submissions passed. There were no post-submission
repairs. Every call received a reply.

| Task | Source | Pipeline | Glyph | Graph |
|---|---|---|---|---|
| Shape | [790 / 3](shape-source.jsonl) | [1676 / 3](shape-pipeline.jsonl) | [1674 / 3](shape-glyph.jsonl) | [1677 / 3](shape-graph.jsonl) |
| Contract | [467 / 2](contract-source.jsonl) | [2573 / 4](contract-pipeline.jsonl) | [2571 / 4](contract-glyph.jsonl) | [2171 / 3](contract-graph.jsonl) |
| Sharing | [419 / 2](sharing-source.jsonl) | [1870 / 3](sharing-pipeline.jsonl) | [1870 / 3](sharing-glyph.jsonl) | [1870 / 3](sharing-graph.jsonl) |
| Numerical | [497 / 3](numerical-source.jsonl) | [886 / 6](numerical-pipeline.jsonl) | [817 / 5](numerical-glyph.jsonl) | [817 / 5](numerical-graph.jsonl) |
| Multi-edit | [511 / 2](multi-source.jsonl) | [1871 / 3](multi-pipeline.jsonl) | [1869 / 3](multi-glyph.jsonl) | [1872 / 3](multi-graph.jsonl) |

Each derived arm requested the library source once on each integer task.
The numerical task fell back to source on both files, and each derived
arm observed one sample error before submission. The imported application
file fell back on every task. These were source edits with different
initial context. The new `context` command was outside the trial.

## Provenance

The operator used the following prompt, replacing `CELL` with the transcript
basename without its extension:

> Benchmark participant. Only tool permitted: shell command `sh .maw/workspaces/next-lead/target/trials/ask CELL` for context then same command with one single-quoted JSON action argument per call. Solve through this interface only. No other commands/files, no tracker changes. Return only terminal status.

The shell relay reconstructed each exchange from its prior requests on
each call and checked the previous messages for equality. Participants
received the harness output and a terminal marker. Access was restricted
by instruction; the harness cannot attest to outside activity. No
interruptions were reported. Provider-level usage is unavailable.

The operator replayed all JSONL files byte for byte with seed 2903 and
the same Linux CPU debug binary (source snapshot `1a72aaa`, SHA-256
`31ecc48afabc87cf7bce42855b5db6f83e814ea60d25ff1ab0e30421e84abace`).
The [replay command](../README.md#operator-instructions-for-genuine-trials)
requires that exact binary. Rebuilding elsewhere can change its digest.
To check the counts without it, sum the token fields in the final
`metadata` record of each log, grouped by `arm`.
