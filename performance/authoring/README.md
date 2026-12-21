# Tessera authoring baselines

Build the CPU binary and replay from the repository root:

```sh
mkdir -p target
export TMPDIR="$PWD/target"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2
cargo build --offline --locked --bin tessera
python3 performance/authoring/baseline.py target/debug/tessera
```

The [retained output](baseline.txt) used compiler snapshot `ff0aaa02`.
Add `--verbose` for unabridged inspection and check output. The driver creates
fresh scratch files for every workflow and checks positive and negative cases.
CLI counts include expected failures and oracle calls. One file write means one
whole-file edit or creation; copying the starter tree is setup. These counts
describe a scripted path, with deliberate faults, rather than a person's rate
of errors or time to complete a task.

| Workflow | Steps exercised | CLI calls | File writes |
|---|---|---:|---:|
| [Statistics pipeline](fixtures/statistics.tes) | Create a report, run and inspect it, fix an unknown binding, check another input and exercise empty input | 5 | 3 |
| [Checked helper](fixtures/selection.tes) | Discover a dependency export, create and import the helper, propagate its requirement to the entry, run and inspect, fix a private import, check duplicate and short inputs | 8 | 5 |
| Decoder | Run and inspect `examples/decoder.tes`, change two attention scales to one named value, fix a typo, compare every gradient field with the equivalent literal edit, detect a stale scale | 8 | 6 |

The first two workflows need no application driver. The decoder replay
generates flat CPU tensors in Python; it does not use the training driver,
CUDA, a dataset download, or a model checkpoint. Its literal reference is a
regression oracle for this edit, with shared compiler behavior on both sides.
`check --no-lean` exercises contract analysis and skips Lean proof checking.

### Findings by observed severity

1. **Silent behavior changes:** one of the deliberately broken edits (decoder
   scale on only one head) completed with exit 0. Comparison caught it. The task
   involves two sites for the scale and one long input/output layout declaration.
2. **Cross-file contract maintenance:** one workflow needed two source files.
   The helper and caller each state the minimum length and output shape. The
   helper repeats the quota in its result type, requirement, postcondition and
   `take`. An unannotated caller failed analysis; its short-input error after the
   fix points to the caller's own requirement. The broken import named both
   import sites and the dependency's export module.
3. **Misspelled names:** two workflows reported a line and the unknown name.
   Empty statistics input also located the division, in the mean helper; that
   observation does not specify a desired empty-input policy.

The frequencies are counts in the three fixtures. A hypothesis for later
testing is that explicit shared parameters and direct navigation from a
call-site error to the unmet requirement reduce repairs on larger examples.
See the [investigation](../../notes/investigations/authoring-baseline/report.md)
for the evidence and scope.

## Matched source and view tasks

Replay two frozen ranking edits through each arm, with and without a forced
bad first submission:

```sh
export UV_CACHE_DIR="$PWD/target/uv-cache"
export TIKTOKEN_CACHE_DIR="$PWD/target/tiktoken-cache"
uv venv --python 3.12 target/authoring-venv
uv pip install --python target/authoring-venv/bin/python tiktoken==0.12.0
target/authoring-venv/bin/python performance/authoring/matched.py target/debug/tessera
```

All arms start from [identical source bytes](fixtures/ranking.tes). `quota`
changes the size of the most-frequent group, and `direction` changes the
rank order of the least-frequent group. The independent Python oracle checks
33 CPU inputs per submission, including ties, repeated or signed keys, short
inputs and seeded generated cases. The source judge also checks the exact
edit to catch unintended comment, layout, and binding changes. These tasks
exercise the two edits that the reviewed view API supports. The package
helper and tensor decoder workflows use the source/CLI baseline, because
the view API does not support them.

### Scripted control results

[Full results, seed 2903](matched.jsonl). Each entry below is total visible
tokens for the direct edit / forced repair workflow.

| Arm | Quota | Direction | Calls and replies each, direct / repair |
|---|---:|---:|---:|
| Source | 324 / 344 | 326 / 346 | 2 / 3 |
| Pipeline | 2,659 / 2,755 | 2,593 / 2,689 | 3 / 5 |
| Glyph | 2,652 / 2,748 | 2,586 / 2,682 | 3 / 5 |
| Graph | 2,661 / 2,757 | 2,595 / 2,691 | 3 / 5 |

All eight direct controls passed their first submission. All eight repair
controls deliberately submitted the unchanged program first and passed on
the second submission. The unchanged program failed 26 quota cases and
19 direction cases. The repair path included one explicit source lookup
for each derived view, followed after submission by one source edit or two
review actions. Final source was 64 quota tokens or 63 direction tokens in
every arm. The largest token cost was the initial full JSON view, including
its dictionary. These data describe the matched harness paths and the
unfiltered session API. They do not measure people, agents, or the editor's
rendered UI.

