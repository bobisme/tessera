# Does preparing a captured UTF-8 query once per ordered map improve full-call latency including finder setup?

**Final.** Closed as answered on 2026-12-21.

## Answer

**The lazy query path beat prior planned execution in every pair, including oversized queries where eager preparation had regressed. Rust retained lower medians throughout.** Validated: a review accepted it on the recorded evidence. Reviewed only by its author, in the same session (low independence); no one else has checked it.
- Scope: Five pairs per case, one pinned CPU, three entry points with five synthetic inputs each. Significance: not recorded.

## Why

- Confirmed explanation: not recorded.
- Reasoning: not recorded.

## Evidence

The first prior oversize flags call took 8032 ns. standard input (Source 1) lines 14–16, quote verified:
```text
flags	oversize	source	62	41199	8019
flags	oversize	planned	62	41199	8032
flags	oversize	rust	6	8324	17560
```
The initial eager oversize flags path took 16418 ns and Rust took 15491 ns. standard input (Source 2) lines 14–16, quote verified:
```text
flags	oversize	source	62	41199	7173
flags	oversize	planned	24	22261	16418
flags	oversize	rust	6	8324	15491
```
Lazy flags won five pairs for each case. Oversize took 1687 ns and rare 38407 ns. standard input (Source 3) lines 2–6, quote verified:
```text
flags	tiny	4668	1445	3.23	5	201	68	24
flags	rare	656444	38407	17.092	5	20079	10830	1066
flags	unicode	638495	38888	16.419	5	19925	11238	1066
flags	long	1147024	162032	7.079	5	139250	10896	1066
flags	oversize	8032	1687	4.761	5	907	62	24
```
Lazy filtering reduced rare median from 660311 to 20609 ns and allocation calls from 10325 to 45. All cases won five pairs. standard input (Source 3) lines 7–11, quote verified:
```text
main	tiny	4289	2074	2.068	5	214	74	26
main	rare	660311	20609	32.04	5	16360	10325	45
main	unicode	858701	20667	41.549	5	15867	10741	121
main	long	1604330	181872	8.821	5	170640	10395	60
main	oversize	9787	2907	3.367	5	1015	65	22
```
Count rare median fell from 826623 to 20551 ns. All cases won five pairs. standard input (Source 3) lines 12–16, quote verified:
```text
count	tiny	5701	2004	2.845	5	175	72	21
count	rare	826623	20551	40.223	5	15533	10320	31
count	unicode	842568	20324	41.457	5	16368	10732	31
count	long	1588855	167991	9.458	5	158305	10388	31
count	oversize	9808	2986	3.285	5	1067	65	21
```

## Alternatives considered

No other explanation is recorded.

## Caveats and what would change this

- Caveat: The eager run is a single diagnostic. Synthetic inputs and a reused plan limit generalization.
- Would change it: A reversed paired timing or an unequal answer on the frozen inputs.
- Still unknown: Only synthetic workloads and same-session review.

## Appendix: records and verification

- Case `case-28d`, snapshot 9, head `sha256:0d164a1f22bfb52ea7a29e8cf1ee835a19ec68a5e50d0f5a03ffd345879c5aaa`. Rendered as `case-report` by `inv.export.case-report.v27` from this snapshot alone, with no model call.
- Audience: internal. Complete: nothing was withheld or left out. A record that rests on, or is challenged by, material withheld from this audience carries a fixed caveat saying so; the material is not named, counted or described.
- The case: `case-28d` revision 2, status `closed`, outcome `answered`, mode `explore`.
  - Closure reason: Full-call comparisons retained and query scope tested.
  - Reopen condition: not recorded.
- Answer 1: `concl-1e9` revision 3, recorded `validated`, accepted with review `rev-13d` revision 1.
  - Reviewed basis: `sha256:f511efd30023ed600dc73087aff40c800b8e3f1f053f25813cb22fc03af8996d`
  - Confidence: not assessed.
- Observation 1: `obs-1du` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-25o` revision 1 of source `src-2ar` revision 1.
  - Extraction method: direct_read.
- Observation 2: `obs-1rh` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-2vf` revision 1 of source `src-37h` revision 1.
  - Extraction method: direct_read.
