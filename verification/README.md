# Checks behind `notes/brainstorm.md`

## Spike 2: stable bounded ranking

```sh
mise x lean@4.36.0 -- uv run --python 3.12 verification/20_proof_reuse.py
cargo test plan::tests
```

[StableTop.lean](StableTop.lean) proves that inserting from right to left, placing the incoming row before ties and retaining only the first `k` rows after each insertion produces the prefix of Lean's stable merge sort. The key lemma: truncating the existing list to `k` before insertion cannot change the first `k` positions afterward. `correct` specializes this to either count direction and strict take. It preserves ordered keys on success and `none` on short input, including the boundary `k = 0` where take always succeeds.

The Rust implementation uses binary search and a bounded vector. It retains the original take node for diagnostics. For `n` distinct keys this uses O(k) auxiliary ranking storage and O(nk) worst-case work for positive `k`; the frequency table still costs O(n) space. The threshold 16 has not been tuned. The differential test enumerates every input of lengths 0–6 over four keys, both directions and cutoffs 0–5: 65,532 comparisons of ordered values or errors. Separate tests cover observable ranks, binary consumers, large cutoffs and glyph equivalence.

**Boundary:** `plan --lean` emits one theorem application per selected pair. The generated claim compares the proposed direction and bound with those of the reference graph for arbitrary ordered count rows. A negative control changes just the candidate direction and requires Lean to reject the proof. This checks local mathematical claims. It trusts graph translation, use counting, the implementation of both Rust algorithms and the correspondence between `none` and runtime errors. It does not prove source semantics, performance or executable correctness.

### Edit experiment

The [driver](20_proof_reuse.py) builds a fresh Lean module once, then reuses it. It times separate Lean processes for all claims, for only unseen claims, and for the union in a single offline batch. The in-memory cache lives only for this experiment with a fixed module and checker. It keys on exact generated claim text including node comments. Normal `run` does no checking or caching.

One local run, wall milliseconds, excluding Cargo build and file creation:

| Edit | New claims | Replay both | Check unseen |
| --- | ---: | ---: | ---: |
| Original Day 1 | 2 | 515 | 476 |
| Switch to glyphs | 0 | 1355 | 0 |
| Most frequent: take 5 | 1 | 1063 | 546 |
| Least frequent: take 5 too | 1 | 714 | 499 |
| Restore original | 0 | 1027 | 0 |

The initial library build took 1,899 ms. Median generation including CLI startup was 4.8 ms. Lean replay totaled 4,673 ms across edits, selective replay 1,520 ms, and a single batch of four distinct claims 472 ms. Importing the module alone took 585 ms. Process timings varied substantially; zero means no Lean invocation. The batch has access to future edits and is only a throughput comparison.

Changing `k` required no edits to the proof, yet checking even one new application incurred substantial startup cost. This trial measures replay latency; the initial human or agent cost of inventing the theorem remains unmeasured.

### Persistent checker

The same command now also starts [Worker.lean](Worker.lean) through [a local Python client](lean_worker.py). The worker imports the theorem once. Each request starts from that immutable environment and elaborates both generated examples anew. No verdict cache or cross-edit batching is involved. The driver checks that a temporary declaration disappears between requests, `sorry` fails, and a valid edit succeeds after rejection. Use only with trusted generated Lean commands: this process is not a sandbox. Restart after changing the library or toolchain.

The following timings come from **one follow-up run** on Linux. Use the fresh-process baseline from this run for comparison; load varied between runs. The shared library build took 345 ms and median plan generation took 0.92 ms. Both are excluded from the check timings.

| Work | Wall time |
| --- | ---: |
| Five edits, fresh process each | 998.2 ms |
| Worker startup | 923.5 ms |
| First five edits on the worker | 57.1 ms |
| Per request across 50 checks (ten passes over five edits) | 3.26 ms median, 4.72 ms p95 |

Counting startup, the worker took 980.6 ms through the fifth edit. This is close to the fresh-process total. Its advantage appears during a longer session. Child CPU time (user + system) was 996 ms for the five fresh checks and 1,291 ms for the **entire** worker including startup, 50 checks and the controls. These totals cover different workloads.

**What does rejection buy us?** Flipping the candidate direction broke the supplied proof at 9.47 ms. The driver searched small inputs and found `[2 2 3 5 7]` at 9.71 ms: the reference chooses `[2 3 5]` (product 30), the edited plan `[3 5 7]` (105). At 18.81 ms Lean had proved the two ordered key lists unequal on the corresponding count rows. These are cumulative times from submitting the bad claim. Python supplied the frequency table and products; Lean checked the inequality on rows. This targeted search handles the Day 1 direction error only.

