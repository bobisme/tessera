# From a failed update to a test

Design for `bn-2x33` and `bn-3uyc`. This is a synthetic incident and a
proposed exact-replay interface. The synthetic F17 scenario is exercised
by the Rust simulation fixture in `tests/simulation.rs`.

## Local replay commands

Capture an explicitly authorized public or synthetic fixture, validate its
dedicated recording, and re-execute it:

```sh
tessera replay record tests/fixtures/replay/text-files.json copy.replay.json
tessera replay check copy.replay.json --json
tessera replay copy.replay.json --json
tessera replay copy.replay.json --experiment changed.tes
tessera replay record tests/fixtures/replay/f17.json f17.replay.json
tessera replay f17.replay.json --json
```

The fixture supplies the source snapshot, entry, JSON argument array,
operator/package/delegated grants, initial virtual state and choice script.
The interpreter resolves only the source snapshot and its embedded
standard-library imports. Application file keys and stdout stay virtual.
The recording is private on Unix, independent of diagnostic trace
sampling, and is not eligible if any required data or the trailer is
missing. Strict replay requires the recorded build. An experiment allows a
changed build or explicitly supplied replacement source, but still requires
compatible dependencies, target, runtime, numerical policy and models.

The [files/2 fixture](../../tests/fixtures/replay/files-v2.json) declares
the atomic rename policy in `initial.atomic_rename` and records a replacement
interrupted by power loss. Exact replay compares the replacement attempt,
recovery under the new task epoch and the interrupted entry boundary.
The filesystem state key includes visible and durable mappings and contents
separately. A files/2 recording must supply the persistence policy even
when atomic rename is disabled (`"unsupported"`). Unsupported models and
mixed file model versions are refused. The F17 scenario still requires
`files/1` and `process/1`.

The local executor admits `text-files/1`, `stdout/1`, ordinary
`random-system/1`, `files/1`, and `process/1`. It compares each request before dispatch,
then compares the modeled outcome and state. A report gives the matched
prefix and the first divergent event; a matched application failure
still counts as successful replay. For F17 the ordered interpreter runs
both reads; the harness uses `files/1` and `process/1` to execute the
truncating update, acknowledge its result, restart, and check preservation.
All three grants must explicitly authorize the virtual configuration key.

## Eligibility

Require an exact entry and build, dependency and runtime identities,
compatible model version, initial state or validated checkpoint, complete
external choices and an authorized input for every required field.
Include target, numerical policy and deterministic operation settings.
The model manifest lists all reachable capabilities and their versions.
An unmodeled native call rules out complete replay across that call.

| Capability | Required observations or equivalent deterministic state |
|---|---|
| Files, stdin and stdout | Initial contents, permissions, handles and offsets; requested operations, returned bytes, short counts, errors, writes, flushes and persistence transitions |
| Time | Clock epochs, returned values, timer requests, expirations, tie breaks and virtual advances |
| Environment, process | Arguments, variables read, lifecycle, child results, restart boundary and surviving state |
| Ordinary randomness | Version, stream identities, seed and draw order or recorded permitted draws |
| Scheduler | Runnable sets, chosen tasks, synchronization order and wakeups at each modeled decision |
| Network | Endpoint model, request order, response bytes, delivery order, timeouts and connection state |
| Secure entropy | No production secret recording. Refuse dependent exact replay; a synthetic test with test-only entropy is a different run. |

Before execution verify required channel continuity, trailer and links.
An intact dedicated recording can coexist with dropped diagnostic samples.
Instantiate only isolated virtual capabilities. No host fallback, live
writes, outbound requests or use of ambient credentials. Match each request
against the next causally eligible record including arguments, attempt
and task. Apply modeled outcomes and compare observable state. Stop at
the first mismatch with expected and observed site, event and permitted
differences. Unconsumed required events also mean divergence.

Replay establishes agreement with the recorded interactions and failure
under this model. It gives no general guarantee about another filesystem,
all possible schedules, or bitwise floating-point results on a different
device. A recorder error invalidates the affected interval; it does not
change the application's result.

## Rust scheduler replay

`simulation::scheduler::Scheduler::record` enables an ordered in-memory
transcript. `recorded_events` exposes serializable `ReplayEvent`s;
`Scheduler::replay_events` consumes them while the caller supplies the same
Rust task driver, configuration, packet bodies and harness operations.
Dispatch events include the entire sorted runnable set and the recorded
choice, including singleton choices. A missing task diverges before its
dispatch callback. Timer, send, link and loss requests are checked before
queue or link changes. Each admission event carries the full ordered
equal-tick batch, including timer identities, each copy's causal send ID
and the modeled disposition. Replay compares the batch before advancing
time or waking a task. The harness must still supply loss and link requests;
the transcript checks those inputs rather than inventing missing actions.

Temporary external-input blockage can resume. Completion and deadlock
require the corresponding terminal record and refuse unused records.
This interface checks scheduling and delivery metadata: it does not
capture packet bytes or arbitrary Rust driver state, attest provenance,
or accept the scalar entry replay wire format. Diagnostic tracing is
independent of these records.

## Fixture F17

Model `files/1` uses a single task, immediate durable truncation, a failed
write committing zero bytes and restart discarding handles. Initial state:
`config.txt` contains `version=1`. Input: replace it with `version=2`.
The independent requirement is **a failed update preserves the previous
configuration across restart**. A harness records the returned result
outside the restarted application.

