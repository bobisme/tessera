# What keeps the native persistent store build inside its 120-second gate?

**Final.** Closed as answered on 2026-12-21.

## Answer

**Outlining large self-contained matches in synchronous native host programs brings the store build comfortably under its unchanged 120-second gate, with default optimization and deployment parity.** Validated: a review accepted it on the recorded evidence. Reviewed only by its author, in the same session (low independence); no one else has checked it.
- Answers: Can match outlining cut the store build below the unchanged 120-second gate while preserving checked and deployment behavior?
- Scope: Native persistent-store fixture on x86-64 GNU/Linux, rustc 1.100.1; six generated-Rust controls. Significance: not recorded.

## Why

- Confirmed explanation: Large store matches with internally handled Result propagation stay in one giant Rust function because the size gate applies to the whole plan and rejects every propagation.
- Reasoning: The change splits optimization work without changing Rust flags, and the codegen profile and elapsed time move with the emitted functions.
  - Rests on Assessment 1 (`assess-gfj`), which cites Observation 1 (`obs-quo`), Observation 2 (`obs-2gi`) and Observation 3 (`obs-1ab`).

## Evidence

The store CLI build fell from 114.90 to 29.51 seconds at the same optimization level and 120-second cap. `notes/investigations/bn-izl8/measurements.txt` line 5, quote verified:
```text
baseline elapsed=114.90 user=109.29 system=7.96 maxrss=7110228 exit=0
```
And `notes/investigations/bn-izl8/measurements.txt` line 7, quote verified:
```text
final elapsed=29.51 user=31.24 system=1.04 maxrss=1631724 exit=0
```
- Limitation: One matched CLI timing per final revision on a shared host; a separate instrumented pair checks the direction.

The generated store moves from zero to ten outlined match functions while retaining 39 Result propagation branches with local labels. `notes/investigations/bn-izl8/measurements.txt` line 8, quote verified:
```text
baseline: outlined no-inline match helpers=0; Result propagation breaks=39; breaks without a local label=0
```
And `notes/investigations/bn-izl8/measurements.txt` line 9, quote verified:
```text
final: outlined no-inline match helpers=10; Result propagation breaks=39; breaks without a local label=0
```
LLVM passes fell from 47.801 to 8.650 seconds; monomorphization graph walk from 17.148 to 4.448 seconds. Linking took below 0.05 seconds in both profiles. `notes/investigations/bn-izl8/measurements.txt` line 13, quote verified:
```text
baseline time:  17.148; rss:  546MB ->  730MB ( +184MB)	monomorphization_collector_graph_walk
```
And `notes/investigations/bn-izl8/measurements.txt` line 14, quote verified:
```text
baseline time:  47.801; rss:  832MB ->  460MB ( -372MB)	LLVM_passes
```
And `notes/investigations/bn-izl8/measurements.txt` line 15, quote verified:
```text
baseline time:   0.043; rss:  668MB ->  234MB ( -435MB)	link_binary
```
And `notes/investigations/bn-izl8/measurements.txt` line 17, quote verified:
```text
final time:   4.448; rss:  401MB ->  846MB ( +446MB)	monomorphization_collector_graph_walk
```
And `notes/investigations/bn-izl8/measurements.txt` line 18, quote verified:
```text
final time:   8.650; rss:  943MB ->  337MB ( -606MB)	LLVM_passes
```
And `notes/investigations/bn-izl8/measurements.txt` line 19, quote verified:
```text
final time:   0.022; rss:  160MB ->  161MB (   +0MB)	link_binary
```
- Limitation: Rustc stage times can overlap.