**Integration:** [`tessera check`](../README.md#check-a-program) starts this worker on the first eligible graph and reuses it for subsequent files in that invocation. `tessera run` remains independent. The warm times above cover the Python driver's local proof applications and pipe communication. They exclude finding new proofs, verifying Rust, building the module, and the CLI's optional bounded comparison. `--against` reports interpreter witnesses; the separate Lean confirmation of a witness above is specific to the experimental direction change.

## Spike 3: reusing checked claims

```sh
uv run --python 3.12 verification/21_session_reuse.py
cargo test -- --include-ignored
```

[The verification interface](../src/verification.rs) separates a graph site (rank and take positions) from its mathematical claim. The current claim compares stable selection and strict take with a stable full ranking on any list of integer keys and natural counts. Reference and candidate directions and bounds are separate fields. Both the Lean export and worker use the same renderer. Lean is the only production backend.

The checker processes distinct missing claims as one batch. Only success issues receipts. Each records the claim, revision, checker version, rule and its actual axiom dependencies. The worker queries `Lean.collectAxioms` on `StableTop.correct`; the Rust adapter permits only `propext`, `Quot.sound` and `Classical.choice`. This covers the imported theorem. Graph translation, the use-count check and the Rust implementation remain trusted.

This experiment uses `--fresh` to isolate a single session with a fixed checker and embedded library. [Spike 21](#spike-21-persistent-lean-receipts) adds reuse across restarts. The CLI resets the session on checker errors. Parse errors do not advance the revision. A sample or comparison failure still allows an independent local proof to be checked and reused.

- **Retained**: active on both the previous and current graph.
- **Restored**: previously checked, absent from the last graph and needed again.
- **Checked**: new this revision. A batch with zero new claims makes no backend call.
- **Inactive**: previously active, now unnecessary. Its receipt stays available for undo.

Every graph is parsed and scanned again, including output references and both binary edges. The positional diff propagates affected operations through both operands. It is a diagnostic: inserting an operation can renumber many slots, and exposing an existing result can remove eligibility without changing any slots. Eligibility comes from the current graph alone.

### Live edit trial

[The driver](21_session_reuse.py) edits one file between synchronous requests to a release build of `check --batch --explain-reuse`. It checks the reported counts and measures wall time from submitting the path to reading `Status:`, including file reads, parsing, checking, reporting and pipes. File writes, Cargo build, samples and `--against` are excluded. One local run:

| Edit | Retained | Restored | Checked | Inactive | ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original, including Lean setup | 0 | 0 | 2 | 0 | 1227.323 |
| Glyphs | 2 | 0 | 0 | 0 | 0.042 |
| Most frequent: take 5 | 1 | 0 | 1 | 1 | 2.382 |
| Least frequent: take 5 too | 1 | 0 | 1 | 1 | 2.351 |
| Restore original | 0 | 2 | 0 | 2 | 0.021 |
| Also return the full descending ranking | 1 | 0 | 0 | 1 | 0.020 |
| Hide it again | 1 | 1 | 0 | 0 | 0.012 |
| Reverse input before counting | 2 | 0 | 0 | 0 | 0.013 |

The driver then changes the descending cutoff through the remaining 14 values in 1–16 and repeats the sweep. The median for a warm request with one new claim was **1.554 ms** (1.323–2.188); the same edits reusing receipts took **0.009 ms** (0.009–0.014). The 36 revisions needed 18 distinct theorem applications in 17 backend calls. None required a manual proof edit. This scripted trial exercises a single existing rule on tiny graphs; it does not estimate proof discovery costs, agent tokens or latency on large programs.

## Spike 4: mixed prefix rules

The [prefix example](../examples/prefixes.tes) uses four families of claims at the same cutoff. Run `cargo run -- check examples/prefixes.tes --input examples/prefixes.txt --explain-reuse` to see the selected sites and per-claim dependencies. The command for Spike 3 now also runs both mixed trials.

All four transformations preserve ordered results and strict failure. The three new [Lean proofs](StableTop.lean) factor out one observation: taking a possibly short prefix of length `k` before applying strict take leaves its result unchanged. `smallest_correct` reuses bounded insertion versus merge sort; `reverse_correct` identifies the reversed suffix; `positive_correct` inducts over the input with a changing quota. The two sorting rules depend on `Classical.choice`, `propext` and `Quot.sound` in Lean 4.36.0. The suffix and filter rules depend only on the latter two.

The [backend](../src/worker.rs) returns evidence keyed by the entire claim, with a separate theorem and axiom list per rule. The session requires the exact requested set before issuing any receipts. Tests cover a partial batch, an undersized candidate for each vector rule, a changed rank direction, edits to one branch, and restoring a previous cutoff. The Rust differential test checks 163,830 input/plan combinations (5,461 inputs × six cutoffs × five producers including both rank directions), plus 30 cases with integer extremes. These tests compare results and error messages. The Lean proofs model failure as `none`; they do not verify Rust execution or error text.

### Mixed edit timings

Each session starts with `take 3` in all four branches. The driver then sweeps 1–16 except 3, and repeats those 15 edits in the same order. The first session changes only the frequency ranking; the second changes all four cutoffs together. Both start with an empty receipt cache. One local release build gave these wall times:

| Scope of edit | Initial check | New claims per edit | First sweep median | Repeat median |
| --- | ---: | ---: | ---: | ---: |
| Ranking alone | 1,254 ms | 1 | 1.390 ms | 0.013 ms |
| All four branches | 1,241 ms | 4 | 5.181 ms | 0.011 ms |

The 62 revisions required no changes to the four established proofs. Adding the three rules did require writing new theorems and implementing and testing the corresponding Rust operations. These numbers measure the cost of applying existing rules to a small graph. They exclude new proof development, sample execution, and any runtime savings from the optimized plans.

## Spike 5: program guarantees

```sh
cargo test --release --lib generated_graphs -- --nocapture
cargo test --test corpus trial -- --nocapture
cargo run -- check examples/prefixes.tes examples/stats.tes --no-lean
```

[The analysis](../src/inference.rs) visits the logical graph in execution order. It assigns vectors symbolic length identities with lower and upper bounds. Sorting and reversal preserve length. Filtering can shrink a vector, and ranking has the same length as its count table. A successful strict take fixes its output length and raises the lower bound on its source. Later operations sharing that length can use the stronger bound. In the current vocabulary no operation makes a vector longer than the input; a future concatenation or expansion primitive must revisit that assumption.

The pass also tracks numeric signs, distinct keys, monotonic order, and scalars that measure a vector's length. Squaring finite values produces nonnegative results on success, so population variance inherits that property. `x / length(x)` does no work on empty input; `sum(x) / length(x)` requires a scalar division even then. No runtime guards are erased.

The `Safety` classification concerns the interpreter's modeled length and arithmetic failures. `Safe` means the pass found no unresolved condition. `Impossible` means a necessary condition contradicts earlier facts, so no execution can return a result. `Conditional` leaves the question open. The analysis is conservative and incomplete: for example, it can leave a multiplication overflow check on `x × (x - x)`. It does not account for allocation, execution time or external input parsing. The pass is tested Rust code; Lean only checks selected optimization claims.

### Validation

The [generated trial](../src/inference/trial.rs) checks 216 three-stage pipelines, 324 binary expressions and three example programs on all vectors of length 0–4 over `0, 1, -1, 2, i64::MIN, i64::MAX`. This is also the `--find-failure` input bank. Across 844,365 executions, none of the 129 programs classified safe failed, and none of the 17 classified impossible succeeded. For the 500,538 successful executions the trial checked intermediate and output dimensions, shared lengths, signs, ordering and uniqueness against the reference interpreter. These finite checks cannot establish general soundness.

On the [24-task corpus](../corpus/README.md), 18 programs yielded output facts beyond their types. Seven had no unresolved conditions. For each of the remaining 17 the search found a concrete failure, including intended failures such as asking for more keys than exist. A witness is evidence of partiality; whether an input should be accepted depends on the application.

## Spike 6: executable contracts

```sh
cargo test --release --lib contract_matrix -- --nocapture
cargo test --release --test contracts
cargo run -- check examples/contract.tes --find-failure --explain-reuse
```

The [entry contract](../examples/contract.tes) restricts inputs to positive integers with at least three elements. The compiler infers all three promises. The failure search admits 108 of the 1,555 vectors from Spike 5. Lean separately checks the bounded sort transformation. Changing a requirement or promise reruns contract analysis even when the optimization claim has a reusable receipt.

Only requirements seed inference. For unresolved promises, the checker evaluates the reference body once per admitted test input, skipping body failures and checking each outstanding promise independently. It stops when each has a witness or the bank runs out. An empty domain, zero successful returns or agreement on every sample cannot discharge an unresolved promise. For example, `x - (x - x)` preserves positive inputs but the sign analysis loses that fact at subtraction. The CLI reports it as unconfirmed. The runtime checks every clause regardless of the compiler's conclusions.

The [matrix test](../src/inference/trial.rs) combines seven input predicates, eight bodies and seven promises. For each combination it checks the inference and search outcomes against runtime predicates on all admitted returns. Of 392 contracts, 116 were inferred and 276 had counterexamples. Across 151,200 admitted returns no inferred promise failed. The initial run missed positivity of `x²` on positive inputs; the final pass propagates strict positivity through checked integer addition and multiplication while retaining overflow guards. The test shares the interpreter and predicate implementation with the checker. It is bounded regression evidence, and the predicate definitions and inference rules remain trusted Rust code.

## Spike 7: contract synthesis

```sh
cargo run -- suggest examples/day1.tes
cargo run -- suggest examples/prefixes.tes --header
cargo test --release --test suggest
cargo test --release --lib generated_graphs -- --nocapture
cargo test --release --test corpus trial -- --nocapture
```

[Synthesis](../src/inference/synthesis.rs) first runs the normal abstract interpreter with only the declared requirements. It checks existing promises before offering new ones. Candidates come from structured facts such as a fixed output length, a dimension shared with the input, or the sign of a scalar. Declared clauses are compared by field and parsed predicate. Exact lengths take precedence over lower bounds, strict positivity over nonnegativity. Known empty vectors yield only a length promise. The source header mode emits these new promises alone.

The second pass compares input bounds at entry with bounds necessary for a successful return. For instance, `take 3` after frequency ranking requires three distinct keys. Sorting and reversal preserve the original counts. Filtering, arithmetic and truncation generally break that relationship. Count bounds imply a minimum input length, so [the prefix example](../examples/prefixes.tes) needs only `distinct-count ≥ 3` and `positive-count ≥ 3`. Replaying with those assumptions resolves all four strict takes. For Day 1, both product overflow guards remain. A requirement can move a failure to the entry boundary and change the diagnostic. The reference comparison still flags newly added requirements.

### Replay results

The [generated trial](../src/inference/trial.rs) rejected synthesis for 17 detected impossible graphs. For the other 526 graphs it parsed and rechecked the 607 suggested promises independently of the 149 proposed requirements, then added both and reran 1,555 inputs per graph. All 817,930 comparisons agreed on success versus failure and all successful slot values, including 500,538 successful executions. Failure text was excluded. The new shared count dimensions also resolved one additional graph compared with the original Spike 5 run (130 classified safe).

On the 24-task corpus, 17 programs yielded new promises, 10 yielded input requirements and 10 had no remaining runtime guards after replay (seven before). Adding `length = input` raised promise coverage from 15 to 17. The experiment uses the same Rust interpreter and inference rules for generation and checking. It provides bounded regression evidence. It cannot establish soundness, the weakest possible input domain, existence of successful inputs, or agreement with the author's intent. Lean's optimization theorems are separate.

## Spike 8: relational contracts

```sh
cargo run -- check examples/sort.tes --find-failure
cargo test --release --lib relational_oracle -- --nocapture
cargo test --release --test relations
mise x lean@4.36.0 -- lean -DwarningAsError=true verification/SortLaws.lean
```

For integer lists, `submultiset-of input` means that for every integer the output count is at most the input count. A permutation also requires equal lengths. The [runtime checker](../src/contract.rs) counts the output values and uses the input to discharge each occurrence once. Its auxiliary storage scales with the number of distinct output values. Ordering compares adjacent elements.

The compiler tracks multiplicity bounds from the input through sort, reverse, take, positive filtering and extraction of frequency keys. Equal length upgrades inclusion to a permutation. For example, `requires input distinct` lets the compiler establish that ranking the frequency keys returns a permutation. Elementwise arithmetic loses the multiplicity guarantee even if it preserves length. Synthesis prefers permutation over the weaker length and inclusion promises. The Spike 7 replay now generates 728 promises and 149 requirements, with the same outcomes across 817,930 comparisons.

The [Lean theorem `IntegerContract.specifies_sort`](SortLaws.lean) shows that for every integer list there exists exactly one output accepted by equal length, count inclusion and adjacent nondecreasing order. It connects these predicates to `List.Perm` and `List.Pairwise`, then specializes the earlier result about observations on ties. Lean 4.36 reports `propext`, `Classical.choice` and `Quot.sound`. The theorem is checked separately by the integration suite. It establishes the meaning of the specification; the compiler's inference, termination of a given program and the Rust implementation remain outside that proof. Ordinary `check` invokes Lean only for eligible optimization sites.

The Rust trial enumerates all 609,961 pairs of vectors of length 0–4 over `i64::MIN, -1, 0, 1, i64::MAX`. It checks inclusion against removing one matching occurrence at a time, permutation against sorting both lists, and the combined contract against sorting the input alone. Exactly 781 pairs passed the combined contract, one per input.

## Spike 9: specification completeness

```sh
cargo test --release --lib specification_matrix -- --nocapture
cargo test --release --test spec
cargo run -- spec examples/sort.tes
```

The [classifier](../src/inference/spec.rs) asks whether every admitted input has exactly one output satisfying the declared promises. It uses the typed interface and the explicit clauses only. A function that returns its argument supplies no implicit equality between the input and the candidate output. The same header therefore gets the same verdict with an identity body, a broken body, or no body.

`Complete` requires a concrete admitted input and a general rule covering all admitted inputs. Rules recognize the forced empty vector, permutations with a fixed ordering, and permutations of inputs whose entries must all be equal or whose length is at most one. Inclusion and equal length entail permutation. Additional constraints such as distinctness must follow from input requirements or the rule declines. The integer sorting case draws on Spike 8's Lean result. The recognizer is Rust code; `spec` runs without Lean.

For other cases, the search tries vectors of length 0–4 over `0, 1, -1, 2`, then ordered and constant vectors at selected length boundaries up to 64. It constructs candidate outputs from the smallest and largest eligible entries, alternative orders, lengths and constant values. It rechecks both ambiguity witnesses against all declared promises. `No valid output` requires a contradiction for an admitted input, such as too few eligible occurrences. A witness establishes one defect; another input could exhibit a different defect. Exhausting the bounded search yields `Inconclusive`. Contradictory input requirements detected up front produce an error.

The [matrix trial](../src/inference/spec/trial.rs) varied seven optional promises across five input domains, always requiring submultiset inclusion. Among 640 headers, 26 were classified complete, 109 ambiguous and 505 had an input with no valid output. Inclusion makes the possible outputs finite for each input. The trial enumerated all candidate lists over each witness input's own alphabet through its length. For complete verdicts it did so on every admitted input in the short bank. No discrepancy appeared. This uses the runtime predicates and tests classification on a restricted family. Separate tests cover inconclusive cases and unsupported interfaces.

### Structured evidence

`spec --json` reports independent `domain`, `existence`, `determination`
and `implementation` claims. An admitted input with no legal result
refutes existence. Two full legal results on another input can separately
refute determination. An empty input domain blocks both claims; failing
to find an admitted input leaves the domain inconclusive. `--field`
narrows determination while still requiring full legal results. `--select`
also accepts `length`, `sum` and `product` of an integer vector result
field. Every returned witness is checked against all clauses for its
fields. Supported field clauses constrain independent fields; one legal
choice for each unselected field extends each alternative to a full record.

Each claim includes its status, evidence scope and reason; refutations
include concrete inputs. `search` reports the input alphabet, exhaustive
length range when the bank runs to completion, boundary length cap,
candidate method, admitted input count and whether search exhausted its
bank. Candidates are selected vectors, not an exhaustive enumeration of
legal outputs. Recognized vector and rank rules can establish claims
over the admitted domain; checked scalar formulas can lack a value
on overflow. Selected searches report their own `selection_search` bounds.
For one supplied input, complete finite enumeration can establish agreement
(`scope: "concrete_input"`) or establish that the input has no legal
result, so agreement is blocked. Vector enumeration uses at most 4,096
prefix visits per field and length 64; when output membership is unknown,
the query can still find a witness using bounded candidates. Agreement in a
non-exhaustive pool is inconclusive, as is a selected reduction that
overflows on a legal result unless two defined values already disagree.
These are Rust rules and reference evaluations, without Lean.
For an untyped declaration, the analyzed interface is inferred from the
declared predicates. Extra body outputs are outside that interface and
prevent proving the implementation's return claims.

`implementation.successful_returns` checks promises against body
results before `ensures` is enforced. `checked_failures` asks whether
the checked body avoids primitive failures; a witnessed failure refutes
that claim. `termination` is scoped to the supported acyclic reference
graph on finite inputs, including executions that end in checked
failure. A hole has no return observations. The implementation report
names reachable unresolved definitions by module and definition. A
direct call forwarding the input and result can establish return
promises conditional on the callee's contract when the caller meets its
requirements. Other calls through holes leave implementation
obligations blocked. Unsupported predicates, signatures, and bodies
leave the affected claims inconclusive.

## Spike 10: specification repair

```sh
cargo test --release --lib inference::spec -- --nocapture
cargo test --release --lib relational_oracle -- --nocapture
cargo test --release --test repair
```

The [search](../src/inference/spec/repair.rs) starts from the `spec` ambiguity witness. It tries permutation, smallest selection, largest selection, ascending order and descending order individually, then pairs a membership rule with an order. It skips declared predicates and supersets of already successful repairs. Each proposal must accept exactly one displayed output and pass the general completeness classifier with all original clauses intact. It cannot add input restrictions, remove a promise or guess a length. Some useful repairs may exclude both witnesses or require vocabulary outside the search.

Selection checks use the output length as the quota. For the smallest values, the runtime verifies inclusion with multiplicities, then counts entries strictly below the maximum selected value. That count must match the input count below the same cutoff. Inclusion handles ties. Largest selection reverses the comparison. The empty result selects zero entries. The [inference pass](../src/inference.rs) tracks selection separately from presentation order, so reversing a smallest prefix still preserves its membership. A fixed quota, sufficient input length and a unique output order let `spec` recognize a complete selection contract when all other clauses are satisfied.

For an existing program, implementation inference and bounded execution provide additional evidence. They never choose the proposal. On [the positive-input example](../examples/contract.tes) both repairs preserve `[1, 1, 1]` on the three-element input `[1, 1, 1]`. On `[1, 1, 1, 2]` the program returns `[1, 1, 1]`, refuting largest selection. A header alone has no implementation evidence.

Of Spike 9's 109 ambiguous headers, 37 yielded a total of 58 repairs. Across 7,534 admitted input checks, exhaustive enumeration of the possible submultisets found exactly one permitted output each time. A separate trial varied quota (1–3), order and selection direction. All 3,984 cases agreed with a sorted-slice oracle. Both runtime selection predicates were also checked on all 609,961 pairs from Spike 8. These are bounded tests of the Rust rules. The Lean theorem for full sorting does not certify the new selection classifier or the repair search.

## Spike 11: program synthesis

```sh
cargo run -- synth examples/specs/smallest-three.tes --input examples/prefixes.txt
cargo test --release --lib inference::spec -- --nocapture --test-threads=1
cargo test --release --test synth -- --include-ignored
```

The [search](../src/inference/spec/program.rs) accepts only a standalone header that passes `spec`. It visits typed pipelines in increasing stage count, starting with the identity. Its grammar permits at most one sort, one strict take at the declared exact output length, and reversals without adjacent cancellations, up to four stages total. It prunes an unresolved guard as soon as it appears. Acceptance requires every promise to follow from the declared requirements and the candidate's inferred facts. Emitted source is parsed again, checked for unchanged declarations, and analyzed through the same path as `check`. The CLI checks selected optimization claims with Lean unless explicitly skipped.

The [example](../examples/specs/smallest-three.tes) took nine candidate checks. With a nondecreasing input requirement, `take 3` alone suffices. For the three largest values in ascending order, the current grammar finds `sort → reverse → take 3 → reverse`. That plan still sorts the full input; the verified optimization reads the reversed suffix. Shortest here refers to stage count within the search grammar. No global runtime optimum is claimed.

### Replay

The [trials](../src/inference/spec/trial.rs) executed the generated source through both optimized and reference paths. Results matched on these admitted input cases:

| Trial | Header instances | Cases | Expected output |
| --- | ---: | ---: | --- |
| Complete specifications from Spike 9 | 26 | 2,618 | Unique enumerated output |
| Repaired alternatives from Spike 10 | 58 | 7,534 | Unique enumerated output |
| Repaired selections, quotas 1–3 | 12 | 3,984 | Sorted slice |
| Selection sweep, both membership and order directions | 32 | 29,956 | Sorted slice |

The sweep used quotas 0, 1, 2, 3, 4, 16, 17 and 64, the 1,555-input failure bank and three extra vectors per header of lengths `k`, `k+1`, `k+17`. All 19,900 shorter cases failed admission. The 32 searches considered 470 candidates. One local release run measured a median of 15.5 µs per in-process synthesis including completeness analysis and source rechecking. That excludes process startup, samples and Lean.

The [CLI integration test](../tests/synth.rs) also checks those 32 generated files together in one session. Ten programs selected bounded smallest and fourteen selected reversed suffix. Twelve fresh claims and twelve receipt reuses covered the 24 optimized plans. Separate `synth` invocations start independent sessions. No generated source is printed if a requested proof or sample fails.

These measurements cover a bounded grammar. Rust inference and completeness classification remain trusted, with empirical checks. Lean verifies the optimization's list model. The current synthesis process supplies no end-to-end proof of the generated Rust execution or of the search algorithm.

## Spike 12: composition

```sh
cargo test --release --lib sweep -- --nocapture --test-threads=1
cargo test --release --test composition -- --include-ignored
```

[`Library::add`](../src/inference/spec/program.rs) accepts up to eight named components. Each must lower to one linear integer-vector pipeline of at most 16 operations (`sort`, `reverse`, `take`, `positive`). A header is synthesized independently using the primitive grammar. A supplied program can have a partial specification, but it needs at least one promise. Inference must establish every promise and discharge every guard under the component's own requirements.

Search takes up to four caller stages. Each helper counts as one stage. At equal depth, shorter primitive expansions win, then paths using more helpers. The search checks the current argument against each requirement before expanding a call. It propagates facts through the body, so a weak declaration cannot hide a failing operation. Only selected helpers appear in the generated file. Reimporting a composed program flattens its validated body and retains its entry contract as the new component interface.

The [parser](../src/parser.rs) records lowered calls. On reading the generated file, [scoped checks](../src/inference/helpers.rs) validate each helper independently and check its requirements at every distinct call site. `--against` flags added helper requirements or removed helper promises by name. Renaming a helper can therefore require review.

The Spike 11 sweep ran again with two components per target: a full ordering and a prefix that requires that order. All 28 positive-quota targets used both helpers. Both direct and library-generated programs matched sorted slices in reference and optimized execution on 29,956 admitted cases. Both rejected 19,900 short inputs. In one local release run, library search visited 638 candidates across 32 headers (median 29.8 µs per header), versus 470 (10.5 µs) without helpers. Timings include final source rechecking and exclude library loading, execution, process startup and Lean. This trial demonstrates reuse on existing tasks; it does not establish broader specification coverage.

For quotas 2, 3 and 16, the [integration test](../tests/composition.rs) checked direct, one-helper and two-helper versions in a single session. Nine bounded smallest plans required three new Lean checks and six receipt reuses. Lean certifies the prefix rewrite in the list model. Component validation, call-site inference and graph matching remain Rust checks.

## Spike 13: library learning

```sh
cargo run -q -- learn examples
cargo run -q -- learn corpus/learning
cargo test --release --test learn
cargo test --release --lib learned_selection_sweep -- --nocapture
```

The [learner](../src/inference/spec/program/learning.rs) scans contiguous chains of 2–16 `sort`, `reverse`, `positive` and strict `take` nodes in each lowered graph. Every internal node must have exactly one use, counting output fields and both operands of arithmetic. The final result can be shared. Each corpus entry contributes independently, including duplicate programs. Invalid programs that fail parsing or abstract propagation stop discovery.

For each distinct chain, `suggest` infers requirements and promises on a fresh vector argument. The learner parses the resulting definition and checks the contract independently. A use counts only when facts **before** that chain establish all its requirements. The learner never adds requirements to corpus programs. Arithmetic and other surrounding operations can still have runtime conditions. The learner checks extracted components, leaving whole-program verification to `check`.

### Description cost

This is a minimum-description-length heuristic with fixed weights. Charge one unit per graph operation plus one per `take` argument. Replacing a chain of width *w* by one call saves *w − 1* per occurrence. A helper costs *w* for the body, one unit per inferred clause, one for its definition and one for validation. The validation charge is a proxy. The score omits unchanged entry contracts, identifiers and graph wiring; it does not measure serialized bytes, proof time or execution speed.

For each chain, earliest finish selects the maximum number of disjoint eligible occurrences. Choose the largest positive net saving, mark its nodes occupied and rescore until no gain remains or eight helpers are selected. Retry excluding each initial winner in turn and keep the cheapest result. Ties use lexical pipeline order within a pass and retain the first equal-cost library across passes. This bounded search can miss a global optimum.

### Results

The six existing `.tes` files in `examples` yielded no savings (43 → 43). The six deliberately related programs in `corpus/learning` yielded one helper (25 → 22). Six calls save 12 units before the 9-unit definition and checking cost. On the separate descending task, `learned1 → reverse` produced `[0, -1, -2]` on `examples/prefixes.txt`. Lean checked `StableTop.smallest_correct` for the selected prefix. Rust checks the extracted contract and call boundaries.

The [larger trial](../src/inference/spec/trial.rs) generated 48 programs: smallest and largest prefixes of lengths 2–5, each followed by six different operations. Eight held-out targets requested the same selections in the opposite presentation order. Greedy selection initially chose a common descending sort and four smallest prefixes (224 → 194). Excluding that common prefix uncovered eight quota-specific helpers (224 → 180, a 19.6% reduction). One local release run spent 274 µs on discovery and library loading from parsed graphs.

All eight targets used learned helpers. Direct and learned search each checked 164 candidates in total after pruning calls with unmet requirements or insufficient output length. Both generated versions matched sorted slices in reference and optimized execution on 8,712 admitted cases, and excluded 3,728 short inputs. These constructed cases demonstrate reuse with familiar quotas. They give no evidence of a search speedup or generalization to unseen quotas.

## Spike 14: parameterized helpers

```sh
cargo run -q -- learn corpus/quotas
cargo run -q -- synth examples/specs/smallest-seven.tes --learn corpus/quotas --input examples/prefixes.txt
cargo test --release --lib unseen_quotas -- --nocapture
cargo test --release --test generalize -- --include-ignored
```

The [template implementation](../src/inference/spec/program/template.rs) performs a restricted form of anti-unification. For each independently validated chain of sorts, reversals and exactly one strict take, it checks that the input length lower bound, output length and take argument all contain the same number. It replaces these three positions with one variable `k`. Grouping by the resulting canonical template preserves every other operation and promise. A change in membership direction, order or another predicate separates groups. Filters, multiple takes and independently varying parameters fall outside this grammar.

The [learner](../src/inference/spec/program/learning.rs) scores fixed and parameterized definitions together. A family costs one extra unit for the binder and one extra unit per call for its argument. At least two distinct bindings must survive call-domain and overlap checks. Fixed definitions win equal gains against families. In the four-file demonstration, twelve eligible calls save one unit each and the definition costs ten, reducing estimated cost from 48 to 46.

`--learn` and `--use` share the same template loader. It decodes the canonical text with a quota-2 probe and checks that printing the abstraction reproduces the source. This checks the template format and a single instance. Whenever a complete target declares an exact output length, the synthesizer substitutes that length and independently validates the concrete helper, including guards. Without an exact length the family stays inactive. The emitted program contains ordinary scoped helper contracts and literal takes. No runtime parameter handling or universal correctness proof is assumed.

### Unseen quota trial

The [trial](../src/inference/spec/trial.rs) uses the same 48 constructed programs as Spike 13, with training quotas 2–5. A fixed-only control retained eight helpers at estimated cost 180. Allowing anti-unification produced two families (smallest and largest) at cost 173. Both start from 224 units. The earlier `learned_selection_sweep` keeps the fixed-only control for reproducibility.

For each unseen quota in `{7, 13, 16, 17, 64}`, the trial requested both selection directions in both presentation orders. All 20 targets used a specialized helper. The fixed-only control solved the same targets through primitives. Candidate counts were 260 with templates and 340 with fixed helpers. These counts exclude discovery and specialization, so they do not establish a wall-clock speedup.

For each target, 64 deterministic seeds generated vectors at lengths `k−1`, `k`, `k+1` and `k+17`, including ties and integer extremes. Direct and specialized execution, both optimized and reference, matched independently sorted slices on all 3,840 admitted cases. Both rejected all 1,280 shorter inputs.

The [Lean integration test](../tests/generalize.rs) checks four programs in one session: automatic discovery and exported-template import at each of 7 and 13. It observes two new bounded-smallest claims and two receipt reuses. Lean verifies the prefix optimization's list model. The learner, Rust contract inference and template specialization remain empirically tested. The experiment generalizes the quota within a fixed pipeline shape.

## Spike 15: universal selection contracts

```sh
cargo run -q -- learn corpus/quotas
cargo run -q -- learn corpus/quotas --lean learned1
cargo test --release --bin tessera one_contract_receipt -- --ignored --nocapture
cargo test --release --test generalize --test reuse -- --include-ignored
```

The [Lean rule](StableTop.lean) `StableTop.selection_contract` quantifies over two switches, a natural quota and an integer list. The first switch reverses the sorted list before taking a prefix. The second reverses the output. The premise is `k ≤ xs.length`. The conclusion gives strict success, exact length, the selection relation and pairwise order. This holds for `k = 0` and for ties at the cutoff.

The proof splits the sorted permutation into `take k` and `drop k`. Occurrence counts add across that split, so the output cannot overuse any input value. Pairwise order implies that the discarded suffix contains zero entries strictly better than any retained value. Therefore all such entries are accounted for in the output, including at the cutoff used by the Rust runtime. Reversing presentation preserves the counts and reverses the order.

### From a template to a theorem

The [matcher](../src/verification.rs) accepts a single linear `sort → [reverse] → take k → [reverse]`, one minimum-length requirement at `k`, and exactly three promises: length `k`, the matching selection direction and the matching order. Extra clauses or stages disable this certificate. A concrete singleton satisfying both orders cannot justify an arbitrary universal order. The compiler generates a universally quantified proposition from the matched shape and declarations, then applies the existing general proof rule. It does not discover arbitrary Lean proofs.

To check the exported theorem independently from the repository root with Lean 4.36.0 on PATH:

```sh
proofdir=$(mktemp -d)
lean -DwarningAsError=true -R verification -o "$proofdir/StableTop.olean" verification/StableTop.lean
cargo run -q -- learn corpus/quotas --lean learned1 > "$proofdir/Learned.lean"
LEAN_PATH="$proofdir" lean -DwarningAsError=true "$proofdir/Learned.lean"
```

The exported theorem reports `propext`, `Classical.choice` and `Quot.sound`. The worker checks the same proposition anonymously and inspects dependencies of the applied rule. Eight deliberately mismatched membership or ordering statements were rejected across the four shapes. Rust extraction, graph matching, the runtime predicate implementation and machine execution remain outside Lean's list proof.

### Evidence lifetime and cost

`Session::certify` checks supported templates in a library. `Session::check` matches concrete entry and scoped helper contracts and checks eligible optimization claims in the same atomic batch. The selection receipt omits `k`; the direction and presentation switches remain part of the key. Prefix rewrites retain their concrete cutoffs. Every parsed revision establishes eligibility again, including call requirements. An unsupported contract receives no universal evidence. The CLI's `learn`, `synth` and `check` commands each start their own session.

The [worker trial](../src/worker.rs) certified a template once and checked 1,000 freshly parsed concrete entry programs for `k = 17…1016`. These quotas exceed the bounded-sort threshold, isolating contract reuse. On one local release run the initial check including startup took 1.37 s. All 1,000 subsequent checks retained the original receipt with zero new Lean requests. Median in-process `Session::check` time was 381 ns, including graph matching and receipt lookup, excluding source parsing, synthesis, I/O and execution. The trial constructs programs directly, independently of the finite witness bound in `spec`.

In the separate four-program [integration test](../tests/generalize.rs), quotas 7 and 13 each appeared twice. One universal selection claim was checked once and reused three times. The two quota-specific optimization claims were each checked once and reused once. The [edit tests](../tests/reuse.rs) cover body, requirement, quota, ordering and membership changes, and restoration after an intervening edit.

## Spike 16: compositional proofs

```sh
cargo run -q -- synth examples/specs/positive-three.tes --input examples/prefixes.txt
cargo test --release --test flow
cargo test --release --lib positive_selection_sweep -- --nocapture
cargo test --release --lib relational_oracle -- --nocapture
cargo test --release --bin tessera composed_laws_and_mutations -- --ignored
```

The [compiler](../src/verification/composition.rs) builds a proof term for each eligible pipeline from the [`Flow` laws](StableTop.lean). Before selection, `Pool base ys order` records that the current list permutes the eligible input and optionally has a known order. `filter` applies the positive predicate to both lists, preserving permutation and order. `sort` establishes ascending order. `reverse` flips a known order. At `take`, the count requirement and permutation establish strict success. The prefix lemma gives `Pick`: exact length, selection with multiplicities, and current order. `sortPick` and `reversePick` change the presentation order while retaining the selected multiset.

For `positive → sort → take k → reverse`, the generated proof is:

```lean
  have p0 := Flow.start xs
  have p1 := Flow.filter p0
  have p2 := Flow.sort p1
  rw [List.countP_eq_length_filter] at h
  obtain ⟨ok, p3⟩ := Flow.take p2 h
  have p4 := Flow.reversePick p3
  exact ⟨ok, p4⟩
```

The proposition quantifies over `k` and `xs` with `k ≤ xs.countP positive`. It asserts that the strict take succeeds, then states the final length, membership relative to `xs.filter positive`, and descending order. Runtime membership checks use inclusion plus the strict cutoff count, ignoring nonpositive inputs and rejecting any nonpositive output. An ordinary `smallest-of input` promise still ranges over every input occurrence.

### Eligibility and evidence

The compiler accepts a linear chain of up to 16 operations with exactly one take, a known order from sorting before that take, and at most one positive filter before selection. Sorting and reversing can recur. The contract needs exactly the matching length or positive-count bound, exact result length, membership direction and final order. A singleton can satisfy either order at runtime; only the direction justified for every quota qualifies for universal evidence. Templates and scoped helpers use the same rules. Spike 15's four canonical unfiltered shapes retain their direct proof rule. Other supported shapes use local laws.

The session key includes the full ordered operation sequence and contract directions, abstracting over the linked quota. Optimization claims remain separate. The [worker](Worker.lean) names each composed theorem in a temporary batch environment and collects the axiom dependencies of that declaration. A failure rejects the whole batch. `plan --lean` exports the generated contracts and optimization examples. Rust graph extraction, contract inference and execution remain outside the list proof.

### Trials

- Lean accepted 40 distinct compositions covering five input pipelines, two selection directions and four presentation sequences. It rejected five mutations to the filter law, final operation, selection direction, count premise or promised order. A valid proof then succeeded in the same worker.
- The Rust selection trial synthesized 24 targets across quotas 1, 2, 3, 7, 13 and 17. Optimized and reference execution matched filtered sorted slices on 12,264 admitted cases; 25,824 cases had too few positives. The bank includes repeated cases. The separate predicate oracle checked both filtered relations on 609,961 input/output pairs, including integer extremes.
- The [learning test](../tests/flow.rs) extracted a positive-count template from quotas 2–5 and used it at 7 with a final reversal. The entry and helper had distinct proof sequences. The sample's exported Lean file also compiled independently with warnings treated as errors.

## Spike 17: backward search

```sh
cargo test --release --test guidance compare_searches -- --nocapture
cargo test --release --test guidance -- --include-ignored
cargo test --release --lib unseen_quotas
```

The [guide](../src/inference/spec/program/backwards.rs) tracks three requirements: the eligible pool (all or positive), which end was selected (or the whole pool), and presentation order (possibly unconstrained). For example, to return the smallest positive values in descending order, a final reverse requires ascending output from the preceding stage. Taking the smallest values requires an ascending pool. Sorting discharges that order requirement, and filtering changes the required positive pool back to the full input. Sorting before filtering can work too.

Each backward layer considers one more caller stage. A helper counts as one stage; the guide traverses its body in reverse. Equal requirements share an expansion. A repeated take of the entire selection or filtering an already positive vector can preserve a goal. The guide skips unreachable depths and checks each proposed extension against the requirements for the remaining depth. It ignores helper preconditions during backward expansion, so an apparently feasible depth can still fail. Forward search checks calls, guards and output facts, then reparses and analyzes the emitted source as before.

Guidance requires a quota of at least two, one matching minimum length or positive count, and exactly the length, membership and order promises. Other requests use enumeration. `--enumerate` forces forward search for the top-level request with the same stages, ranking and checks. The inverse rules are Rust code informed by the Lean laws. Lean checks eligible claims on the winner; it does not prove the pruning rules or search completeness.

### Comparison

The [trial](../tests/guidance.rs) crosses four quotas (2, 3, 7, 17), two pools, two membership directions and two presentation orders. Both searches returned byte-identical source for every target. One local release run gave these totals:

| Available stages | Enumerated paths | Guided paths | Backward steps | Enumeration | Guided |
|---|---:|---:|---:|---:|---:|
| Primitives | 1,140 | 212 | 1,464 | 0.90 ms | 0.64 ms |
| Primitives + eight permutation helpers | 106,336 | 1,396 | 6,824 | 201 ms | 2.09 ms |

A path counts one forward candidate, including empty and partial paths. A backward step applies one inverse operation to one goal, including unsuccessful applications. The CLI also counts depths skipped and proposed extensions rejected by the guide. Timings include classification, search and source rechecking, excluding library construction, Lean and execution. The constructed helpers have overlapping behavior and admit every input, making enumeration expensive. The smaller gain on primitives illustrates the cost of guidance.

The unseen-quota test additionally compares source for 20 targets with both fixed and parameterized learned libraries. A restricted helper test checks that an unavailable one-call solution cannot bypass its input requirement. Lean checked both helper and entry proofs for a three-stage caller expanding to 16 operations, including 12 deliberately redundant reversals. This exercises expansion at the proof limit. Caller depth and the primitive vocabulary are unchanged.

## Spike 18: stable frequency ranking

```sh
cargo run -q -- synth examples/specs/frequent-three.tes --input examples/prefixes.txt
cargo run -q -- synth examples/specs/frequent-three.tes --enumerate --no-lean
cargo test --release --lib frequency_sweep -- --nocapture
cargo test --release --test frequency -- --include-ignored
cargo test --release --bin tessera independently_check -- --ignored
```

The [runtime](../src/contract.rs) checks three independent promises:

- `most-frequent-of input` requires distinct input keys and forbids an omitted key with a higher count than any retained key. `least-frequent-of input` reverses the comparison.
- `frequency-nonincreasing` or `frequency-nondecreasing` compares the input counts of adjacent output keys.
- `ties-by-first-occurrence` requires the output for each count to be a prefix of the input's first-seen keys at that count. It resolves both presentation and membership at a tied cutoff.

Together with an exact length and enough distinct keys these clauses determine a unique result: take the count groups in priority order, consuming each in encounter order until the quota is filled. A length bound alone could admit an input made entirely of one repeated key. Removing the tie clause admits multiple outputs on an all-distinct input.

### Search and proofs

The [backward guide](../src/inference/spec/program/backwards.rs) regresses an exact ranked prefix to ranked keys, then an input count table, then the original vector. It checks the requested direction at the key projection. Forward search checks types at each boundary, including the intermediate `Counts` value. The entry inference rule requires the table to be built directly from the input: even a permutation can change first occurrence. The same pipeline can be packaged in a scoped helper or learned with a quota linking `distinct-count`, result length and `take`.

The [Lean model](StableTop.lean) defines first-seen keys recursively, removing later copies of each head, and pairs each key with its count in the original integer list. The compiler emits these steps for descending rank:

```lean
have table := Flow.frequencies xs
have ranked := Flow.rankKeys true table
exact Flow.takeKeys ranked h
```

`rankKeys` proves that stable sorting preserves every equal-count subsequence. `takeKeys` splits the sorted rows at the quota, proving strict success, exact length, key uniqueness, pairwise rank order, dominance over omitted rows and the prefix property for every tied group. The worker checks the generated theorem's dependencies. `StableTop.correct` separately covers the bounded optimization on rows at eligible concrete quotas. The universal matcher accepts the exact three-operation pipeline and matching five clauses. The Rust hash table, graph translation, uniqueness classifier and execution remain outside Lean.

### Evidence

The [sweep](../src/inference/spec/trial.rs) tested both directions at quotas 1, 2, 3, 4, 7, 16 and 17. Guided and enumerating searches emitted identical source, checking 56 and 539 forward candidates respectively. Optimized and reference results matched an independent ranking by count and first index on 8,456 admitted cases; 11,102 were excluded. The bounded oracle checked 31,040 candidate outputs, including repeated keys and integer extremes.

The [integration tests](../tests/frequency.rs) learned a family at quotas 2–5 and specialized it at 7 and 17. A separate Lean session reused one universal proof across 3, 7 and 17, with two concrete optimization proofs. Lean rejected both mismatched direction claims. The exported example also compiled independently under Lean 4.36.0 with warnings treated as errors.

## Spike 19: multi-output synthesis

```sh
cargo run -q -- synth examples/specs/frequency-summary.tes --input examples/prefixes.txt
cargo run -q -- synth examples/specs/frequency-summary.tes --enumerate --no-lean
cargo test --release --lib record_sweep -- --nocapture
cargo test --release --test record --test reuse -- --include-ignored
cargo test --release --bin tessera composed_laws_and_mutations -- --ignored
```

The specification is a product of independent output relations over a common input domain. Each field must have exactly one valid vector for every admitted input. The compiler projects all requirements and the named field's promises into a single-output request. A failed field blocks source emission. Relations between fields, scalar outputs, imported helpers and automatic repair are outside this search.

The [record synthesizer](../src/inference/spec/program/record.rs) merges identical operations with the same input slot, including literal quotas and rank directions. It emits bindings at fan-out points. After parsing the generated program, it checks the ordered output paths, operation count, unchanged clauses and forward safety. Search minimizes caller depth separately for each field. It does not optimize total graph cost across alternative solutions. A shared ranking with two different cutoffs currently retains the full rank because the bounded rewrite requires a single consumer.

### What Lean checks

The [matcher](../src/verification.rs) walks backward from each output and checks its own quota, promises and input bound. It groups eligible frequency branches by actual count-table slot. [Flow.sharedRanks](StableTop.lean) proves that reading one immutable table for any list of direction/quota requests produces the same ordered answers as defining the table separately for each request, including short failures. Every request with enough distinct keys also satisfies its frequency contract. The proof uses table equality and the ranking and take laws from Spike 18. It does not verify Rust graph extraction, evaluation counts, or a general graph rewriting algorithm.

The example generates five claims: two universal field contracts, one shared-table claim and two bounded prefix equivalences. Separate tables remove the sharing claim. A missing tie guarantee or mismatched direction removes coverage for that field and the shared pair. Changing one quota within the common bound preserves the universal claims and changes one optimization obligation. The worker rejected variants using reversed input for the common table or promising the opposite direction. The exported plan also compiled independently with Lean 4.36.0 and warnings as errors.

### Measurements

The [example](../examples/specs/frequency-summary.tes) used 8 forward candidates and 48 backward steps versus 77 enumerated candidates. The trace showed one count-table operation serving both ranks, reducing six graph operations to five. Runtime postcondition checks independently recount occurrences, so this is a graph operation count, not an end-to-end timing result.

The [trial](../src/inference/spec/trial.rs) varied equal and opposite directions over eight quota pairs from 1 through 17. Both searches emitted identical source on all 16 requests (128 guided versus 1,208 enumerated forward candidates). Shared optimized and reference executions agreed with two independent reference pipelines on 9,960 admitted cases. Both forms excluded 12,392 cases. The test bank includes duplicate values, integer extremes, and inputs spanning the bounded rank threshold.

## Spike 20: joint prefix planning

```sh
cargo run -q -- synth examples/specs/top-three-seven.tes --input examples/ranking.txt
cargo run -q -- synth examples/specs/top-three-seven.tes --no-joint --input examples/ranking.txt
cargo test --release --lib joint_rank -- --nocapture
cargo test --release --test joint --test reuse
cargo test --release --bin tessera projected_prefix_laws -- --ignored
```

### Search space and cost

The [joint pass](../src/inference/spec/program/joint.rs) starts with the record graph from Spike 19. At each sort or count ranking consumed exclusively by multiple strict takes, it considers moving the largest take directly after the producer and feeding the smaller takes from that result. The largest existing take moves earlier even when the smallest field was declared first. The compiler preserves output order and all input and output declarations. `--no-joint` keeps the original graph. `--enumerate` controls the earlier per-field search and still runs joint planning.

`RankCost` scores the executable plan lexicographically: minimize the number of full rankings, then the sum of bounded ranking capacities. Costs come from the same eligibility checks used during execution. Only strict improvements with safe forward analysis and proof coverage for every changed path qualify. A maximum quota above 16 gives no improvement. An exposed rank or a non-take consumer blocks this rewrite.

The supported choices are independent: each changes the consumers of one rank and leaves other rank producers' costs unchanged. Two choices per group therefore need one baseline score and one additional score per group. An exhaustive [three-group test](../tests/joint.rs) compared all eight combinations and confirmed the minimum. This result is restricted to those alternatives. The pass does not search all equivalent programs, predict latency, or minimize total process memory. Reference inspection intentionally materializes full intermediate values.

### Verification and trials

The [Lean laws](StableTop.lean) `projectPrefix` and `projectKeys` prove that a strict take of `cap` followed by a strict take of `k` agrees with taking `k` directly when `k ≤ cap ≤ available`. The second inequality matters: a short input may satisfy the smaller request alone. For frequency ranking, availability counts distinct keys; for positive selection, it counts positive entries. The matcher checks the literal inequalities and the appropriate declared input bound on each edit. The worker checks a universal projected contract, independently of the concrete bounded rewrite at `cap`. Changing only the inner quota retained all four sample receipts; changing the cap from seven to nine required one new optimization check.

Lean accepted six generated variants (two frequency directions and ascending sort with optional positive filtering and optional final reversal). It rejected twelve mutations that reversed the cutoff inequality or weakened the input bound. The exported sample plan also compiled independently with Lean 4.36.0 and warnings as errors. Rust graph surgery, proof eligibility and the cost model remain outside the list proof.

The [sweep](../src/inference/spec/trial.rs) tried 42 records across those six variants and seven ordered quota pairs. Thirty graphs used projection; twelve retained a full rank at the threshold boundary. Optimized and reference executions matched the original graph on 13,248 admitted cases. Both excluded 45,426 undersized cases. On a separate 98,297-element input with 16,384 distinct keys, the stored rank vector shrank from 16,384 keys to seven. Both graphs retained the original count table and returned identical fields.

## Spike 21: persistent Lean receipts

```sh
cargo test --release --test persistent -- --include-ignored --nocapture
cargo test --release --bin tessera failed_mixed_batch -- --ignored
cargo test --release --bin tessera receipts_bind
```

The [CLI trial](../tests/persistent.rs) uses an empty temporary cache and launches a separate release process for each measurement. Wall time includes process startup, Lean discovery and output capture. One local run with Lean 4.36.0 gave:

| Day 1 invocation | From disk | Sent to Lean | Wall time |
|---|---:|---:|---:|
| Named syntax, empty cache | 0 | 2 | 2,002 ms |
| Glyph syntax, median of 11 launches | 2 | 0 | 73 ms |
| Change one cutoff to five | 1 | 1 | 1,855 ms |
| Named syntax, `--fresh` | 0 | 2 | 2,056 ms |

The full hit avoided starting a worker. In Spike 21 a single miss still incurred the cost of compiling and importing the library. [Spike 22](#spike-22-lean-startup) addresses that cost. The other three timings are single observations.

### What a receipt establishes

The [backend](../src/worker.rs) constructs claims from the current graph before looking up evidence. The [cache](../src/worker/cache.rs) hashes length-delimited inputs with BLAKE3. Its environment includes the format, Tessera executable, embedded `StableTop.lean` and `Worker.lean`, Lean executable path and contents, full version response and installation prefix. Each address also includes the rule and generated Lean example. Rebuilding Tessera can invalidate unrelated claims; this conservative choice covers changes in matching and proof generation. Universal statements survive concrete quota changes only when the current graph independently meets their preconditions.

Each JSON file contains the expected statement, environment digest, rule, version, claim ID and axiom list, authenticated with keyed BLAKE3. The backend validates the tag, reconstructed payload and axiom allowlist. It never executes cached text. Missing, malformed or inconsistent files cause a fresh check. The worker must accept the entire missing batch before the backend publishes any new evidence. Each file is replaced atomically; a storage failure can leave a subset of valid receipts. The session counts only newly loaded disk entries in the `from disk` column. Subsequent revisions use `retained` and `restored`.

The cache assumes a trusted account, cache location and Lean installation. Its private local key authenticates records of prior checks. It provides no protection against a writer with access to that key. Installed shared libraries and imported system modules are not individually hashed. After in-place toolchain changes, use a new cache directory or clear the old one. For independent checking, use `--fresh` or export the current obligations with `plan --lean`. `TESSERA_CACHE_DIR=off` disables persistence. Failure to identify Lean prevents a disk hit; failure to open the cache falls back to live checking.

Tests cover tampered evidence, copied records under another address, changed environment or key, forbidden axioms, an unavailable checker, failed mixed batches, and reuse by `synth` and `learn`. The cache never replaces runtime checks, baseline comparisons or inference.

## Spike 22: Lean startup

```sh
cargo test --release --test startup -- --ignored --nocapture
cargo test --release --bin tessera rejection_is_final -- --ignored
```

The [startup trial](../tests/startup.rs) logs the actual Lean compiler and worker launches. Each process checks Day 1 with a different descending quota, leaving the ascending quota at three. Each warm launch must report exactly one new check and one disk receipt. The first twelve processes together invoked the module compiler once and started one Lean worker.

| Separate release processes, Lean 4.36.0 | Wall time |
|---|---:|
| Empty cache, two new claims | 1,560 ms |
| Shared worker, one new claim, median of quotas 4–14 | 61 ms |
| Private worker, cached module, one new claim at 15 | 1,142 ms |
| `--fresh`, rebuild and check both original claims | 1,565 ms |

These are local wall times including discovery, hashing and process startup. Only the eleven warm launches contribute to the median. The other rows are single observations. The compiled module saves a build; sharing the worker also avoids importing the library for each request. A first invocation with an empty cache still pays both costs.

### Isolation and recovery

The [compiled module](../src/worker/cache.rs) uses the Spike 21 environment digest and a separate authentication domain. Tessera validates the bytes before copying them into a private import directory. The cache directory stays outside `LEAN_PATH`. The trial corrupts the stored module and verifies that a private worker rebuilds it. `--fresh` bypasses module reuse as well as shared workers and proof reads.

The [Unix worker](../src/worker/managed.rs) uses a socket inside the private cache directory. Its address depends on the environment and local key. File locks serialize startup and prevent duplicate owners. Requests contain compiler-generated Lean and a random nonce; the keyed response covers the specific request. The client validates the resulting dependencies before publishing receipts. A failed connection falls back to an invocation-local worker. An authenticated Lean rejection fails verification. No worker starts on an all-receipt hit.

The worker serves one request at a time and exits after 60 idle seconds. Each request starts from the immutable import environment. Tests cover concurrent clients, unauthenticated input, temporary declarations, rejected `sorry`, and successful verification after rejection. The trusted account and installation assumptions from Spike 21 remain in force. Anyone with the local key can authorize Lean commands; the worker is not a sandbox. Set `TESSERA_WORKER=local` to avoid a background process.

These worker timings cover upstream Lean 4.36.0. The [separate backend experiment](#frankenlean-comparison) below tests an alternative checker.

## FrankenLean comparison

The [trial](22_backend_trial.py) runs outside Tessera's verification backend. It exports Lean from the release compiler with `plan --lean`, gives each example a theorem name and asks for its actual axiom dependencies. It never imports a candidate result into Tessera's receipt store.

```sh
cargo build --release
python verification/test_backend_trial.py
mise x lean@4.36.0 -- python verification/22_backend_trial.py --out trial-upstream
# Optional: point these flags at separately installed executables.
mise x lean@4.36.0 -- python verification/22_backend_trial.py --out trial-comparison \
  --candidate /path/to/frankenlean/bin/lean --fln /path/to/frankenlean/bin/fln \
  --source-jobs 4
```

Use new output directories. The native trial stages hundreds of MiB of `Init`, `Std` and Lean split-module files. The tested [FrankenLean revision](https://github.com/Dicklesworthstone/franken_lean/tree/c8f91d76e8222923453a52e75886c04d8a376e78) was built in release mode with the locked dependencies and Rust nightly 2026-12-12. Review the [license and rider](https://github.com/Dicklesworthstone/franken_lean/blob/c8f91d76e8222923453a52e75886c04d8a376e78/LICENSE) before use. Tessera has no runtime dependency on this build.

### Source and edit controls

Upstream Lean 4.36.0 accepted nine files containing 19 proofs: an identity, Day 1, positive selection, a projected frequency summary, and five smallest-prefix edits (4–8). It rejected a false identity, `sorry`, and eleven mutations covering rank, cutoff, filter, presentation, membership, availability, order, projection bounds and table sharing. The persistent worker reproduced these verdicts and dependencies while reusing declaration names after failures. One release trial measured 201 ms median for the five standalone edits and 5.27 ms median per request after a 981 ms worker startup. These are direct process or protocol timings; the Rust receipt cache was outside the measurement.

The candidate's `lean` command refused `-DwarningAsError=true` and never returned the `Worker.lean` readiness line. Thus all nine positive cases were unsupported through that interface. None of the thirteen nonzero negative exits counts as a mathematical rejection. There is no comparable warm edit latency. The native source experiment removes `#print axioms` and records the resulting declaration checks separately; that change prevents it from demonstrating the same dependency evidence.

I also tried compiling `StableTop.lean` with the candidate's `lean -o Trial.olean --max-bytes 2147483648 StableTop.lean`, omitting the unsupported flag and setting `LEAN_SYSROOT` and `LEAN_PATH` to the upstream installation and its `lib/lean`. It reached the elaboration heartbeat limit on `StableTop.correct` (command 10, byte 2183). This resource limit leaves the theorem undecided by that source invocation.

### Native source checks

`fln check-source` reads the exported declarations against upstream `StableTop.olean`. It operates separately from the candidate's `lean` command. The trial checks for a complete, authoritative result with the expected theorem count, zero new axioms and zero `sorry` declarations. Those counts describe the source file; they do not enumerate transitive axiom dependencies. The JSON report preserves each diagnostic and distinguishes a frontend refusal from a timeout or a missing positive control.

`--source-jobs 4` permits four simultaneous checker processes with six jobs each. Use the default of one on memory-constrained machines. The trial records per-file results in `native.json`, then repeats the last edit alone in `single.json`. Concurrent timings include contention.

The native frontend accepted all nine positive files (19 theorems), including all five quota edits. It refused all eleven Tessera mutations during elaboration: seven definitional equality failures, three failed rewrites and one unresolved metavariable. The false identity also failed definitional equality. The `sorry` control failed because the frontend did not recognize the tactic, so this trial establishes no general `sorry` policy. None of these refusals counts as a kernel rejection of an elaborated proof term.

Repeating quota eight alone took 19.76 seconds for two declarations, even though the import record was a hit and reported 1,168 reused modules. That single process timing includes import handling. It does not measure the cost of the two proof terms in isolation.

### Compiled declarations

I compiled nine separate modules with upstream Lean. Each theorem has a unique qualified name across modules. The trial compares its axiom list with the original, then gives `fln check-olean` the modules, `StableTop`, `Init`, `Std` and their split-module companions. The commands use eight jobs, a 2 GiB input limit and the release policy. The report covers decoded declarations. It says `authority=true`, `k2Checked=false`, `g1Satisfied=false` and `extensionsInterpreted=false`.

| Module set | Declarations | Bodies checked against their declared type | `partial-quarantine` |
|---|---:|---:|---:|
| Standalone identity | 1 | 1 | 0 |
| Day 1 and positive selection | 4 | 4 | 0 |
| Projected frequency summary | 4 | 4 | 0 |
| Five quota edits | 10 | 10 | 0 |
| StableTop | 109 | 105 | 4 |

Checking the full set took 82.45 seconds for 1,177 modules and 117,312 declarations. Checking the library and dependencies alone took 82.97 seconds. These are single observations; subtracting them cannot estimate incremental cost. The script retains per-module agreement grounds in `kernel.json`. It fails if any generated proof lacks body-check evidence, or a trial module receipt is missing or duplicated. A zero skip count alone would miss the four quarantined declarations.

`--verify-receipts` on unchanged inputs took 82.94 seconds. It reported verified coverage for the supplied roots and `trust=recheck` over the same 1,177 modules and 117,312 declarations. This mode provides an independent replay. No low-latency incremental result was demonstrated.

As a policy control, a separate module declared an axiom `unexpected` and used it to prove an arbitrary proposition. Lean reported that dependency and the native compiled checker accepted the module. A proof may type-check relative to an axiom that Tessera forbids. Keep the `propext`, `Classical.choice`, `Quot.sound` allowlist and the graph matcher independent of the compiled check. The negative source mutations cannot be compiled by upstream Lean and therefore do not test the candidate's compiled checker.

**Decision:** retain upstream Lean for interactive checks and receipt issuance. The native frontend can cross-check these generated declarations, and compiled replay can support periodic audits. Neither path currently supplies all the evidence and latency Tessera requires for interactive use.

## Spike 23: graph certificates

```sh
cargo run -q -- certify examples/prefixes.tes --fresh
cargo test --release --bin tessera graph_certificates_and_mutations -- --ignored --nocapture
cargo test --release --test certificate -- --include-ignored
```

To replay an export independently of Tessera's worker and receipt cache:

```sh
work=$(mktemp -d)
cargo run -q -- plan examples/prefixes.tes --certificate > "$work/Prefixes.lean"
mise x lean@4.36.0 -- lean -DwarningAsError=true -R verification \
  -o "$work/StableTop.olean" verification/StableTop.lean
LEAN_PATH="$work" mise x lean@4.36.0 -- lean -DwarningAsError=true "$work/Prefixes.lean"
```

The [exporter](../src/verification/certificate.rs) serializes the original producer from each graph node and the optimized producer from the executable prefix choice. Both sides of the theorem include the literal edges, quotas and ordered field names (UTF-8 bytes) with their slots. The original proof supplied one constructor per paired node and one for the outputs. [Spike 26](#spike-26-verified-graph-checker) replaces that script with a verified checker. The worker checks the actual theorem's axiom list. Independent exports of Day 1 and the four-prefix example both compiled with `propext`, `Classical.choice` and `Quot.sound`.

### What Lean checks

[`Graph.equivalent`](StableTop.lean) proves equality of two eager executions for any initial store and any shared interpretation of unchanged operations. Each slot starts with a full equality guarantee. A bounded sort, stable key ranking, reverse or positive filter replaces that guarantee with equality under strict `take k`. The four local list laws prove this step. A matching take restores full equality for its result, including short-input failure. The proof checks each remaining read against the slot's guarantee, including both operands of an unchanged operation and every returned field. Two takes at the same quota would be safe under these rules, even though Rust conservatively requires a single reader.

Unchanged operations are arbitrary deterministic functions that may fail, indexed by tags for frequencies, product, sum, length and the four arithmetic operations. Thus the theorem handles downstream failure without assuming arithmetic is total. It preserves success versus failure, without comparing diagnostics or internal traces. It does not establish well-typedness, contract validity, the Rust-to-Lean translation, machine-level execution, or the synthesis pass that chose a source program. The statement covers the exported graph pair. Ordinary `run` stays independent of Lean.

### Controls

The [worker trial](../src/worker.rs) certified 35 graphs containing 33 prefix rewrites. A warm check took a median of 9.0 ms over 25 single-pipeline graphs with cutoffs 0, 1, 3, 16 and 17. This measures proof generation, worker exchange and evidence checking after startup. The named and glyph Day 1 programs exported identical certificates.

Lean rejected nine modifications to the optimized graph's direction, quota, wiring, operation or outputs. Five additional tests forced a rewrite that Rust had declined. Both graphs retained the same extra reader: a returned field, either binary operand, a different take or a reversal. The proof failed for each and a subsequent unmodified certificate succeeded. Only compiler-generated proofs enter the worker. No graph verdict is stored under an operation receipt.

## Spike 24: certified synthesis

```sh
cargo run -q -- synth examples/specs/top-three-seven.tes --certify --fresh
cargo test --release --bin tessera certified_synthesis_links -- --ignored --nocapture
cargo test --release --test certificate -- --include-ignored
```

For independent replay with upstream Lean 4.36.0:

```sh
work=$(mktemp -d)
cargo run -q -- synth examples/specs/top-three-seven.tes --certificate > "$work/Ranking.lean"
mise x lean@4.36.0 -- lean -DwarningAsError=true -R verification \
  -o "$work/StableTop.olean" verification/StableTop.lean
LEAN_PATH="$work" mise x lean@4.36.0 -- lean -DwarningAsError=true "$work/Ranking.lean"
```

The [generator](../src/verification/certificate/selection.rs) derives assumptions and goals from the parsed entry declarations. It derives a successful evaluation trace from the graph nodes. `tesseraProof1` states that for every admitted integer list, the optimized graph returns an ordered record of witnesses satisfying all the goals. Its proof rewrites that run using `tesseraProof0` (Spike 23), then checks each reference step against the trace. `Graph.selectionOps` gives frequencies their concrete first-seen count table semantics and fails on unsupported opaque operations. Projecting a smaller prefix requires proofs of both strict takes and their quota inequality.

`--certify` checks both concrete theorems and their axiom dependencies on each request, then performs the ordinary synthesis checks. `--fresh` isolates the worker and rebuilds the library. `--certificate` only emits source. The proof covers supported entry contracts over expanded graphs. Helper contracts are checked separately. Parsing, translation of clauses and graph nodes, and Rust execution remain trusted. Extra clauses outside this fragment, including sorted-input assumptions, block certification.

The worker trial certified 24 combinations of input pool, membership, presentation and quota (2, 16, 17), plus two shared frequency graphs. Median warm time was 35.2 ms over 25 checks after the first graph, including theorem generation and dependency checks, excluding synthesis and ordinary receipt checks. Lean rejected eight changes to the final theorem or proof with the equivalence lemma held fixed: reduced input bound, changed capacity, redirected edge, wrong length, reversed ranking priority, wrong returned value, renamed field and swapped witnesses. The original then passed again. Standalone exports for ordinary, positive and shared frequency selection replayed with `propext`, `Classical.choice` and `Quot.sound`.

## Spike 25: incremental certification

```sh
cargo test --release --bin tessera incremental_selection_edits -- --ignored --nocapture
cargo test --release --test certificate -- --include-ignored
cargo run -q -- synth examples/specs/frequency-summary.tes --certify --branch-proofs
cargo run -q -- synth examples/specs/top-three-seven.tes --certify --branch-proofs
```

The first synthesis needs two ranking directions. The second shares the descending ranking for both outputs and can reuse that single proof. The count is per distinct selection computation leading up to a strict take. Each theorem quantifies over the input and quota. Field names, slot numbers, concrete bounds, nested takes and presentation after selection belong to the graph proof checked on every edit.

The [worker](Worker.lean) indexes terms by the entire generated branch block, including its proof. A digest names each theorem. On a miss Lean elaborates the block against the original imports. On both hits and misses it adds the theorem through the kernel's checked `addDeclCore` path to a fresh environment for this request. The worker commits new terms only after successful elaboration of the graph proof. The client checks the two concrete theorems' axiom dependencies as before. Plain requests see no cached declarations. The in-memory table resets when adding beyond 128 entries or when the worker exits. `--fresh` uses a private worker; no terms are written to disk.

The [edit trial](../src/worker.rs) alternates three paths on the same warm worker for quotas 3 through 23. Each graph returns a most-frequent selection and a smallest-value selection. Rotating the order controls for always running one path first. Changing a comment in each block forces misses while keeping the mathematics fixed.

| Path | Median over 21 graphs |
| --- | ---: |
| Spike 24 inline proof | 44.0 ms |
| Two new branch proofs | 47.8 ms |
| Two reused branch proofs | 39.4 ms |

These timings include source generation, worker exchange, kernel replay where applicable, and dependency validation. They exclude synthesis, worker startup, CLI discovery and ordinary claim receipts. The improvement relative to the inline proof includes a simpler execution trace and bound proof. New branches cost more in this trial. The benchmark makes no timing assertions.

Controls cover renaming and quota changes, partial reuse after replacing a field, rollback on failed links, changing a proof under the same theorem name, missing branch declarations, separate CLI clients and `--fresh` isolation. The standalone exports for positive selection and the two-direction frequency summary replayed with the three allowed axioms using the Spike 24 commands.

## Spike 26: verified graph checker

`certify`, `synth --certify` and their Lean exports now use a single proof term for the graph transformation:

```lean
Graph.checked ops s rfl
```

The theorem statement still lists the two concrete graphs. Lean infers them from the expected result. The kernel accepts `rfl` only when `Graph.check` reduces to `true` for that pair. There is no native evaluation axiom or trusted Boolean result from Rust. [`Graph.check_cert`](StableTop.lean) turns acceptance into the inductive certificate used in Spike 23. `Graph.check_complete` proves the converse for those rules. Completeness here concerns the certificate rules; other behavior-preserving transformations can fall outside them.

The checker compares each optimized node with its required reference node, tracks which slots have only a strict-prefix guarantee, and verifies all readers and outputs. The graphs must end together. This proof applies to the graph equivalence step. At this stage certified synthesis still elaborated the successful execution trace and contract proof.

```sh
cargo test --release --bin tessera graph_checker_trial -- --ignored --nocapture
cargo test --release --bin tessera graph_certificates_and_mutations -- --ignored --nocapture
```

The [paired trial](../src/worker.rs) alternates order on one warm worker. It holds the theorem statement fixed. For synthesis it changes only the equivalence proof, with the same cached selection theorem, strict takes and output goals. Timings cover worker exchange, Lean elaboration and dependency checks, excluding source generation, startup and synthesis search. Bytes are mean Lean request sizes.

| Case | Pairs | Tactics median | Checker median | Bytes, tactics → checker |
| --- | ---: | ---: | ---: | ---: |
| Sort and take | 21 | 5.60 ms | 5.32 ms | 444 → 339 |
| Twelve sort/take outputs | 11 | 41.99 ms | 32.74 ms | 2,612 → 1,795 |
| Two projected frequency outputs, including contracts | 21 | 30.31 ms | 29.37 ms | 2,679 → 2,509 |

The largest observed reduction was 22% for the twelve-output graph. The small differences on the other cases may vary with load. Lean certified 35 graphs with 33 rewrites and rejected 17 mutations, including missing and extra nodes, a changed producer and five unsafe readers. Standalone replay of the four-prefix graph and the top-three/top-seven synthesis export reported only `propext`, `Classical.choice` and `Quot.sound`.

## Spike 27: verified selection checker

```sh
cargo run -q -- synth examples/specs/top-three-seven.tes --certify --input examples/ranking.txt
cargo test --release --bin tessera selection_checker_trial -- --ignored --nocapture
cargo test --release --bin tessera selection_checker_mutations -- --ignored --nocapture
```

`synth --certify` and `synth --certificate` now use two proof terms. `Graph.checked ops s rfl` establishes graph equivalence. `Graph.Selection.certified tesseraProof0 rfl` proves that for **every** input satisfying the serialized bounds, the optimized graph returns an ordered record that meets the named goals. The second `rfl` requires Lean to reduce the selection checker on the reference graph to `true`. Both terms replay with the standalone commands in Spike 24. Use `--branch-proofs` with either flag to reproduce the earlier proof path.

[`Selection.verify`](StableTop.lean) computes a fact for each slot. A pool tracks the input population and its ordering. A frequency table records first-seen keys and counts. A rank records its direction and tie order. A strict take needs a matching bound and produces a prefix whose shorter selections are also justified. For example, taking three from the smallest seven preserves the smallest-three guarantee. Reversing the seven first changes which three come first. The checker therefore keeps the membership and new presentation order after reversal but drops permission to project a shorter prefix.

`infer_valid` proves that each accepted step succeeds and produces the inferred fact. `verify_valid` extends this to eager execution, including unused nodes. `outputs_valid` checks field names, order, arity, quotas, membership and presentation against the actual return slots. `certified` transfers the conclusion through the graph equivalence theorem. The result is a sufficient check for the supported fragment. Unsupported shapes can be refused even when correct. The [Rust exporter](../src/verification/certificate/selection.rs) still translates the source contracts into goals, and Rust execution remains outside this proof.

The [paired trial](../src/worker.rs) varied quotas over 21 graphs per case and alternated the order of both paths on one warm Lean worker. Every branch proof was a cache hit. Medians cover the worker exchange, Lean verification and dependency validation, excluding source generation, search, startup and ordinary receipt checks. Sizes are mean Lean request bytes.

| Selection | Warm branch proofs | Verified checker | Bytes, branches → checker |
| --- | ---: | ---: | ---: |
| Positive, reversed presentation | 30.82 ms | 19.93 ms | 1,949 → 694 |
| Shared ranking with two quotas | 43.60 ms | 26.12 ms | 2,509 → 954 |
| Most and least frequent | 39.52 ms | 24.72 ms | 3,148 → 904 |

Both paths also certified the 26 graphs from Spike 24. All 15 altered certificates passed graph equivalence alone and failed selection checking. Controls included mismatched bounds, missing or renamed fields, changed goals, an unused failing take, an unsupported operation and reversal before projection. Independent positive and projected frequency exports reported only `propext`, `Classical.choice` and `Quot.sound`.

## Spike 28: direct kernel replay

`certify` and the default `synth --certify` now send concrete graph data to the [Lean worker](Worker.lean). The graph request is a compact JSON array of ordered fields, reference nodes and optimized nodes. Selection requests append input bounds and ordered output goals. The same [Rust lowering](../src/verification/certificate.rs) feeds the portable source exports. The worker accepts only the supported data constructors on this path. Field names become lists of UTF-8 bytes.

The worker builds the expected proposition separately from the proof expression. For graph equivalence it constructs a universally quantified equality and applies `Graph.checked` to both graphs and a reflexivity proof. For selection it constructs `Graph.Selection.Certified` and applies `Graph.Selection.certified` to the first theorem and reflexivity. `Environment.addDeclCore` checks each declaration with kernel checking enabled. Acceptance requires the corresponding checker to reduce to `true`. Each request starts in the original imported environment. The driver validates the response path, Lean version, theorem presence and axiom dependencies.

The two certificate requests skip source elaboration. The worker itself still needs to start and load the library. `synth` still performs ordinary claim checks, which can elaborate Lean source on a receipt miss. `--branch-proofs` retains the earlier source path. Both `--certificate` exports remain portable Lean source. The Rust translation and the mapping from data into Lean expressions remain trusted; comparison tests exercise that boundary.

```sh
mise x lean@4.36.0 -- cargo test --release --bin tessera worker::direct -- --ignored --nocapture --test-threads=1
```

The [comparison](Compare.lean) uses `Kernel.isDefEq` on the actual theorem types produced by both paths for seven graph requests and four selection requests. All matched. Strengthening the distinct-count requirement from seven to eight produced a different proposition even though both certificates passed independently. [Rejection tests](../src/worker/direct.rs) exercise malformed payloads, altered nodes, bounds and goals, a missing theorem and isolation after failure.

The paired trial alternates request order for 21 quota edits per case on one warm local worker. It checks version, request path and allowed dependencies and compares axiom reports. Times include communication, checking and dependency collection. Sizes measure the request bodies before transport framing. These measurements exclude source or data generation, CLI startup, search and separate claim checks.

| Case | Source median | Direct median | Mean bytes, source → direct |
| --- | ---: | ---: | ---: |
| Sort and take | 5.85 ms | 0.72 ms | 339 → 85 |
| Positive selection | 15.10 ms | 2.51 ms | 694 → 211 |
| Two projected rankings | 20.28 ms | 3.15 ms | 954 → 237 |
| Most and least frequent | 19.84 ms | 3.59 ms | 904 → 264 |

Separately, twelve release CLI launches of `tessera synth examples/specs/top-three-seven.tes --certify` with an initially empty private cache took 2.34 s for the first launch and a median of 68.4 ms for the remaining eleven. These repeat the same specification and include process startup and ordinary receipt lookup. They do not measure a sequence of edits.

## Spike 30: equivalence between revisions

The [session API](session.md#spike-30-require-equivalent-behavior) compares programs even when they have different slot numbers, execution order and sharing. For example, one program can return `take 3` and `take 7` from the same ranking; another can compute `take 7` first and return its first three entries alongside it. Both fail with fewer than seven keys. If only the three-key result is requested, inserting a seven-key intermediate can introduce failures. Comparing successful outputs alone would miss this change.

`Graph.Pair.checked` in [StableTop.lean](StableTop.lean) proves equality of `Graph.run` on the two **optimized** graphs, for every initial store and every common interpretation of the opaque operations as deterministic partial functions. This observes success or failure and the ordered names and values of all returned fields. Error messages, which failing operation ran first, execution traces and costs are outside the model.

1. Check each optimized graph against its own reference graph with `Graph.checked`.
2. Symbolically execute both reference graphs. Replace slot reads with terms, normalizing a shorter take of a longer take to a direct projection. Keep a success obligation for every executed node, including unused results.
3. Compare the ordered symbolic records and prove mutual implication between the two lists of success obligations. An identical term suffices, as does a longer successful strict take of the same source. The projection rule applies only in a trace where the intermediate succeeded.

The [worker](Worker.lean) constructs a closed equality target independently of the proof application. Lean checks both optimizations and the symbolic comparison by reduction. The [Rust adapter](../src/verification/certificate/pair.rs) separately requires contract preservation in both directions, including scoped helper declarations. This contract matching and the translation to graph data are trusted. Exported Lean proves the graph equality; it does not verify the Rust parser, machine code or contract implementation.

The procedure is sufficient and incomplete. It does not infer arithmetic identities, use entry bounds to remove failure cases or reason about different implementations of opaque operators. Each graph is limited to 32 nodes and a cumulative symbolic tree size of 512, counting repeated binary operands. Exceeding these limits, differing contracts and unconfirmed symbolic equality yield `inconclusive`. Worker startup and transport failures remain errors.

```sh
mise x lean@4.36.0 -- cargo test --release --bin tessera worker::direct -- --ignored --test-threads=1
mise x lean@4.36.0 -- cargo test --release --test service pair_round_trips -- --ignored --nocapture
```

The [worker tests](../src/worker/direct.rs) replay a standalone export and compare its theorem type with direct replay using `Kernel.isDefEq`. They mutate both graph encodings, including reference and optimized nodes, output slots and UTF-8 labels. The [session trial](../tests/service.rs) opens 31 distinct pairs of programs with the larger quota varying from 7 to 37. One uses two direct takes, the other projects the shorter result from the longer. The warm JSON-RPC equivalence request took a median **4.40 ms** and p95 **4.81 ms**. This includes request and reply handling and proof checking. Opening the programs, Lean startup and exporting source are excluded. No pair reused a verdict.

## Spike 31: verified optimization search

[`tessera/optimize`](session.md#spike-31-search-for-a-verified-improvement) works on parsed program revisions. The [proposal generator](../src/verification/search.rs) tries common subexpression elimination and sharing the largest strict take across consumers of a sort, frequency ranking, reversal or positive filter. Every read of the producer must be a take, including reads through binary operands and returned fields. The generator considers joint projections first, plain sharing and subsets, subject to the candidate limit. It preserves unused partial operations, remaps both operands, emits source, reparses it and checks contract preservation in both directions.

The [service](../src/service/engine/optimize.rs) scores the reparsed alternatives, then tries strictly cheaper candidates in cost order. Only the first one with a confirmed pair theorem and the ordinary standalone certificate is published. Contracted programs require selection certification. The head remains unchanged and promotion can reuse the exact pair proof. Neither search completeness nor global optimality is claimed. Scoped helper contracts, more than 32 fields and graphs outside the symbolic checker budget are unsupported.

```sh
mise x lean@4.36.0 -- cargo test --release --test service optimizer -- --include-ignored --nocapture --test-threads=1
```

In a [release trial](../tests/service/optimizer.rs), 33 warm workspace requests on frequency rankings with quotas 1–3 and 6–16 took **7.34 ms median, 7.84 ms p95**. Each request eliminated one full ranking. Timings include the stdio round trip, search, pair proof and selection proof. Starting revisions were synthesized before timing.

Separately, the runtime objective measured a sort feeding takes of 3 and 7 on 10,000 integers `i * 7919 % 10007` for `i` from 0 to 9,999. Median execution fell from **74.23 µs to 17.67 µs** on this sample. Those times exclude search and verification. The kernel establishes the modeled behavior across inputs; runtime measurements make no universal performance guarantee.

## Spike 32: executable specification refinement

[`tessera/refine`](session.md#spike-32-refine-a-specification-by-example) extends the earlier declaration-only repair workflow. The [search](../src/inference/spec/refinement.rs) enumerates missing promises from templates for ordered permutations, smallest/largest selections, positive selections and frequency rankings with first-occurrence ties. It keeps existing clauses and adds only output promises. It never guesses a quota or restricts input admission. Each option must pass a general completeness rule and synthesis with all declarations present. A successful subset suppresses supersets within the template search. This establishes inclusion minimality within the supported search, with no claim about arbitrary specifications.

Observed input/output pairs filter the implementations by actual execution. To ask the next question, Tessera runs remaining implementations on admitted inputs and groups identical outputs. It checks every displayed output against the starting clauses. It minimizes the largest group, then prefers more distinct answers and shorter inputs. The bank contains vectors up to length four over `0,1,2,-1`, plus boundary shapes at the inferred minimum input length and the next two lengths, capped at 64. Search stops early on a complete split. Failure to find a split does not establish equivalence.

```sh
cargo test --release --test refinement
mise x lean@4.36.0 -- cargo test --release --test service refine -- --include-ignored --nocapture --test-threads=1
```

The [session trial](../tests/service/refine.rs) varied quotas from 2 to 32. Generating four competing implementations and a separating question took a median **0.23 ms**, p95 **0.55 ms**, including stdio. Certification is separate. All four choices for a two-element result and both frequency choices in a three-key example were individually resubmitted, certified by Lean and executed on their distinguishing input. [Library tests](../tests/refinement.rs) cover repeated observations, valid unmatched answers, inadmissible inputs and preservation of the original clauses.

## Spike 33: resumable programming

The [programming operation](session.md#spike-33-resumable-programming) combines field-specific example questions, explicit approval of additions, synthesis and kernel verification with a bounded search for improvements. The [implementation](../src/service/engine/program.rs) projects each field onto the common admission conditions and preserves the original declaration order. A candidate for one field never changes the requirements of another. Only approved additions enter the report. A valid answer outside the generated alternatives can stop the job with `noMatch`.

For records, the baseline shares identical computations and leaves rank projections for the optimizer. A checkpoint after certification retains the exact kernel request. The final stage reparses the draft and checks that its request matches before reusing the proof. It publishes only into a fresh family, with rollback on errors. The job never accepts caller-provided proof state. Exported theorems retain the list-model limitations of the [selection](#spike-28-direct-kernel-replay) and [pair](#spike-30-equivalence-between-revisions) checkers.

```sh
mise x lean@4.36.0 -- cargo test --release --test service program -- --include-ignored --nocapture --test-threads=1
```

The [session tests](../tests/service/program.rs) cover interrupted certification, stale or invalid answers, cancellation, independently ambiguous fields, unsupported contracts, disabling optimization, execution of the resulting report and replay of both exported modules in separate Lean processes. For 33 warm runs, the small quota varied from 1 to 3 and the larger quota from 6 to 16. Median time for all three requests was **11.18 ms**, p95 **12.01 ms**. The test immediately answers the example and accepts the proposed clauses. Timings include stdio, synthesis, certification of both implementations, search, equivalence checking and promotion. They exclude process and Lean startup, human decision time, optional exports and execution of the completed program.

## Spike 34: checked arithmetic reports

The [six-field report](../examples/specs/report.tes) asks for count, sum, product, sum of squares, mean and population variance. The [synthesizer](../src/inference/spec/report.rs) emits the individual formulas. The optimizer merges identical expressions, reducing 16 graph operations to 10. This counts graph nodes; it gives no runtime speed guarantee.

`Graph.Report.Certified` in [StableTop.lean](StableTop.lean) equates optimized execution with a separate expression for each declared formula on every input meeting the minimum length. The observation is either failure or an ordered record of values. The symbolic comparison includes every partial operation, so a discarded product that could overflow can invalidate a sum-only implementation. The theorem does not distinguish failure messages or prove that arithmetic always succeeds.

The model checks signed 64-bit integer operations in order. It uses Lean's primitive `Float` operations, retaining the bits of finite values. The specification fixes conversion, centering, squaring, summation and division order. It makes no claim about exact real arithmetic, roundoff bounds or the implementation of floating-point primitives. Rust execution and the translation to Lean remain separate trust boundaries.

```sh
mise x lean@4.36.0 -- cargo test --release --test report
mise x lean@4.36.0 -- cargo test --release --bin tessera report_mutations -- --ignored
mise x lean@4.36.0 -- cargo test --release --test service arithmetic_report_program -- --ignored --nocapture
```

The kernel rejected seven altered cases, including a changed goal, field label, slot, operation and an extra failing computation. The [session test](../tests/service/program.rs) replays both portable certificates in separate Lean processes. Across 31 warm requests varying the input lower bound from 1 to 31, synthesis through promotion took **58.21 ms median**, **73.32 ms p95**. This includes stdio, baseline verification, search, equivalence and winner verification. It excludes startup, exports and sample execution.

## Spike 35: relational scalar reports

The [resolver](../src/inference/spec/equations.rs) repeatedly substitutes fields whose dependencies are known, preserving declaration order. For example, `average = total ÷ count` becomes the mean goal only when `total` and `count` resolve to the input sum and length. Resolution stops with an error on unsupported arithmetic, cycles or undefined names. The [tests](../tests/report.rs) compare the resulting theorem request with the explicit metric version.

This is a bounded vocabulary of [equations](../GUIDE.md#relate-report-fields). Rust resolves them and checks contract preservation on normalized formulas. Lean checks the resulting closed report goals against the graph. The parser and equation resolver remain outside the proof.

## Spike 36: verified pair distance

For [the distance specification](../examples/specs/distance.tes), let `c` be the first element (zero for empty input), `s = ∑ᵢ (xᵢ − c)` and `q = ∑ᵢ (xᵢ − c)²`. The sum over all ordered pairs equals `2(nq − s²)`. Centering lets a constant vector of maximal integers return zero. The energy `q` is one entire row of the nonnegative pair sum, so exceeding the signed 64-bit maximum while accumulating it implies failure of the reference.

In [StableTop.lean](StableTop.lean), `Graph.Report.Distance.identity` proves the algebra for any center. `Distance.loop` proves that the ordered subtraction, square and addition checks succeed exactly when the total fits, for a valid starting accumulator. `Distance.checked` connects that loop to the guarded linear formula. `Report.certified` applies this equality to optimized execution before comparing against the declared goals.

Rust matches the indexed operation tree, computes checked differences and energy, and uses `i128` for the sum and final expression. The bound `s² ≤ nq` and the maximum length of an addressable slice keep the wider intermediates in range. Lean uses mathematical integers for these intermediates. The Rust implementation and tree matcher are tested separately. The proof covers values and failure, excluding error messages.

```sh
mise x lean@4.36.0 -- cargo test --release --test service relational_distance_program -- --ignored
cargo test --release --test report
cargo test --release --lib distance_trial -- --ignored --nocapture
```

Single-core release measurements on this machine, using `i64::MAX − (397i mod 811)` to exercise large offsets:

| Elements | Direct indexed interpreter | Centered loop |
| ---: | ---: | ---: |
| 256 | 206.44 µs | 141 ns |
| 1,024 | 3.30 ms | 543 ns |
| 4,096 | 52.48 ms | 2.18 µs |

The [trial](../src/indexed/mod.rs) reports the median of nine warm rounds, batching 512 calls per centered measurement. It compares the existing quadratic interpreter with the specialized Rust loop. The times include interpreter dispatch on the direct side and exclude parsing, contract replay, Lean and I/O. These figures illustrate scaling; they do not compare against a hand-optimized Rust baseline.

## Spike 37: property-driven rank synthesis

The [solver](../src/quantile.rs) uses input membership and independent bounds on the number of smaller and larger elements. A zero-based sorted position `k` has at most `k` smaller and `n-1-k` larger elements. Both bounds are attained when all values are distinct. At a fraction `p/q`, the two possible positions are `floor((pn-1)/q)` and `floor(pn/q)`. When `pn` is divisible by `q`, distinct inputs expose the ambiguity. One strict inequality determines which position survives.

`Graph.Quantile.Holds` in [StableTop.lean](StableTop.lean) states only membership and the count bounds. `ranked` proves the chosen sorted value satisfies them. For uniqueness, if `a < b`, every input element is above `a` or below `b`. The two complementary bounds with one strict side make that impossible for two valid answers. `certified` checks the concrete graph and proves existence and uniqueness for every nonempty integer list.

Rust parses and normalizes the bounds, and uses `select_nth_unstable` in ordinary execution. The partition routine is outside the proof. [Tests](../tests/quantile.rs) compare both execution modes with independent enumeration across 72 coefficient and boundary choices, including duplicate values. The [service trial](../tests/service/program.rs) accepts each median decision, rejects an altered fraction and replays the exported proof.

## Spike 38: centered polynomial sums

For a two-index polynomial `P(x,y)`, the [planner](../src/indexed/plan.rs) computes `∂P/∂x + ∂P/∂y` on expanded coefficients before folding symmetric terms. A zero derivative means that `P(x-c,y-c)` is constant in `c`. The planner can then factor the shifted polynomial into products of power sums. The [example](../examples/dispersion.tes) yields `2n S₂ + 2n S₄ − 2 S₁² − 8 S₁ S₃ + 6 S₂²`, where `Sₖ` sums the kth powers of the offsets.

```sh
cargo run -q -- plan examples/dispersion.tes
cargo run -q -- plan examples/dispersion.tes --lean | lean --stdin
printf '9223372036854775805 9223372036854775806 9223372036854775807\n' | cargo run -q -- run examples/dispersion.tes
# ⟨result: 48⟩
```

This experiment initially bounded every partial sum by `n²` times the maximum absolute term and used checked `i128` moments around the input range midpoint. [Spike 42](#spike-42-accumulator-selection) refines both choices. Every operation in the original expression still needs a safe interval, even when an overflowing intermediate cancels algebraically.

The optional Lean export proves the derived identity over integers for every center. It does not verify Rust interval propagation or the compiled native backend. This optimization runs in the indexed and composite interpreters and is separate from `tessera/program` certification. [Tests](../tests/indexed.rs) include changed coefficients, large offsets and unsafe cancellation.

## Spikes 39–41: sliding recurrences

The [planner](../src/composite/recurrence.rs) represents a forward shift by `E`. A width `w` window contributes `1 + E + … + E^(w−1)` and a lag `k` contributes `E^k − 1`. Multiplication gives the pipeline weights `K`. The search tries `(1−E)^d K` for `d = 0…6`, stopping early if coefficient bounds would exceed `i64`. Each nonzero weight is one input read and multiply per row. Each difference requires one suffix sum to undo it. Zero extension supplies the terminal conditions; the returned vector contains only complete windows.

Before scoring, a [separate checker](../src/composite/recurrence/evidence.rs) applies the source stages to a centered unit impulse using prefix sums and endpoint subtraction. For a linear shift polynomial this gives every coefficient. The checker integrates each candidate's weights, requires zero residual tails and compares the entire recovered polynomial with that response. A single input suffices here because linearity and shift invariance follow from the restricted stage set.

`plan --lean` exports the concrete coefficients of every accepted order for pipelines with at most 128 original weights. [Recurrence.lean](Recurrence.lean) proves the window and lag laws, telescoping reconstruction on zero-extended integer sequences, and the point edit law. The kernel checks the concrete source expansion and each difference vector. [Tests](../tests/recurrence.rs) change one weight and require rejection. Execution uses the Rust checker and works without Lean. The proof covers integer identities; the Rust guard, slicing, cost estimates, cache implementation and native code remain outside it.

The interpreter supports one output from a chain of up to 32 windows and lags with at most 4,096 original weights. It bounds every original intermediate by the maximum input magnitude times the product of window widths and a factor of two per lag. Failed guards replay the ordered operations, including failures in discarded positions. A further factor of `2^d` bounds the difference rows. When that bound fits, contiguous `i64` passes and a fused suffix loop suffice; otherwise the interpreter uses `i128`. Live indexes use `i128` rows and update row `j−k` by `weight[k] × (new−old)` for each in-range tap. Reading the vector still takes linear time.

### Single-thread trial

```sh
cargo test --release --lib compare_rolling -- --ignored --nocapture
```

One local run on a Ryzen Threadripper 9970X, median of 11 after warmup, microseconds. [Harness](../src/composite/recurrence/trial.rs) uses the three width-31 windows in [smooth.tes](../examples/smooth.tes), checks equality and excludes parsing and rendering. The final column measures a batch of `n` edits with the index already built and no intermediate reads.

| n | Direct checked windows | Derived | Handwritten rolling Rust | n edits |
|---:|---:|---:|---:|---:|
| 4,096 | 57.5 | 7.53 | 6.89 | 22.3 |
| 131,072 | 1,900 | 247 | 220 | 885 |

The derived algorithm trailed fused rolling Rust by about 12% on the larger input. The planner compares estimated costs within its own candidate set. These measurements cover one pipeline and do not establish a general speedup.

## Spike 42: accumulator selection

The [indexed planner](../src/indexed/safety.rs) scans the input range, centers translation-invariant plans and infers two widths. A bound of `n × max(1, max |x−center|)^degree` covers every power and running moment. The combination step also accounts for each coefficient and product of moments. The planner chooses `i32`, `i64` or checked `i128` for each phase. If the widest arithmetic fails, execution returns to the ordered source.

Separately, interval propagation checks the original expression tree in `i64`. Repeated reads of the same axis and squares preserve useful correlations. A simplified expression cannot erase a failing source operation. For each field, one of these rules must cover every ordered prefix:

1. **Uniform:** multiply the negative and positive endpoints of the term interval by the number of terms, including zero as a possible prefix.
2. **Monotone:** for terms of one sign, every prefix lies between zero and the exact total.
3. **Signed mass:** let `T` be the exact total. Bound the sum of absolute term values by `A` using absolute coefficients and absolute power sums **before** combining symmetric terms. For any prefix `p`, `|p| + |T−p| ≤ A`, hence `(T−A)/2 ≤ p ≤ (T+A)/2`. Round inward to integer endpoints. Combining symmetric terms first would incorrectly give a zero bound for `∑i,j x[i]−x[j]`.

4. **Ordered rows** (added after the [discovery trial](../performance/discovery/followup.md)): use prefix extrema per inner power and the exact starting sum of each row. Lean checks signed interval scaling and composition of rows given valid row-prefix bounds. Rust computes the bounds and checks the shortcut for zero row totals.

[Indexed.lean](Indexed.lean) proves that these conditions suffice for the ordered checked fold. `plan --lean` connects each generated identity to that fold through `checkedField` and, where applicable, `checkedCentered`. These theorems assume the stated prefix evidence and exact input terms. Rust computes the intervals, mass bound and accumulator widths; Lean does not check the runtime implementation of those calculations. [Tests](../tests/accumulator.rs) compare 8,000 boundary cases with source evaluation and require Lean to reject a one-unit relaxation of the mass guard.

### Sparse outlier trial

```sh
cargo test --release --test accumulator sparse_outlier_trial -- --ignored --nocapture
```

One single-threaded run on a Threadripper 9970X, median of nine calls after warmup, microseconds. The [distance input](../examples/distance.tes) has one `6,000,000` amid zeros. Timings include guard evaluation and exclude parsing, plan construction and output formatting. The specialized Rust loop centers on the first element and checks the sum of squares.

| n | Ordered interpreter | Adaptive plan | Specialized Rust |
|---:|---:|---:|---:|
| 256 | 167 | 0.381 | 0.200 |
| 1,024 | 3,169 | 0.571 | 0.491 |
| 4,096 | — | 1.923 | 1.873 |
| 100,000 | — | 44.897 | 45.449 |

At 100,000 inputs the plan uses `i64` moments and `i128` combination. The former uniform bound would have requested ten billion ordered terms. The specialized loop wins on the smaller inputs, and the largest sample is effectively tied. This is one workload, with no claim about unseen programs.

## Earlier mathematical experiments

[Part two](#checks-behind-part-two) has ten Python experiments. [Part three](#checks-behind-part-three) adds three more, a guessing game and a Lean proof. [Part four](#checks-behind-part-four) proves what a sort contract determines. [Part five](#checks-behind-part-five) adds six zero-dependency Python checks for observer-quotiented e-graphs, layout/swizzle algebra, compressed arrays, `p`-adic exact solving, parallel recurrences, and `LpBound` / `EC²`. None of these runs Tessera, and there is still no Tessera compiler or benchmark.

## Checks behind part two

Run any of them from the repository root:

```sh
uv run --python 3.12 verification/04_seminaive.py
```

Each file declares its own dependencies (PEP 723), so `uv` fetches what it needs: `z3-solver` for 01, `numpy` for 06, 08 and 09, `tiktoken` and `tokenizers` for 07. Scripts 03, 04, 06, 07 and 08 read puzzle inputs and reference solutions from `../../aoc/2026` and `../../aoc-uiua/2026` (override with `AOC_DIR` and `AOC_UIUA_DIR`). Reference solutions are run as subprocesses with `-B`. Answers for real inputs are compared, never printed. Script 07 also calls the installed `uiua` binary, downloads tokenizer vocabularies on first run, and skips what it cannot reach.

Random seeds are fixed, so counts repeat exactly. Timings are from one 64-core Linux desktop and will differ elsewhere.

| Script | Claim | Result | Evidence |
| --- | --- | --- | --- |
| `01_laws_from_enumeration.py` | Law tables can be mined: enumerate short pipelines over 17 primitives, compare outputs, keep the laws that do not follow from smaller ones. | 2,209 typed pipelines of length ≤ 3 have 879 behaviors. 145 independent laws generate all 1,330 equalities. 107 of them fall under 13 named rules. With `--len 4`: 23,897 pipelines, 5,455 behaviors, 397 candidate laws, of which **8 are false** and are refuted by fresh inputs. | Sampled, then re-sampled on 4,000 fresh inputs |
| | Equality of rearrangement pipelines is decidable by index arithmetic. | Z3 proves all 309 equalities the samples suggest in that fragment (2,467 at length 4), separates 300 of 300 unequal pairs, and refutes `↓1 → ⧻ → +1 ≡ ⧻` on the empty array. | Proved for every length |
| `02_orbit_testing.py` | A function that only compares elements for equality is fixed by its values on one input per equality pattern. | Bounded selection agrees with the stable-sort reference on all 142,418 patterns of length ≤ 10. Reversing the ascending ranking fails on the 4th pattern. Smallest product counterexample: `[2 3 5 7]`, 30 against 105. | Exhaustive up to the bound, for every element type |
| | The reduction is unsound for a plan with a stronger type. | A plan that breaks ties by value passes all 142,418 tests and is wrong. It fails the injective-relabelling law and is caught by the 5th weak order. | Counterexample |
| | `longest_is_maximal` and `wheel_bounds` from the brainstorm. | Hold on all 2,015,538 color sequences of length 1–8. The bound is attained for all 3,002 multisets. | Exhaustive up to the bound |
| `03_backward_sets.py` | Day 8: a slice far into a self-referential sequence needs few backward steps. | Tracing agrees with materializing on 420,000 positions. A 1,000,000-character slice at offset 10¹⁴ shrinks to 5 seed positions in 7 rounds. Position 10¹⁰⁰⁰ needs 13 hops. Real input matches the reference. | Sampled; reference match |
| | Day 11: the set of inputs that reach a target is the preimage of a point, computed with interval sets. | Example: 40 inputs in 19 intervals. 2,000 random programs agree with brute force. Real input matches, and the exact answer needs **122,880 intervals**. | Sampled; reference match |
| `04_seminaive.py` | Day 5: the frontier optimization is the derivative of a union-linear step. | Real input: 79,407 button presses instead of 513,333 (6.5× fewer), same fixed point, matches the reference. A bilinear step needs the bilinear rule: the linear rule returns 354 of 385 elements. | Sampled; reference match |
| `05_closure_semirings.py` | One elimination routine computes the closure `A*` over any closed semiring. | The same code matches Bellman–Ford and graph search on 600 graphs, exhaustive widest-path search on 200, and Gauss–Jordan on 15,131 rational systems. **3,363 solvable rational systems (18.2%) hit a zero pivot**, because a semiring has no row exchange. Eliminating interior vertices leaves boundary distances unchanged on 400 graphs. | Sampled |
| `06_fredholm_certificates.py` | Day 7: each of the three outcomes has a short witness that a checker of under 30 lines can verify without elimination. | 20,000 random systems: witness kind, independent rank computation and checker verdict agree. 20,000 of 20,000 corrupted witnesses are rejected. Real input (800 equations, 911 points): exact elimination 87 ms, check 3.4 ms, and the witness names 144 lines that fix SHOVEL. A float solver rounded to rationals passes the same checker, but is slower here (0.3 to 2 s across runs). | Sampled; every real answer certified |
| `07_tokens.py` | Glyph count is a poor proxy for model cost. | Under `o200k_base`, the 40 candidate glyphs cost 1.88 tokens each on average (9 cost three). Days 1–8 in Uiua: 2,219 tokens as glyphs, 1,594 as English names, 1,654 with one token per glyph, 4,409 for the Python references. Characters differ by 5.4×, tokens by 2.0×, DEFLATE bytes by 2.1×. 22% of the Uiua tokens only parse input. | Measured; the name view formats back to the glyph source for 8 of 8 files |
| `08_squares_plans.py` | Day 3 has a second good plan, and density picks the winner. | Three implementations agree on the published examples, on 400 random grids and on the closed form N²(N²−1)/12. On 141×141 grids the crossover is between 8% and 10% density. Fully dense: 18 ms against 2,243 ms. **The real input (6.5%) is on the sparse side: 8.3 ms against 18.2 ms.** | Sampled; reference match; timings |
| `09_lawful_numbers.py` | A float left fold is order-dependent; a correctly rounded sum is a lawful monoid if chunks exchange exact partials. | 985 different results over 1,000 orders against 1. Exact merging matches on 3,000 of 3,000 chunkings; rounding before merging breaks 2,541. Cost on 750,000 floats: 27.6 ms against 0.10 ms for a SIMD pairwise sum. | Sampled; timings |
| | Wrapping arithmetic is harmless exactly for ring expressions. | `+ - ×`: 20,000 of 20,000 correct mod 2⁶⁴. Add `min`, `<` or `÷` and 892 to 2,507 results that fit at the end come out wrong. | Sampled |
| | Variance is one reduction, and the carrier matters. | `(n, Σx, Σx²)` is exact over ℚ and returns −40 in floats for data near 10⁸ whose true variance is 0.085. `(n, mean, M2)` is right to nine digits there. | Sampled |
| `10_assumption_labels.py` | Label each plan with the minimal assumption sets it needs; one saturation then answers every contract. | Labels agree with a fresh restricted saturation for 16 of 16 subsets, on three sources. Two obligations can be worth nothing alone and 22.9× together. | Exhaustive over subsets, on a toy rule set |

## Reproducing the numbers quoted in the brainstorm

```sh
uv run --python 3.12 verification/01_laws_from_enumeration.py           # add --all for every law, --len 4 for longer pipelines
uv run --python 3.12 verification/02_orbit_testing.py --oeis            # --oeis asks oeis.org to name the two count sequences
uv run --python 3.12 verification/03_backward_sets.py
uv run --python 3.12 verification/04_seminaive.py
uv run --python 3.12 verification/05_closure_semirings.py
uv run --python 3.12 verification/06_fredholm_certificates.py
uv run --python 3.12 verification/07_tokens.py
uv run --python 3.12 verification/08_squares_plans.py
uv run --python 3.12 verification/09_lawful_numbers.py
uv run --python 3.12 verification/10_assumption_labels.py
```

The first ten scripts ran in under a minute.

## What these checks do not show

- Nothing about Tessera's speed. Both day 3 plans are NumPy and Python big-integer code, so the crossover density is specific to those constant factors.
- Nothing about model behavior. Script 07 counts tokens. No model was asked to write or repair anything.
- Days 9, 10 and 12 are not reimplemented. The brainstorm's remarks about them are untested.
- The law miner works on one-argument pipelines over integer arrays. Binary operations, rank and floats are out of scope.
- The parsing share in script 07 rests on a hand classification of lines, listed in the script.

## Checks behind part three

From the repository root, with no puzzle inputs or sibling repositories required:

```sh
uv run --python 3.12 verification/11_questions.py
uv run --python 3.12 verification/12_ties.py
uv run --python 3.12 verification/13_square_edits.py
lean verification/SquareEdits.lean
```

Lean uses only `Std`. Tested with Lean 4.36.0 (`mise x lean@4.36.0 -- lean verification/SquareEdits.lean`). As above, `uv` resolves each script's dependencies. Run Python with assertions enabled.

### 11 — Which question distinguishes the candidates?

This reuses 01's vocabulary, seed, input bank, error sentinel and range limit. It needs `z3-solver` to load 01 and uses PySAT's CaDiCaL solver for minimum column selection. The result type is known. Each distinct row has equal weight.

- Of 150 inputs, greedy separation uses 18. SAT rules out 14 and finds 15. One witness in zero-based bank order: `0 1 3 7 18 20 28 53 81 86 88 99 110 125 130`. The script checks the projection directly. The lower bound trusts the SAT solver.
- Over all 150 inputs, choosing the next full-output example adaptively takes a mean of 1.984 queries and at most 7. On the 15 selected inputs, yes/no tests of a scalar, length or end cell attain the binary tree lower bound: 46,786 total questions over 3,914 array rows and 16,444 over 1,541 scalar rows. Every row is replayed.
- On a fresh bank (seed 99; 150 arrays of lengths 0–14 with elements from −9 to 12), 17 programs diverge from the chosen representatives of four classes. This is finite identification. No model or human performance is measured.

To play, pick a pipeline of at most four steps from `OPS` in 01 and give its result type:

```sh
uv run --python 3.12 verification/11_questions.py --play array
uv run --python 3.12 verification/11_questions.py --play scalar
```

Try `sort` or `sum`. Steps operate left to right; indices are zero-based, rotation is one place left, `grade` returns the stable ascending sorting indices, and `iota` is the range starting at zero. Missing cells and errors answer “no”. An out-of-vocabulary program or a mistaken answer can lead to a spurious match.

### 12 — Which tie decisions are observable?

The four implementations in 02 give four ordered prefixes on the six-element example and four products on the eight-element example. Separately, the script generates all count vectors in `{0,1,2,3}⁶` on keys `−3…2`, drops absent keys, tries both directions and every `k` from zero to one beyond the key count. It checks the shortcut and its witnesses against all legal orders. Of 53,248 cases, 12,824 have certain prefixes, 18,564 more have certain products, 13,668 have ambiguous products and 8,192 fail `take`. The converse for products fails with wrapping arithmetic.

### 13 — What would a patch change?

Every pair of base and flip mask on a 3×3 grid is checked against 08's independent directed-edge count. Another 1,000 random rectangles (seed 13) also exercise the sequential update baseline. The benchmark uses a separate seed, 2026, and samples 1,290 distinct cells from a 141×141 board. It compares patches of 1, 4, 16, 64 and 256 distinct cells to sequential toggles and 08's NumPy `edge_first`. Each timing is the median per call across five batches after warm-up. Boards for NumPy are prepared outside the timer. The break-even estimate charges the entire index build against the saving per preview over the faster baseline. Timings depend on the machine.

`SquareEdits.lean` proves the ordered finite-difference expansion by induction, the per-square Boolean difference rules by exhaustive decision, and the diagonal recovery identities by integer arithmetic. It does not verify the Python implementation, the search in 11 or the timings.

## Checks behind part four

```sh
lean verification/SortLaws.lean
```

Tested with `mise x lean@4.36.0 -- lean verification/SortLaws.lean`, using only `Std`. The file prints the axioms used by each theorem (`propext`, `Quot.sound`).

- `realizable`: every finite list admits a permutation sorted by its integer key.
- `determines_iff`: all such permutations agree on a row-wise projection exactly when tied rows agree on that projection.
- `replacePlan`: two conforming implementations are interchangeable under that projection given the tie condition. The file also checks that the key projection is always determined and exhibits an input where original positions are ambiguous.

The proof covers the list model. It assumes both implementations meet their contracts in `replacePlan`; it does not verify an array compiler, resource use, or either external language.

## Checks behind part five

From the repository root, using only the Python standard library (no puzzle inputs or third-party packages required):

```sh
python3 verification/14_observer_egraph.py
python3 verification/15_layout_swizzle.py
python3 verification/16_compressed_arrays.py
python3 verification/17_padic_solve.py
python3 verification/18_parallel_recurrences.py
python3 verification/19_lp_bounds_and_ec2.py
```

(Each script also declares PEP 723 metadata and runs with `uv run --python 3.12`.)

### 14 — Observer-quotiented e-graphs

Checks the diamond sequence observer lattice (`Exact > Multiset > {Set, Length} > NonEmpty > Dead`) and scalar chain (`SExact > SMod64 > SDead`) across 18 primitives on 8,040 random equivalence pairs. Verifies that 8 local quotient identities derive 20 single-step and 86 two-step elimination laws automatically, that guarded merges in `Multiset` never leak to sibling `Exact` pins on a shared DAG, that `SMod64` eliminates inner wraps without touching `SExact`, and that strict error semantics preserve partial `div2_unsafe -> len` while still dropping upstream `rev` and `dedup` where sound.

### 15 — Hierarchical layout algebra and `𝔽₂` swizzling

Checks CuTe `coalesce`, `compose`, `complement`, `logical_divide`, and `right_inverse` on 361 power-of-two layouts and 4×4 tilings of 16×16 matrices, then measures non-admissible strided compositions (`A = (4,4):(1,10) ∘ B = (5):(3)` and 500 random non-power-of-two cases). On a 32×32 tile with 32 banks, verifies the `𝔽₂` rank theorem against explicit warp bank-conflict counts, proves over all 120 permutations of 5 bits that `rank(I + P) ≤ 4` (so 5-tap bit permutations cannot eliminate diagonal conflicts), and exhibits a 6-tap involution with 1× (zero) conflicts across rows, columns, 4×8 and 8×4 tiles, main diagonals, and anti-diagonals.

### 16 — Reversible-monoid SLPs and wavelet matrices

Checks `M × Mᵒᵖ` involutive monoid summaries across four monoids (sum/count/min/max, Kadane max-subarray, polynomial rolling hash, and a 2-state DFA word counter) against materialized arrays on 200 random slices, then reduces a `10⁵⁰`-element slice inside a `1.01 × 10¹⁰²`-element DAG in ~1.7 ms. Checks a pure-Python wavelet matrix (`access`, `rank`, `select`, `quantile`, and 2D range count) against brute force and measures its build and slice-median break-even on `n = 50,000` (`b = 12`).

### 17 — Dixon `p`-adic lifting for exact rational systems

Compares exact `Fraction` Gaussian elimination against Dixon `p`-adic lifting (`p = 2³¹ − 1`) with Wang rational reconstruction and early-exit exact certification on dense integer systems (`n = 15, 30, 50, 75`), lifts a dual Fredholm certificate from the same mod-`p` LU factors, compares against float64 on a 14×14 scaled Hilbert matrix, and tests a sparse 150-variable Day-7-style network where plain sparse `ℚ` elimination wins on constant factors.

### 18 — Synchronizing DFA scans and parallel Newton (DEER)

Checks binary-tree parallel monoid reduction of a 6-state lexer against sequential lexing on 5,217 characters, measures image-size collapse across chunk lengths 4–256, and exhibits an 800-character input stuck at 3 live states. Implements exact `O(log T)` parallel affine prefix scans for 1D and 2D DEER Newton iteration on `T = 4,096` steps (gated GRU cell and damped nonlinear pendulum) and verifies divergence on the chaotic logistic map (`r = 3.9`, `T = 200`).

### 19 — `LpBound` cardinality bounds and `EC²` active disambiguation

Verifies `ℓₚ`-norm Shannon/Hölder cardinality bounds for 2-paths, triangles (continuous `p ∈ [1, 2]` family), and 4-cycles against exact counts and AGM across 3,000 random graphs (0 underestimates), including grids, triangulated meshes, skewed power-law graphs, and disjoint-hub anti-correlated joins. Compares exact expected query cost of online `EC²` against naive Generalized Binary Search, uniform splitting, and exact Bayes-optimal DP on an equivalence-class trap and 300 random Zipf-prior, variable-cost instances.