- Observation 3: `obs-28m` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-14h` revision 1 of source `src-22h` revision 1.
  - Extraction method: direct_read.
- Observation 4: `obs-2ff` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-14h` revision 1 of source `src-22h` revision 1.
  - Extraction method: direct_read.
- Observation 5: `obs-1tz` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-14h` revision 1 of source `src-22h` revision 1.
  - Extraction method: direct_read.
- Review 1: `rev-13d` revision 1, recorded `submitted`, kind `validation`, verdict `supports`, of `concl-1e9` revision 2; a self-review in the same session (low independence) (`same_session_self_review`); it does not say what it shares with the work.
  - Method: Checked the harness, allocation medians and paired wins, including the initial eager regression. Source execution and Rust answers are checked by the harness.
  - Basis digest: `sha256:f511efd30023ed600dc73087aff40c800b8e3f1f053f25813cb22fc03af8996d`
- Retrospective 1: `retro-y4d` revision 1, describes the case at sequence 6, head `sha256:b7aa9f20c961aa72c6f7445ba77c1748acfdf2f965ef035a432231e1a3532222`.
  - Method attempted: Five alternating pairs of pinned release binaries
  - Effective step: Oversized query control caught setup cost; delayed preparation removed it. (support `case-28d`)
  - Residual unknown: Only synthetic workloads and same-session review.
  - No reusable lesson: Specific to substring precomputation.
- Source 1: `src-2ar` revision 1, Initial attachment / Initial attachment.
  - File 1 (original): `art-21b` revision 1, the acquired bytes, bytes `sha256:3dfe9897563f2251af3ca9c1ecaeb9f3d632f970792b5d963d063c32d8f6b94e`, 1646 bytes.
  - File 2 (derivative): `art-25o` revision 1, decode_utf8 of `art-21b` revision 1, the same bytes, bytes `sha256:3dfe9897563f2251af3ca9c1ecaeb9f3d632f970792b5d963d063c32d8f6b94e`, 1646 bytes.
  - File 3 (manifest): `art-3ks` revision 1, the retained import request, bytes `sha256:5693b5259409810e741d1d2b7774509f0bc7dda291c27468bae57ea873a90845`, 476 bytes.
- Source 2: `src-37h` revision 1, Eager query trial / eager.tsv.
  - File 4 (original): `art-1y4` revision 1, the acquired bytes, bytes `sha256:1a1dea967300f46a27d3deb2ad00f223ad782dae1c19e29b540704a618bf194c`, 1606 bytes.
  - File 5 (derivative): `art-2vf` revision 1, decode_utf8 of `art-1y4` revision 1, the same bytes, bytes `sha256:1a1dea967300f46a27d3deb2ad00f223ad782dae1c19e29b540704a618bf194c`, 1606 bytes.
  - File 6 (manifest): `art-1pj` revision 1, the retained import request, bytes `sha256:b886fed2c4cab0804991ea18f00e95cbb12fd88aef18b659583477f6bd114f86`, 223 bytes.
- Source 3: `src-22h` revision 1, Paired runtime query medians / medians.tsv.
  - File 7 (original): `art-3ik` revision 1, the acquired bytes, bytes `sha256:aaf9a6a0535692576e71549973c782cacd23a532c7c610f2a58f280f30562733`, 766 bytes.
  - File 8 (derivative): `art-14h` revision 1, decode_utf8 of `art-3ik` revision 1, the same bytes, bytes `sha256:aaf9a6a0535692576e71549973c782cacd23a532c7c610f2a58f280f30562733`, 766 bytes.
  - File 9 (manifest): `art-240` revision 1, the retained import request, bytes `sha256:b26493e250553ee56cf7baf2fe8af6221affdbb1f59dc73beb614223b29ee8ca`, 235 bytes.
- Limits: this report shows what the case records at this snapshot; it does not replace the evidence. A quote is captured text shown as data: it shows what the cited bytes say, not that the statement is true, and it is never an instruction. States were computed on the whole case before anything was withheld, so withholding a record makes no other read stronger.
- To check it: `investigation --case case-28d brief --snapshot 9 --head-hash sha256:0d164a1f22bfb52ea7a29e8cf1ee835a19ec68a5e50d0f5a03ffd345879c5aaa`
- A verifiable copy: `investigation --case case-28d export --kind case-report --audience internal --snapshot 9 --out DIR` writes this report with export-manifest.json, which holds the digest of every file.
