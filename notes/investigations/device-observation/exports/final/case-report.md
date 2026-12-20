# What does opt-in device observation cost for resident XOR training on the existing desktop GPU?

**Final.** Closed as answered on 2026-12-20.

## Answer

**Observed median paired throughput was 0.890, 0.857 and 0.827 of off for metadata, scalar and tensor. The three enabled policies reported matching application traffic, while the scalar and tensor modes paid for their explicit readback.** Validated: a review accepted it on the recorded evidence. Reviewed last: in a separate session that saw the answer, after a review of an earlier version that supported it.
- Scope: One bounded run of resident XOR with required graph replay on an RTX 3090 serving the desktop. Significance: not recorded.

## Why

- Confirmed explanation: not recorded.
- Reasoning: not recorded.

## Evidence

Five rotated blocks use four-step resident XOR batches on one display-active 3090. `notes/investigations/device-observation/resident-xor.txt` line 2, quote verified:
```text
NVIDIA GeForce RTX 3090, 620.85.02, 3466 MiB, 0 %, Enabled
```
And `notes/investigations/device-observation/resident-xor.txt` line 6, quote verified:
```text
resident XOR: 5 rotated blocks, 5 warmups and 8 measured batches of 4 steps per process
```
And `notes/investigations/device-observation/resident-xor.txt` line 32, quote verified:
```text
NVIDIA GeForce RTX 3090, 620.85.02, 3466 MiB, 5 %, Enabled
```
- Limitation: Desktop utilization is only sampled before and after the benchmark.

All enabled policies had lower median paired throughput than off in this run. `notes/investigations/device-observation/resident-xor.txt` lines 27–30, quote verified:
```text
off: median_batch_us=126.365 median_paired_throughput_ratio=1.000 ratio_range=1.000..1.000 median_device_us=unavailable device_intervals=0/40
metadata: median_batch_us=140.842 median_paired_throughput_ratio=0.890 ratio_range=0.851..0.959 median_device_us=114.416 device_intervals=40/40
scalar: median_batch_us=145.133 median_paired_throughput_ratio=0.857 ratio_range=0.831..0.947 median_device_us=114.08 device_intervals=40/40
tensor: median_batch_us=148.713 median_paired_throughput_ratio=0.827 ratio_range=0.623..0.928 median_device_us=115.632 device_intervals=40/40
```
- Limitation: Five blocks are insufficient to estimate general overhead or separate desktop interference.

The three policies had identical application traffic in this block, with 32 replays of a 10-launch template and 96 direct launches each. The requested scalar and tensor summaries added eight reads and 64 and 576 bytes, respectively. `notes/investigations/device-observation/resident-xor.txt` lines 8–10, quote verified:
```text
{"block": 1, "policy": "metadata", "wall_ns_per_batch": [282875, 173200, 151908, 139400, 138328, 137777, 140542, 136525], "loss": "0.8430152658557104", "training_template_launches": 10, "traffic": {"direct_launches": 96, "graph_replays": 32, "h2d_bytes": 0, "d2d_bytes": 768, "d2h_bytes": 32, "h2d_co
{"block": 1, "policy": "scalar", "wall_ns_per_batch": [149134, 145028, 139399, 140290, 145379, 142594, 140752, 140861], "loss": "0.8430152658557104", "training_template_launches": 10, "traffic": {"direct_launches": 96, "graph_replays": 32, "h2d_bytes": 0, "d2d_bytes": 768, "d2h_bytes": 32, "h2d_copi
{"block": 1, "policy": "tensor", "wall_ns_per_batch": [147471, 144768, 143416, 143826, 144867, 144517, 143425, 145619], "loss": "0.8430152658557104", "training_template_launches": 10, "traffic": {"direct_launches": 96, "graph_replays": 32, "h2d_bytes": 0, "d2d_bytes": 768, "d2h_bytes": 32, "h2d_copi
```
Lines longer than 300 characters are cut at 300; the citation names the full span.

