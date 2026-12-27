# What an observation means

Design decisions for `bn-ons8`, `bn-30z4` and `bn-36j3`. These rules apply
to the proposed observation interface. Existing `inspect` explicitly prints
values; it is **not** a safe source of redacted telemetry.

## Names, locations and identity

Use a **build-scoped dictionary**. The following are logical keys; the
writer interns them as small integers within the artifact. Readers qualify
all local IDs with the dictionary ID. Never join two traces on `%3`, a
display name, a span, a pointer or a server revision number alone.

| Object | Key within its owner |
|---|---|
| Package instance | Resolved source origin, exact revision or local tree digest, resolved dependency edges and feature choices. A dependency alias is an edge label. |
| Module | Package instance and canonical package-relative module path. For a standalone file use its logical root and relative path. |
| Source snapshot | Module, exact bytes digest, source encoding and newline convention. Unsaved editor text has its own digest. |
| Definition | Module, lexical owner, declaration kind and declared name. Reject duplicates during resolution. Re-exports point to the original definition. |
| Source site | Definition, syntax role and child path in the parsed tree excluding trivia. A call site, branch arm and contract clause each have their own site, even if their text is identical. |
| Specialization | Definition, instantiated types, ranks, static shape bindings, effect and numeric policies and target features used to specialize. Dynamic extents are observations, unless they select a specialization. |
| Logical operation | Specialization, origin sites including inline call paths, operation role and local plan ID. Allow many-to-many mappings. |
| Physical work | Executable variant and local work ID; record eligible alternatives separately from the choice actually executed. |

The build dictionary binds the root, ordered source snapshots and dependency
closure, entry, compiler/runtime and schema versions, lowering and optimization
options, target, numerical policy and instrumentation that changes code.
Use a versioned canonical encoding with sorted keys, explicit lengths, no
host paths and no timestamps. Separate a recipe digest from the identity of
the emitted artifact: include a code digest or an interpreter/plan digest in
the latter. A run also records the effective capture policy, actual backend,
runtime options and environment compatibility data when permitted. A build
ID is a lookup key, never a proof of equivalence or authorization.

### Worked edit sequence

These proposed modules use `s` as a local alias. In this example the
compiler shares a pure computation across two call sites.

```tessera
use stats as s
report(xs) ←
  μ ← s.mean(xs)
  ⟨left: μ ∥ right: s.mean(xs)⟩
```

| Revision | Resolution and what a comparison may claim |
|---|---|
| A | `report/binding[0]/rhs` and `report/result/right` resolve to `stats.mean`. Both sites point to one plan operation. Two references, one physical evaluation. |
| B, whitespace edit | New snapshot and build. Same trivia-free definition tree and unique sites permit a structural match. Recompute ranges. |
| C, rename `mean` to `average` | New declaration key. With a recorded refactoring map, display a rename candidate. Without one, show removed/added; identical bodies in two libraries are ambiguous. |
| D, change a helper called by `average` | Even if `report` text is unchanged, the dependency closure changes. Match the caller for navigation, mark dependency drift and keep separate runtime and proof results. |

For comparisons, classify matches as `exact`, `structural`, `candidate` or
`unmatched`. Only exact build-local identities can be substituted in event
joins. Structural comparisons require unique, unchanged syntax and resolved
bindings; a changed dependency is an explicit comparison dimension. Never
blend ambiguous sites into a coverage trend.

Store zero-based, half-open UTF-8 byte ranges in the **original snapshot**
with a line index. In `  μ ← s.mean xs`, `s.mean` is bytes `[9,15)` and
UTF-16 columns `[6,12)`. Convert both endpoints for the editor; the CLI
displays one-based lines. Verify snapshot identity before navigation.
If only a line is known, label the location `line`; if the old snapshot
is unavailable, show the permitted module/revision and `source unavailable`.
Never underline a guessed token in the new file.

Current [name spans](../../src/names.rs) and the [LSP conversion](../../src/service/lsp.rs)
provide a starting point. Token lookup and expression attribution are
different: the latter needs origins recorded during parsing and expansion,
before sharing erases the distinction between sites. Coordinate with
`bn-sv9x` and `bn-1igk`; the single-file prototype can use line precision.

## Evaluation and effects

