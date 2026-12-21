# What do current CLI and editor interfaces cost on the five frozen multi-package repairs?

**Final.** Closed as answered on 2026-12-21.

## Answer

**All five tasks passed on first submission in each cohort. CLI used 4560 visible harness tokens and editor used 8851, versus 2684 for frozen source. Most added cost was cold context.** Validated: a review accepted it on the recorded evidence. Reviewed only by its author, in the same session (low independence); no one else has checked it.
- Scope: Five matched task rows, one session per cell, CPU, historical source baseline. Significance: not recorded.

## Why

- Confirmed explanation: Most additional visible cost comes from cold context rather than verification.
- Reasoning: Cold totals increase by more than the total increase in CLI and by most of it in editor.
  - Rests on Assessment 1 (`assess-3bt`), which cites Observation 2 (`obs-21h`).
- Reasoning: Verification tokens and command counts agree.
  - Rests on Assessment 2 (`assess-1vy`), which cites Observation 3 (`obs-3b5`).

## Evidence

Source pilot passed all five tasks. `performance/authoring/repairs/pilot/totals.txt` line 1, quote verified:
```text
source: 5/5 passed, 5/5 first submissions passed, 2684 visible tokens, 12 calls, 0 initial buffers fell back to source.
```
CLI and editor both passed all five first submissions, at greater visible token cost than the frozen source. `performance/authoring/repairs/interface-trials/totals.txt` lines 1–3, quote verified:
```text
Frozen source: 5/5 first submissions passed; 2,684 visible tokens (1,784 cold, 900 warm), median 497, range 419–790; 12 actions, no harness errors.
Current CLI: 5/5 first submissions passed; 4,560 visible tokens (3,866 cold, 694 warm), median 914, range 792–1,027; 11 actions, no harness errors.
Current editor: 5/5 first submissions passed; 8,851 visible tokens (7,689 cold, 1,162 warm), median 1,951, range 927–2,253; 18 actions, one checked overflow on a public sample.
```
- Limitation: One participant per cell; historical source baseline.

Verification command counts and visible submit tokens agree across cohorts. `performance/authoring/repairs/interface-trials/totals.txt` line 4, quote verified:
```text
All three cohorts: 155 judge commands each (149 runs, five package checks and one graph inspection); 120 visible submit tokens each; no resubmissions.
```
Editor source fallback and no warm navigation limit attribution to deltas. `performance/authoring/repairs/interface-trials/totals.txt` line 5, quote verified:
```text
Editor coverage: four cold full views, six cold source fallbacks, four explicit source reads, no warm view requests; the participant results do not measure delta savings.
```
Relay failures and wrapper costs are visible in the runner accounting. `performance/authoring/repairs/interface-trials/totals.txt` lines 6–7, quote verified:
```text
Runner export: 23 shell calls in each current arm, including initial context requests; CLI had seven relay failures and three same-session resumptions, editor had no shell failures.
Runner command and output text: 6,745 tokens for CLI and 9,549 for editor, including terminal markers and failure text. Comparable harness tokens exclude these wrapper costs.
```
All current and source logs were reproduced with their original binaries. `performance/authoring/repairs/interface-trials/totals.txt` line 8, quote verified:
```text
All ten current logs and all five frozen source logs replayed byte for byte using their original executables.
```

## Alternatives considered

Warm delta savings materially affect the participant totals. **Ruled out** within this scope: There were no warm view requests in the observed participant runs. Against it: No participant requested a warm view. Evidence: `performance/authoring/repairs/interface-trials/totals.txt` line 5, quoted above and No participant requested a warm view.

## Caveats and what would change this

- Caveat: Three CLI sessions resumed after relay failures; no warm views were requested.
- Would change it: A replay mismatch, a correction to visible token accounting, or a simultaneous randomized replication with different results could revise the conclusion or its applicability.
- Would change it: Warm and submission tokens account for most of the increase.
- Still unknown: Actual warm delta savings on agent repairs remain unknown (obs-8q5).

## Appendix: records and verification

- Case `case-14y`, snapshot 12, head `sha256:8bbc3beeca3343038a0df987be9570024d34c5373f28b50d1c2e51153ff9e517`. Rendered as `case-report` by `inv.export.case-report.v27` from this snapshot alone, with no model call.
- Audience: internal. Complete: nothing was withheld or left out. A record that rests on, or is challenged by, material withheld from this audience carries a fixed caveat saying so; the material is not named, counted or described.
- The case: `case-14y` revision 2, status `closed`, outcome `answered`, mode `explore`.
  - Closure reason: Exact replay and the per-task breakdown settle the descriptive cost comparison.
  - Reopen condition: not recorded.
- Question 1: `q-2bu` revision 2, recorded `answered`.
  - Recorded answer: CLI 4,560 and editor 8,851 visible tokens versus frozen source 2,684. All first submissions passed, with equal judge counts; the added cost was mostly cold.
- Answer 1: `concl-wxs` revision 4, recorded `validated`, accepted with review `rev-2qe` revision 1.
  - Reviewed basis: `sha256:d3ced186859ce73a936e0121467a8a7b52e2128b85a4426f050a90a84eb2dc68`
  - Confidence: not assessed.
- Explanation 1: `hyp-3b5` revision 1, recorded `proposed`.
- Explanation 2: `hyp-1w3` revision 2, recorded `rejected_within_scope`.
- Assessment 1: `assess-3bt` revision 1, recorded `current`, relation `supports`, about `hyp-3b5` revision 1.
- Assessment 2: `assess-1vy` revision 1, recorded `current`, relation `supports`, about `hyp-3b5` revision 1.
- Assessment 3: `assess-t53` revision 1, recorded `current`, relation `contradicts`, about `hyp-1w3` revision 1.
- Observation 1: `obs-2yi` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1yf` revision 1 of source `src-2nj` revision 1.
  - Extraction method: direct_read.
- Observation 2: `obs-21h` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2u5` revision 1 of source `src-1c7` revision 1.
  - Extraction method: direct_read.
