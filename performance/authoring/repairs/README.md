# Held-out multi-package repairs

Five frozen tasks compare source, pipeline, glyph and graph. Every task has
the same two-package starter in all four arms. The starter is the negative
fixture; the scripted edit in `judge.py` is an executable positive fixture.
Runtime inputs, the test for shared work and partial-edit controls distinguish
behavioral failures from static failures.

The [CLI and editor follow-up](interface-trials/README.md) uses the same
fixtures and judge with `tessera context` and the LSP `tessera/viewDelta`
endpoint. It compares current sessions with the frozen source logs.

| Task | Starter problem | Verification |
|---|---|---|
| `shape` | Export and caller disagree on the size of the returned window | Package check, smallest three with duplicates, caller's short-input precondition |
| `contract` | Caller cannot establish an imported precondition | Package check, intact library, sorted four-smallest output and checked rejection at caller |
| `sharing` | The two branches sort separately | Both outputs, plus one sort feeding the positive filter and reverse in the executed graph |
| `numerical` | The unscaled intermediate sum overflows before multiplication | Independent ordered F32 oracle, cancellation, empty input, and sum overflow after scaling |
| `multi` | Both strict quotas need changing across the package boundary | Both outputs, unchanged input count, first failure at the low branch and rejection of either partial edit |

The judge runs 24 integer or 29 F32 cases on the application per submission,
including fixed edge cases and 16 generated inputs. The multi-edit task also
runs all 24 inputs against the library directly. The judge uses Python sorting
and round-to-F32 arithmetic and Tessera's typed failure class, operation and
source ownership.
Successful package runs are compared via the CLI's printed result. Package
checking uses `--no-lean`; the suite is a regression oracle, not a proof.

## CPU setup and regression controls

From the repository root:

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
export UV_CACHE_DIR="$PWD/target/uv-cache" TIKTOKEN_CACHE_DIR="$PWD/target/tiktoken-cache"
cargo build -j2 --locked --offline --bin tessera
uv venv --python 3.12 target/authoring-venv
uv pip install --python target/authoring-venv/bin/python tiktoken==0.12.0
python=target/authoring-venv/bin/python
harness=performance/authoring/repairs/run.py
"$python" "$harness" target/debug/tessera --controls > target/repair-controls.jsonl
"$python" performance/authoring/repairs/test_repairs.py target/debug/tessera
```

The 40 control rows are two scripted paths per task and arm. Direct runs
apply the positive fixture and verify. Repair runs navigate once, submit the
unchanged starter, inspect a public case, apply the positive fixture, and
verify again. Both paths edit through the same JSON interface as a participant.
Controls establish that the judge distinguishes the frozen cases. Their
tokens and failure counts should be reported separately from participant runs.

## Operator instructions for genuine trials

1. Preassign one fresh agent session per task and arm (20 cells for one
   replicate). Hold the model snapshot, settings, allowed tools, binary,
   judge seed and budgets fixed. Counterbalance order if replicating.
2. Keep the repository, judge, control outputs, other arms and earlier runs
   off the agent's tool surface and out of its context. The operator starts a
   separate process per session, for example:

   ```sh
   "$python" "$harness" target/debug/tessera --agent --task shape --arm graph \
     --seed 2903 --log target/repair-shape-graph-01.jsonl
   ```

   Relay the first stdout line as the task. Send each actual participant
   request line to stdin and relay the corresponding stdout reply verbatim.
   Keep stdin open while the participant works; close it if they stop early.
   The final reply is followed by EOF after a pass or a budget stop. The
   operator reads the terminal score privately from the JSONL footer.
3. Retain every log, including failure, no submission, exhaustion and early
   EOF. Record genuine session provenance, model, runner, fixed external
   prompts, any interruptions and provider token accounting separately.
   Mark a crashed run with no footer as interrupted and retain the raw
   exchange; it cannot be replay-verified as a completed log.
4. Replay and group the unchanged logs with the original executable:

   ```sh
   "$python" "$harness" target/debug/tessera --replay target/repair-*-01.jsonl \
     --seed 2903 > target/repair-trials.json
   ```

   Replay validates the starter snapshot, binary digest, tokenizer, seed,
   exchange and scores; it cannot verify participant provenance. The report
   includes missing cells and counts starts, passes and no submissions.
   Publish per-trial outcomes including the failed attempts. See the
   [first agent pilot](pilot/README.md) for the retained logs.

## What an arm can do

Each session starts from the two `.tes` buffers, rendered in the assigned
representation. The derived arms use the regular LSP endpoint and full view
dictionaries. Imports and F32 programs cannot render through this endpoint:
the harness shows the real view error and the current source on fallback.
All four library buffers for the integer tasks render; their importing
report buffers fall back. Both numerical buffers fall back. Report view
coverage alongside performance; this is a comparison of views **with
fallback**, with the numerical cell acting as a fallback control. The
single-parameter reviewed view edit is not part of this benchmark; all arms
use the same source editing, package checks and verification.

`source` reads a listed file. In derived arms, `view` refreshes a `.tes`
buffer from its latest edited version. `sample` inspects one named public
input, including failure provenance, and `check` checks the package without
Lean. `edit` updates the permitted package files in one request (the harness
validates the whole edit before writing), and `submit` returns aggregate
judge failures. Private cases and their expected results never appear in
the exchange.

The log counts context, each request and each reply once with
`tiktoken 0.12.0/o200k_base`, including JSON encoding. It splits cold context
from exchanges in the warm session, records refresh request/reply tokens,
and splits totals at the first submission. Warm exchanges do not measure
provider prompt caches or repeat solves of a remembered task. The harness
tracks calls, replies, navigation, tool errors, attempts, resubmissions and
actions after a failed submission. Backend command/view counts are separate.
The budget stops at 24 actions, three submissions or 32,000 visible tokens;
the final exchange can cross the token threshold. A process exits quietly at
early EOF and the log still retains its partial score. Token totals cover
the full harness exchange through verification. External runner wrappers,
system prompts, private judge traffic and provider reasoning are outside that
exchange and require separate reporting.