**Choose passive selectors first.** Let an operator name an existing binding
or call in a capture request, for example mapping the loss binding to
`training.loss`. Bind the selector against a specific build. Report an
ambiguous or missing selector before launch. No new `observe` keyword.
Do not insert a use into the application graph or require a user to
maintain logging statements. The [checked integer binding summary API](collection.md#passive-binding-summaries)
implements this for authored local bindings and budgeted scalar/vector
summaries.

| Case | Decision |
|---|---|
| Two `print` calls with identical arguments | Preserve order and both effects; distinct attempts even if arguments share storage. |
| Unused `1 ÷ 0` | Preserve the selected execution mode's semantics. If it evaluates and fails, report the failure. If it lawfully omits the expression, return `unavailable`; a selector cannot force it. |
| Two pure calls sharing a result | Preserve both source origins. Emit one physical completion; no fictional second call duration. |
| Requested value exists only inside a fused loop | Return `not_materialized`. Offer a separate, explicitly selected diagnostic plan if permitted. Label its results with that plan's identity and cost. |
| Diagnostic sink fails before an application error | Preserve the original error and exit status. Surface a separate collection failure to the operator when possible. A missing terminal record means incomplete. |
| Simulation | Collector operations never consume application randomness, advance virtual time, create scheduler choices or trigger modeled faults. |

If calculating a norm is itself part of the program, return it explicitly.
A future mandatory audit write would be an application effect with a failure
contract. Passive telemetry cannot provide that guarantee. Timing and real
scheduling can change under instrumentation; compare equivalent inputs and
explicit schedules, not physical interleavings across independent runs.

The host owns the sink and grants a separate, narrow capability to the
runtime. Application code cannot acquire it through imports. Collector code
has no access to application effect dispatch and cannot trace itself.
Reading an authorized, immutable trace snapshot is an ordinary declared
effect. Queries cannot subscribe recursively to the run being queried.

## Data policy

**Off by default.** Opt-in diagnostic mode starts with operation kinds,
opaque IDs, outcome codes and collection health. No raw values, dynamic
paths, exception messages, source text, tensor dimensions, arbitrary labels
or stable user identifiers by default. Treat timing and counts as potentially
sensitive metadata. Limit access to the run owner unless delegated.

The effective grant is the intersection of application restrictions, host
policy, requester permissions and sink permissions. Deny wins. An agent
cannot expand the host grant. Missing or unrecognized classification means
withhold. Run policy can narrow an artifact further; relaxing it cannot
recover omitted fields. Apply the policy to static dictionaries as well as
dynamic records, **before** formatting, buffering, hashing or exporting.

| Data | Allowed under an explicit grant | Always reject or withhold |
|---|---|---|
| Public scalar | Selected value within budget | Unrequested neighboring values |
| Dynamic path or error | Stable operation and error class | Raw OS error text under metadata-only policy |
| Sensitive tensor | Specifically authorized coarse shape category | Raw elements or unapproved norm, length or exact shape |
| Secret or secret-derived value | A constant `withheld` marker if even presence is authorized | Contents, hashes, previews, interpolated text and derived summaries |
| Unknown native result | Approved operation outcome | Unclassified return value and arbitrary labels |

Propagate the most restrictive classification through fields, formatting,
aggregations and selection. If a sensitive branch, index or shape controls
an observation, protect the dependent metadata too. If the compiler cannot
establish safety, suppress the field or region. No implicit declassification.
These controls do not establish freedom from timing or other side channels.
For sensitive workloads that require stronger guarantees, disable recording.

**Negative fixture:** a request contains a password, the exception echoes
its URL, and a retry label is derived from that URL. With an authorized
generic error class, only `request_failed` survives. The console, JSON,
coverage labels, crash artifact, query index, replay inputs, suggested test
and external exporter must contain neither the URL nor a fingerprint of
it. An authorized tool may show `reason=policy` without the protected name.
No fallback to `Debug`, `Display`, raw stderr or a broader sink on failure.
If the response is essential to replay, mark the recording incomplete.

Local retention has both time and size limits. Expire source maps, indices,
cached results and blobs with their owning artifacts; retain a shared blob
only while another independently authorized reference exists. Recheck
permissions on read and before export. Copies already exported require
their own retention policy. Do not promise that deleting an index removes
independent copies. No remote export, process dump ingestion or credential
storage in the first slice.