### Running an agent trial

```sh
target/authoring-venv/bin/python performance/authoring/matched.py target/debug/tessera \
  --kind agent --arm glyph --task quota --seed 2903 --log target/authoring-trial.jsonl
```

Each run emits task instructions and the assigned representation, then reads
one JSON action per line and returns a JSON reply. For example,
`{"action":"sample","input":[3,5,3,7,3,5,11]}` runs a public example, and
`{"action":"submit"}` scores the current revision. A trial ends on success,
at 3 submissions or 16 actions, or at EOF. Its private log records all
messages, results, the seed and the input source hash.

For a matched study, have a separate operator run the harness and keep the
judge source, expected patch, seed, scores and other arms out of participant
context. Assign fresh sessions or counterbalance task and arm order; repeating
an edit on the same source lets participants remember the answer. Use the
same built binary, seed, allowed external context and budgets for each
comparison. Report starts, missing submissions, budget exhaustion, failed
edits and resubmissions. Use pseudonymous trial labels in filenames.

`o200k_base` counts each visible context message, action request and reply
once, including JSON encoding. The total excludes the post-trial summary,
protocol framing and private oracle traffic; backend setup, workflow and
judge call/reply counts are recorded separately. Source token counts are
reported separately to avoid double-counting source already visible in
context or tool responses. `navigation` counts explicit source lookups or
view refreshes. `repairActions` counts actions between a failed submission
and the next submission or stop. Provider totals can count repeated
context re-ingestion, system prompts, caching and reasoning tokens that this
harness cannot see; retain those separately when the agent runner has them.

The [agent pilot](agent-trials/README.md) records eight fresh agent sessions
on these tasks, one per task and view. These eight cells define the
ranking benchmark. Scripted controls are scored separately.

The [held-out package repairs](repairs/README.md) extend this baseline with
five tasks, genuine-trial instructions, separate scripted regression controls
and a replay report for the four arms.

### Comparing views

After the build and tokenizer setup above, replay the retained agent pilot:

```sh
target/authoring-venv/bin/python performance/authoring/compare.py target/debug/tessera \
  --agent performance/authoring/agent-trials/trial-*.jsonl
```

Supply the same Tessera binary used for the trials and their shared judge
seed (`--seed`, default `2903`). Each input must be a full `matched.py` JSONL
log with the declared participant type. The command checks starter hash,
seed and tokenizer, then compares each transcript byte-for-byte against
replay. This checks the assigned task and arm, the visible context, the
judge replies and all recorded metrics. A duplicate path, log with no
footer, or mismatch fails the command with the affected filename.
The declarations and the operator's study protocol establish participant
provenance; replay verifies the exchange with the supplied binary.

The JSON report groups agent trials by task and view. `missingInputs`
flags absent logs overall and per cell. The optional `--human` input is
excluded by default and has no bearing on agent acceptance. The counts distinguish starts,
partial trials, missing submissions, and passed or failed first submissions.
A trial that ends at EOF before passing or exhausting a budget is partial;
`firstPass` is `null` when there was no submission. The per-trial metrics
include the failed attempts, repairs, navigation, calls and replies, and
source and visible token counts defined above.

To run the regression checks with the same setup:

```sh
target/authoring-venv/bin/python performance/authoring/test_compare.py
```

### Other authoring experiments

The [earlier agent experiment](../agents/README.md) compares
Rust, Tessera pipelines and synthesis on different tasks and a different
snapshot. The [prior tokenizer experiment](../../notes/brainstorm.md#what-a-glyph-costs)
counts representations, without trial results for these edits.

### Checking the investigation reports on a fresh checkout

Git does not retain the empty directories or ignored lock files that
Investigation expects. From the repository root, recreate them and check
both reports:

```sh
for workspace in notes/investigations/authoring-baseline \
                 notes/investigations/authoring-agent-trials; do
  mkdir -p "$workspace/cache" "$workspace/local" "$workspace/exports" \
    "$workspace/state/events" "$workspace/state/checkpoints" \
    "$workspace/state/locks" "$workspace/state/staging" "$workspace/state/tmp"
  touch "$workspace/state/locks/commit.lock"
  for case_dir in "$workspace"/state/cases/*/; do
    touch "${case_dir}commit.lock"
  done
  investigation --workspace "$workspace" report check "$workspace/report.md" || exit 1
done
```