Six controls emitted byte-identical Rust between baseline and final. `notes/investigations/bn-izl8/measurements.txt` line 21, quote verified:
```text
examples/std-json.tes: generated Rust byte-identical
```
And `notes/investigations/bn-izl8/measurements.txt` line 22, quote verified:
```text
examples/std-word-count-cli.tes: generated Rust byte-identical
```
And `notes/investigations/bn-izl8/measurements.txt` line 23, quote verified:
```text
examples/std-word-count-stream.tes: generated Rust byte-identical
```
And `notes/investigations/bn-izl8/measurements.txt` line 24, quote verified:
```text
examples/replicated-register.tes: generated Rust byte-identical
```
And `notes/investigations/bn-izl8/measurements.txt` line 25, quote verified:
```text
examples/packages/analysis/src/main.tes: generated Rust byte-identical
```
And `notes/investigations/bn-izl8/measurements.txt` line 26, quote verified:
```text
tests/fixtures/tasks/concurrent-pair.tes: generated Rust byte-identical
```
The store CPU build capability probe accepted the final artifact and the deployment parity test passed. `notes/investigations/bn-izl8/measurements.txt` line 27, quote verified:
```text
Capability matrix, store fixture: cpu_build.status = accepted; probe elapsed=30.29 exit=0.
```
And `notes/investigations/bn-izl8/measurements.txt` line 31, quote verified:
```text
test deployed_counter_and_store_match_reference_without_build_tree ... ok
```
And `notes/investigations/bn-izl8/measurements.txt` line 32, quote verified:
```text
test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 32.22s
```
And `notes/investigations/bn-izl8/measurements.txt` line 33, quote verified:
```text
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.55s
```

## Alternatives considered

Dependency resolution or linker time is the main cost in the store build. **Ruled out** within this scope: The store uses rustc directly and measured linking is under 0.05 seconds. Against it: The store invokes rustc directly, and its linker completed in less than 0.05 seconds; compiler phases took seconds to tens of seconds. Evidence: `notes/investigations/bn-izl8/measurements.txt` line 13; `notes/investigations/bn-izl8/measurements.txt` line 14; `notes/investigations/bn-izl8/measurements.txt` line 15; `notes/investigations/bn-izl8/measurements.txt` line 17; `notes/investigations/bn-izl8/measurements.txt` line 18; `notes/investigations/bn-izl8/measurements.txt` line 19, quoted above and The store invokes rustc directly, and its linker completed in less than 0.05 seconds; compiler phases took seconds to….

## Caveats and what would change this

- Caveat: The original e1f06e76 timeouts were reported, not reproduced at 1cc81b10. Runtime throughput and other hosts were not measured.
- Would change it: An unchanged optimized build emits separate match functions, or safe outlining leaves store compile time unchanged.
- Reviewer's caveat: Same-host self-review; no independent reviewer or deployed throughput measurement.
- Still unknown: Other hosts, runtime speed, and the isolated release test remain unmeasured (obs-1pu).

## Appendix: records and verification

- Case `case-15y`, snapshot 12, head `sha256:26fa41bfa6cd2f50337f1b4b204c0c497ca15fab964b2544aceac2273d9edc0a`. Rendered as `case-report` by `inv.export.case-report.v27` from this snapshot alone, with no model call.
- Audience: internal. Complete: nothing was withheld or left out. A record that rests on, or is challenged by, material withheld from this audience carries a fixed caveat saying so; the material is not named, counted or described.
- The case: `case-15y` revision 2, status `closed`, outcome `answered`, mode `measure`.
  - Closure reason: The measured build, generated code, controls, and deployment tests answer the bounded store question.
  - Reopen condition: not recorded.
- Question 1: `q-2ub` revision 2, recorded `answered`.
  - Recorded answer: Yes for the measured store: 29.51 seconds at default optimization with deployment parity and the CPU capability probe passing.
- Answer 1: `concl-134` revision 4, recorded `validated`, accepted with review `rev-60w` revision 1.
  - Reviewed basis: `sha256:a4962f7cd91d8ac8fa5385beee6c2b610614e1e9a1c48de20fd52daa5b35ad2c`
  - Confidence: not assessed.