```text
event   action                            outcome             durable config
1       read config for diagnostics       version=1           version=1
2       open config with truncate         handle 7            empty
3       write version=2 to handle 7       diskFull, 0 bytes   empty
4       return from update                Err(diskFull)       empty
5       restart                           handles closed      empty
6       read config                       empty               empty
7       check preservation                violated            empty
```

| Recording | Classification and action |
|---|---|
| Complete | Replay all seven events against the original build; confirm the same violation. |
| Sampled, only event 3 retained | Diagnostic only: disk full. Cannot establish earlier truncation or final state. |
| Redacted previous contents | Partial: model truncation and zero-byte write if permitted; cannot establish equality to an unknown original. Never infer the original from the path. |
| Truncated after 4 | Partial: reproduce through the error; restart durability is unobserved. |
| Different build or unsupported model | Refuse exact replay. Offer a separately labeled experiment only with sufficient approved fixtures. |

## Agent workflow

Select F17 by failure class, open the original source snapshot and follow
the failed effect back to `updateConfig`. An illustrative eligibility
report in two views:

```text
F17  build B7  updateConfig  files/1  replayable  7/7 events matched
Preservation violated after restart. First destructive action: open/truncate (#2).
```

```json
{"schema":1,"incident":"F17","build":"B7","model":"files/1","eligibility":"complete","matched":7,"failure":"preserve_previous_after_disk_full","first_destructive_event":2,"source_edit":"review_required"}
```

Failure identity combines entry, violated obligation, triggering error
class and observation boundary. A generic crash, a different error or
preexisting empty file is not a match. Minimize **after** matching the
original recording. Start a new simulation for each candidate; remove
unrelated diagnostic reads, extra tasks, delays and faults, then shrink
the input to distinct valid versions. Keep the restart and one failed
write. Recheck the invariant after every reduction. An essential read
inside application code cannot simply be deleted from a recording.

For this example the diagnostic read is optional harness setup. The
single-task schedule has no choices left to shrink. Here is a proposed
diff using synthetic, public values and a reviewer-approved invariant:

```diff
+sim "failed update preserves the saved config"
+  setup
+    fs.write("config.txt", "version=1")
+  fault
+    next fs.write fails diskFull
+  run
+    outcome ← updateConfig("version=2")
+    restart()
+  expect
+    outcome = Err(diskFull)
+    readConfig() = "version=1"
```

Arm the fault after setup. The original opens the destination with
truncate, so the error assertion passes and the final equality fails.
A candidate that writes a temporary file and replaces only on success
leaves the destination untouched when that write fails. Both assertions
then pass under `files/1`. Run the new test independently against each
revision: the changed file operations would rightly diverge in a strict
replay. Test successful replacement separately to reject a no-op fix.

Require an approved oracle, reproduction on the affected revision and
review of the diff before writing source. Return `missing_oracle`,
`insufficient_recording` or `private_fixture` when appropriate. Never
copy a private payload into a test. A permitted synthetic replacement must
reproduce the same failure before being suggested. Preserve original and
minimized evidence separately, subject to retention.

## Minimize an F17 recording

```sh
tessera replay minimize incident.replay minimized.replay --json
tessera replay minimized.replay
```

The minimizer first matches the original recording in strict replay. It
then runs each candidate in a fresh virtual world and retains the candidate
only if the same entry, preservation obligation, disk-full acknowledgment,
and post-restart check reproduce. The recovery read, failed write and
restart stay in the scenario. The F17 adapter can omit the diagnostic read
and optional harness preamble, remove fault selectors, shorten timer delays,
and shrink a `version=N` replacement while keeping distinct nonempty versions.
A preamble timer and its delivery are removed together. Other recording
families require their own executable failure oracle and reduction rules.

The result is a new replayable recording with private file permissions;
the original is kept intact. `locally_minimal` means every supported
single reduction on the final candidate was tried. It makes no global
minimality claim. If the 256-trial bound intervenes, the best confirmed
candidate is saved with `locally_minimal: false`.

## Propose and review a synthetic regression

Provide standalone, approved-to-share reproductions of the affected and
repaired implementation. For the F17 preservation oracle, each synthetic
source must expose `main(path, replacement)` returning `Result Unit IOError`.
The faulted run uses the `files/1` `writeText` fault and checks the typed
disk-full result, acknowledgment, and retained file across restart. The
success run checks that the repaired entry replaces the file across restart.
The [replay fixtures](../../tests/fixtures/replay/) include example sources.

An explicit oracle approval file for these two synthetic inputs is:

```json
{"schema":1,"classification":"synthetic","oracle":"preserve_previous_after_disk_full"}
```

```sh
tessera replay propose incident.replay affected.tes repaired.tes --oracle approval.json
tessera replay apply incident.replay affected.tes repaired.tes regression.tes \
  --oracle approval.json --review REVIEW_ID
tessera sim regression.tes
```

`propose` first confirms the recorded failure in strict replay, then runs the
native simulations on the supplied synthetic sources. It emits the additive
diff and review ID only after the same obligation fails on the affected
source, passes on the repaired source with the fault exercised, and the
separate successful replacement passes. No incident payload goes into the
diff. `apply` verifies the checks again and requires the review ID for the
same source snapshots and diff. It writes a new standalone source file and
refuses an existing destination.