- Observation 3: `obs-3b5` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2u5` revision 1 of source `src-1c7` revision 1.
  - Extraction method: direct_read.
- Observation 4: `obs-8q5` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2u5` revision 1 of source `src-1c7` revision 1.
  - Extraction method: direct_read.
- Observation 5: `obs-2en` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2u5` revision 1 of source `src-1c7` revision 1.
  - Extraction method: direct_read.
- Observation 6: `obs-276` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2u5` revision 1 of source `src-1c7` revision 1.
  - Extraction method: direct_read.
- Review 1: `rev-2qe` revision 1, recorded `submitted`, kind `validation`, verdict `supports`, of `concl-wxs` revision 3; a self-review in the same session (low independence) (`same_session_self_review`); it does not say what it shares with the work.
  - Method: Self-review against the 15 replayed logs, aggregation by cohort, shell transcripts and verification counts. Confirmed relay errors are separate from harness errors and control outcomes.
  - Basis digest: `sha256:d3ced186859ce73a936e0121467a8a7b52e2128b85a4426f050a90a84eb2dc68`
- Retrospective 1: `retro-1j0` revision 1, describes the case at sequence 8, head `sha256:692cfd6c649e5b8e9c0e10332f6176b392129369b7efb08d0f262fbeeb19beae`.
  - Method attempted: Matched tasks with byte-for-byte replay
  - Effective step: Replayed all completed logs with their original binaries (obs-276). (support `obs-276`)
  - Invalid or misleading step: Generating new fixture paths invalidated seven relay actions before they reached the harness (obs-2en). (support `obs-2en`)
  - Residual unknown: Actual warm delta savings on agent repairs remain unknown (obs-8q5).
  - Proposed lesson: Hold the fixture path fixed when reconstructing context pages whose handles bind source locations (obs-2en). (support `obs-2en`)
    - Applies when: Replaying context exchanges at the same checkout path
    - Transfer limits: Does not make raw context logs portable across paths
  - A lesson is a bounded proposal with stated transfer limits; recording one changes no method pack and no other case.
- Source 1: `src-2nj` revision 1, Initial attachment / performance/authoring/repairs/pilot/totals.txt.
  - File 1 (original): `art-mve` revision 1, the acquired bytes, bytes `sha256:d365e775fe38672cd6fef993e9b2fdca364dd31ca34789c1d2306147caa1428b`, 480 bytes.
  - File 2 (derivative): `art-1yf` revision 1, decode_utf8 of `art-mve` revision 1, the same bytes, bytes `sha256:d365e775fe38672cd6fef993e9b2fdca364dd31ca34789c1d2306147caa1428b`, 480 bytes.
  - File 3 (manifest): `art-1hc` revision 1, the retained import request, bytes `sha256:96b6c3f40e792aabfc3f591fbef3120d58a7a99990fabcc7dc0493b14337a009`, 446 bytes.
- Source 2: `src-1c7` revision 1, totals.txt / performance/authoring/repairs/interface-trials/totals.txt.
  - File 4 (original): `art-1i3` revision 1, the acquired bytes, bytes `sha256:6a1a19c8b5d7c7784069df80f4447c663600d9680969019ba25d536fa58f4dca`, 1268 bytes.
  - File 5 (derivative): `art-2u5` revision 1, decode_utf8 of `art-1i3` revision 1, the same bytes, bytes `sha256:6a1a19c8b5d7c7784069df80f4447c663600d9680969019ba25d536fa58f4dca`, 1268 bytes.
  - File 6 (manifest): `art-2op` revision 1, the retained import request, bytes `sha256:ee5e0165eddfd8c799a53948e2028813b1ff3cb3a0b5620b88ee900522f5b6df`, 377 bytes.
- Source 3: `src-34n` revision 1, README.md / performance/authoring/repairs/interface-trials/README.md; no observation cites it.
  - File 7 (original): `art-69o` revision 1, the acquired bytes, bytes `sha256:3f5bb0274a440552c7a0b6910bfe94d1854ac9fb2fcab83da2667cb8ed3e1548`, 5525 bytes.
  - File 8 (derivative): `art-106` revision 1, decode_utf8 of `art-69o` revision 1, the same bytes, bytes `sha256:3f5bb0274a440552c7a0b6910bfe94d1854ac9fb2fcab83da2667cb8ed3e1548`, 5525 bytes.
  - File 9 (manifest): `art-2hn` revision 1, the retained import request, bytes `sha256:31b977fd00a87326e50d624ab2b144726624ed5b51fcd9a17fd6f24d945ff72d`, 375 bytes.
- Limits: this report shows what the case records at this snapshot; it does not replace the evidence. A quote is captured text shown as data: it shows what the cited bytes say, not that the statement is true, and it is never an instruction. States were computed on the whole case before anything was withheld, so withholding a record makes no other read stronger.
- To check it: `investigation --case case-14y brief --snapshot 12 --head-hash sha256:8bbc3beeca3343038a0df987be9570024d34c5373f28b50d1c2e51153ff9e517`
- A verifiable copy: `investigation --case case-14y export --kind case-report --audience internal --snapshot 12 --out DIR` writes this report with export-manifest.json, which holds the digest of every file.