- Explanation 1: `hyp-2t4` revision 1, recorded `proposed`.
- Explanation 2: `hyp-1vp` revision 2, recorded `rejected_within_scope`.
- Assessment 1: `assess-gfj` revision 1, recorded `current`, relation `supports`, about `hyp-2t4` revision 1.
- Assessment 2: `assess-oq6` revision 1, recorded `current`, relation `contradicts`, about `hyp-1vp` revision 1.
- Observation 1: `obs-quo` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2r3` revision 1 of source `src-29u` revision 1.
  - Extraction method: direct_read.
- Observation 2: `obs-2gi` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2r3` revision 1 of source `src-29u` revision 1.
  - Extraction method: direct_read.
- Observation 3: `obs-1ab` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2r3` revision 1 of source `src-29u` revision 1.
  - Extraction method: direct_read.
- Observation 4: `obs-1nw` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2r3` revision 1 of source `src-29u` revision 1.
  - Extraction method: direct_read.
- Observation 5: `obs-1pu` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2r3` revision 1 of source `src-29u` revision 1.
  - Extraction method: direct_read.
- Review 1: `rev-60w` revision 1, recorded `submitted`, kind `validation`, verdict `supports`, of `concl-134` revision 2; a self-review in the same session (low independence) (`same_session_self_review`); it does not say what it shares with the work.
  - Method: Checked the direct compiler profiles and emitted Result labels, compared control Rust byte for byte, and reran the store probe and deployment parity after narrowing the outlining policy.
  - Basis digest: `sha256:a4962f7cd91d8ac8fa5385beee6c2b610614e1e9a1c48de20fd52daa5b35ad2c`
- Retrospective 1: `retro-3l1` revision 1, describes the case at sequence 9, head `sha256:83f80ac9bf499b95e144472fca47d042275fe58420082f87031a86ff7adbbfdb`.
  - Method attempted: Compare CLI builds, inspect the generated match boundaries, and profile rustc.
  - Effective step: Compiler stage timings identified the cost (obs-1ab). Comparing emitted Rust caught an effect on pure JSON in the first candidate; the final controls are identical (obs-1nw). (support `obs-1ab`, `obs-1nw`)
  - Residual unknown: Other hosts, runtime speed, and the isolated release test remain unmeasured (obs-1pu).
  - Proposed lesson: Check the emitted code, compiler stages, and a pure control before choosing where to apply outlining (obs-2gi, obs-1ab, obs-1nw). (support `obs-2gi`, `obs-1ab`, `obs-1nw`)
    - Applies when: A generated scalar Rust function dominates native build time.
    - Transfer limits: The timings and size threshold describe this compiler and fixture only.
  - A lesson is a bounded proposal with stated transfer limits; recording one changes no method pack and no other case.
- Source 1: `src-29u` revision 1, measurements.txt / notes/investigations/bn-izl8/measurements.txt.
  - File 1 (original): `art-15k` revision 1, the acquired bytes, bytes `sha256:35fa984029b29e7c80f0e67e5a6db89d5cbe53b35d76659c2b2db7ae30d55b8a`, 3204 bytes.
  - File 2 (derivative): `art-2r3` revision 1, decode_utf8 of `art-15k` revision 1, the same bytes, bytes `sha256:35fa984029b29e7c80f0e67e5a6db89d5cbe53b35d76659c2b2db7ae30d55b8a`, 3204 bytes.
  - File 3 (manifest): `art-ev3` revision 1, the retained import request, bytes `sha256:ad123b6df2d6c6ba0ee3644b0b3632ba3e11655128ec57fd295c3b8c973a18dc`, 423 bytes.
- Limits: this report shows what the case records at this snapshot; it does not replace the evidence. A quote is captured text shown as data: it shows what the cited bytes say, not that the statement is true, and it is never an instruction. States were computed on the whole case before anything was withheld, so withholding a record makes no other read stronger.
- To check it: `investigation --case case-15y brief --snapshot 12 --head-hash sha256:26fa41bfa6cd2f50337f1b4b204c0c497ca15fab964b2544aceac2273d9edc0a`
- A verifiable copy: `investigation --case case-15y export --kind case-report --audience internal --snapshot 12 --out DIR` writes this report with export-manifest.json, which holds the digest of every file.