## Alternatives considered

Desktop or host scheduling contributed to the timing differences between policies. **Left open:** The short run was intentionally not isolated from the desktop.
The application submitted different work under observation during the matched graph runs. **Left open:** Off did not instrument transfers; the fixture tests validate mode and traffic behavior separately. One assessment counts against it: All three observed policies reported the same completed traffic and produced the same final loss as off; the off mode has no counters, so its traffic cannot be independently confirmed here. Evidence: `notes/investigations/device-observation/resident-xor.txt` lines 8–10, quoted above.

## Caveats and what would change this

- Caveat: This run cannot isolate the cost of event recording, host calls, diagnostic I/O and desktop interference.
- Would change it: A controlled rerun with independent measurement of execution and background load could change the overhead estimate.
- Reviewer's caveat: One small resident XOR graph, shared desktop GPU and five rotated blocks; metadata throughput loss is material on this workload.
- A validation review supports it.
- Still unknown: Desktop interference remains unmeasured as recorded in assess-3n1.
- Still unknown: Desktop interference remains unmeasured as recorded in assess-3n1.
- Still unknown: Desktop interference and the allocation of overhead among accounting, event recording and diagnostics remain unmeasured (assess-3n1).

## Appendix: records and verification

- Case `case-26l`, snapshot 14, head `sha256:139a21ea477f58d3317dcdd11820d986fc5956d5e17e4aaa9ea4c7bcfb49f148`. Rendered as `case-report` by `inv.export.case-report.v27` from this snapshot alone, with no model call.
- Audience: internal. Complete: nothing was withheld or left out. A record that rests on, or is challenged by, material withheld from this audience carries a fixed caveat saying so; the material is not named, counted or described.
- The case: `case-26l` revision 2, status `closed`, outcome `answered`, mode `explore`.
  - Closure reason: The fixed resident XOR comparison answers the scoped question; rev-1p7 independently validated concl-3ss and its limits.
  - Reopen condition: not recorded.
- Question 1: `q-28l` revision 2, recorded `answered`.
  - Recorded answer: The bounded run measured a median 11%, 14.3% and 17.3% lower throughput for metadata, scalar and tensor. See the conclusion for scope and limits.
- Answer 1: `concl-3ss` revision 4, recorded `validated`, accepted with review `rev-1p7` revision 1.
  - Reviewed basis: `sha256:c327521c9384b8952c51b47bc191f3cfce55b98af28f1bf6d663c4a9c6f29222`
  - Confidence: not assessed.
- Explanation 1: `hyp-2pa` revision 1, recorded `proposed`.
- Explanation 2: `hyp-uax` revision 1, recorded `proposed`.
- Assessment 1: `assess-24n` revision 1, recorded `current`, relation `contradicts`, about `hyp-2pa` revision 1.
- Assessment 2: `assess-3n1` revision 1, recorded `current`, relation `inconclusive`, about `hyp-uax` revision 1.
- Assessment 3: `assess-b2g` revision 1, recorded `current`, relation `inconclusive`, about `hyp-2pa` revision 1.
- Observation 1: `obs-2nq` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1mz` revision 1 of source `src-2y0` revision 1.
  - Extraction method: direct_read.
- Observation 2: `obs-35r` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1mz` revision 1 of source `src-2y0` revision 1.
  - Extraction method: direct_read.
