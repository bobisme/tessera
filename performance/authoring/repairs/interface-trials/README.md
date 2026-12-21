# CLI and editor trials on the five frozen package repairs

[Checked investigation report](../../../../notes/investigations/bn-1k2m/report.md)

All ten current sessions passed the first submission. The frozen source
sessions also passed all five. CLI supplied both saved source buffers plus a
`tessera context report main --budget 1200` page. The editor arm asked the
real LSP `tessera/viewDelta` endpoint for graph views and showed source with
the endpoint error when a view was unavailable. Both used the frozen judge
and the same source-edit interface as the pilot.

Each cell lists **cold + warm = total visible tokens** and links to a log.

| Task | Frozen source | Current CLI | Current editor |
|---|---|---|---|
| Shape | [346 + 444 = 790](../pilot/shape-source.jsonl) | [792 + 103 = 895](shape-cli.jsonl) | [1,617 + 147 = 1,764](shape-editor.jsonl) |
| Contract | [376 + 91 = 467](../pilot/contract-source.jsonl) | [823 + 91 = 914](contract-cli.jsonl) | [2,064 + 189 = 2,253](contract-editor.jsonl) |
| Sharing | [329 + 90 = 419](../pilot/sharing-source.jsonl) | [702 + 90 = 792](sharing-cli.jsonl) | [1,792 + 159 = 1,951](sharing-editor.jsonl) |
| Numerical | [367 + 130 = 497](../pilot/numerical-source.jsonl) | [762 + 265 = 1,027](numerical-cli.jsonl) | [461 + 466 = 927](numerical-editor.jsonl) |
| Multi-edit | [366 + 145 = 511](../pilot/multi-source.jsonl) | [787 + 145 = 932](multi-cli.jsonl) | [1,755 + 201 = 1,956](multi-editor.jsonl) |
| **Total** | **2,684** | **4,560** | **8,851** |

The CLI arm used 1.70× the frozen source tokens; the editor arm used 3.30×.
The editor was cheaper than CLI on the numerical task, where both editor
buffers fell back to source. On the other four tasks each editor participant
read the library source after receiving a full graph. The application fell
back in all five tasks. No participant asked to refresh a view, so these
runs give no estimate of warm delta savings. The numerical editor session
observed the intended checked overflow on a public example; it then passed
the private judge on its first submission. The CLI sessions had no harness
request errors.

Each submission cost 24 visible tokens in all three cohorts. Private
verification cost 25/25/26/30/49 backend commands-by-task (149 case runs,
five checks, one extra graph inspection per cohort). Public checks and
samples are counted separately in the log footers. No resubmissions or
post-submission repairs were needed. No elapsed-time or proof cost is
inferred from backend command counts.

## Provenance and replay

- Ten fresh OpenCode subagents, one `openai/gpt-6.2-sol` session per cell.
  [Runner records](runner.jsonl) include session IDs, model selection,
  actual shell inputs and outputs, and the provider usage recorded by OpenCode.
  The fixed prompt was the [pilot prompt](../pilot/README.md#provenance),
  with the command changed to `sh /home/bob/src/tessera/.maw/workspaces/bn-1k2m/target/interface-relays/CELL`.
  Restriction to the relay was by instruction. All recorded tool calls used
  the assigned relay.
- Current executable: Linux CPU debug build from `f4b37483`, SHA-256
  `83de8b549c4610060bdf857ce28ea65f3456603e6d6023486f7dcb0d3ac928b8`.
  The frozen source pilot used a different binary (`1a72aaa`).
  Both used seed 2903 and `tiktoken 0.12.0/o200k_base`. No control runs are
  pooled with either sample.
- The first CLI relay regenerated the temporary directory at each replay.
  Absolute context anchors and path-bound cursors changed, so seven calls
  across shape, contract and sharing were rejected before a request reached
  the trial. Those same three sessions resumed after the fix. The runner
  records retain rejected calls and outputs in sequence. The only follow-up
  prompt was: “The relay replay fault has been fixed. Continue the same
  trial through the same permitted relay, using the initial context already
  in your transcript. Do not ask for the initial context again; send your
  first JSON action. The tool restriction remains in effect. Return only
  terminal status.”
- Comparable visible tokens count one context and the actual request/reply
  payloads that reached the harness. On that basis CLI used 4,560 and editor 8,851.
  Counting actual shell command strings and returned text instead, including
  wrappers and rejected calls, CLI used 6,745 and editor 9,549. This second
  count has no frozen source counterpart. Provider accounting in the runner
  records is separate; it includes prompt history and cache fields.
- Each current log replayed byte for byte with the current executable, and
  each source log replayed byte for byte with the pilot executable.
  Trials use the same tasks and judge as the pilot. With one session per cell,
  a prior baseline, a different binary, and interrupted CLI runs, use the
  results descriptively. The trial exercised the LSP protocol without an
  editor GUI.

From the repository root after the [CPU setup](../README.md#cpu-setup-and-regression-controls):

```sh
harness=performance/authoring/repairs
"$python" "$harness/interfaces.py" target/debug/tessera controls
"$python" "$harness/interfaces.py" target/debug/tessera replay \
  "$harness"/interface-trials/{shape,contract,sharing,numerical,multi}-{cli,editor}.jsonl
```

Exact CLI replay requires the original executable and the same absolute
`TMPDIR` as the recorded context anchors. Use `controls` on a different
machine. Every scripted control rejects the unchanged starter and accepts
the prescribed repair ([control results](controls.jsonl)). Regression tests
also exercise real warm LSP deltas,
malformed actions and exact reconstruction of the path-bound CLI context.