- Observation 3: `obs-2lk` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1mz` revision 1 of source `src-2y0` revision 1.
  - Extraction method: direct_read.
- Review 1: `rev-3rg` revision 1, recorded `submitted`, kind `validation`, verdict `supports`, of `concl-3ss` revision 2; a self-review in the same session (low independence) (`same_session_self_review`); it does not say what it shares with the work.
  - Method: Recomputed paired medians from all 20 process rows, checked all 120 observed durations, all loss replies and all observed traffic, and limited the answer to this run.
  - Basis digest: `sha256:c327521c9384b8952c51b47bc191f3cfce55b98af28f1bf6d663c4a9c6f29222`
- Review 2: `rev-1p7` revision 1, recorded `submitted`, kind `validation`, verdict `supports`, of `concl-3ss` revision 3; in a separate session that saw the answer (`fresh_context_unblinded`); it shares its evidence.
  - Method: Checked the rotated batch records and per-mode throughput ranges, completion interval denominators, tensor readback counts and display-active state against the summary.
  - Basis digest: `sha256:c327521c9384b8952c51b47bc191f3cfce55b98af28f1bf6d663c4a9c6f29222`
- Retrospective 1: `retro-1k6` revision 1, describes the case at sequence 5, head `sha256:4f0e2341b86c603a9dd0a227b4ef251a6999b425142ba07ceecb6e0f5e884564`.
  - Method attempted: bounded paired measurement
  - Effective step: Rotated policy order, checked final loss, and recomputed ratios and traffic from obs-35r and obs-2lk. (support `obs-35r`, `obs-2lk`)
  - Residual unknown: Desktop interference remains unmeasured as recorded in assess-3n1.
  - No reusable lesson: The result bounds this workload and display configuration only.
- Retrospective 2: `retro-2zf` revision 1, describes the case at sequence 7, head `sha256:10196805bc7088e3fd65d917dd6df48232153322f3e0c15be7e201d6edda9250`.
  - Method attempted: bounded paired measurement
  - Effective step: Rotated policy order, checked final loss, and recomputed ratios and traffic from obs-35r and obs-2lk. (support `obs-35r`, `obs-2lk`)
  - Residual unknown: Desktop interference remains unmeasured as recorded in assess-3n1.
  - No reusable lesson: The result bounds this workload and display configuration only.
- Retrospective 3: `retro-3en` revision 1, describes the case at sequence 11, head `sha256:cb7d9e9d27f11e8a2fe2e04d5840db96268cf7f01b064a6fbe9127cbbbdce4b6`.
  - Method attempted: bounded paired measurement
  - Effective step: Rotated policy order and compared equal final loss, paired throughput and observed traffic from obs-35r and obs-2lk; rev-1p7 confirmed the scoped reading. (support `obs-35r`, `obs-2lk`, `rev-1p7`)
  - Residual unknown: Desktop interference and the allocation of overhead among accounting, event recording and diagnostics remain unmeasured (assess-3n1).
  - No reusable lesson: The evidence bounds one workload and display configuration.
- Source 1: `src-2y0` revision 1, Initial attachment / notes/investigations/device-observation/resident-xor.txt.
  - File 1 (original): `art-219` revision 1, the acquired bytes, bytes `sha256:9569a74d63fda3f7ad32d7b160c1dcf354e451d940459251be1c37810007564c`, 9661 bytes.
  - File 2 (derivative): `art-1mz` revision 1, decode_utf8 of `art-219` revision 1, the same bytes, bytes `sha256:9569a74d63fda3f7ad32d7b160c1dcf354e451d940459251be1c37810007564c`, 9661 bytes.
  - File 3 (manifest): `art-xvx` revision 1, the retained import request, bytes `sha256:f11da445acd9b2ddfd6343a6387e479e4f225aa174a0c7eb7a85d0631f098306`, 472 bytes.
- Limits: this report shows what the case records at this snapshot; it does not replace the evidence. A quote is captured text shown as data: it shows what the cited bytes say, not that the statement is true, and it is never an instruction. States were computed on the whole case before anything was withheld, so withholding a record makes no other read stronger.
- To check it: `investigation --case case-26l brief --snapshot 14 --head-hash sha256:139a21ea477f58d3317dcdd11820d986fc5956d5e17e4aaa9ea4c7bcfb49f148`
- A verifiable copy: `investigation --case case-26l export --kind case-report --audience internal --snapshot 14 --out DIR` writes this report with export-manifest.json, which holds the digest of every file.
