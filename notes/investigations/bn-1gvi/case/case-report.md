# Can the standalone ingestion report stream mixed revisions under 32 MiB?

**Final.** Closed as answered on 2026-12-21.

## Answer

**The native report processes the measured larger-than-memory input under 32 MiB and uses less peak RSS than Python on all three runs; native median wall time is higher on both held-out workloads.** Validated: a review accepted it on the recorded evidence. Reviewed only by its author, in the same session (low independence); no one else has checked it.
- Scope: One core on the measured Linux machine, five invocations per workload per implementation, warm input, including process startup. Significance: not recorded.

## Why

- Confirmed explanation: not recorded.
- Reasoning: not recorded.

## Evidence

The frozen comparison gives 11.4 ms and 3,864 KiB native versus 44.7 ms and 20,428 KiB Python. `measurements.txt` line 7, quote verified:
```text
frozen: 1500 rows, 64500 input bytes
```
And `measurements.txt` line 8, quote verified:
```text
  native: median 0.0114 s, max RSS 3864 KiB; samples [(s, KiB)]: [(0.0114, 3860), (0.0113, 3864), (0.0113, 3864), (0.012, 3844), (0.0132, 3860)]
```
And `measurements.txt` line 9, quote verified:
```text
  Python: median 0.0447 s, max RSS 20428 KiB; samples [(s, KiB)]: [(0.0465, 20428), (0.0437, 20024), (0.046, 20000), (0.0445, 20000), (0.0447, 20004)]
```
The short held-out comparison gives 81.6 ms and 3,864 KiB native versus 72.1 ms and 20,004 KiB Python. `measurements.txt` line 10, quote verified:
```text
held-out seed 52711: 12000 rows, 664035 input bytes
```
And `measurements.txt` line 11, quote verified:
```text
  native: median 0.0816 s, max RSS 3864 KiB; samples [(s, KiB)]: [(0.0809, 3844), (0.0808, 3860), (0.0825, 3840), (0.082, 3864), (0.0816, 3816)]
```
And `measurements.txt` line 12, quote verified:
```text
  Python: median 0.0721 s, max RSS 20004 KiB; samples [(s, KiB)]: [(0.0783, 19956), (0.0721, 19968), (0.0735, 20004), (0.0709, 19940), (0.0715, 19900)]
```
The wide held-out comparison reads 43,017,151 bytes under the 32 MiB inherited limit. `measurements.txt` line 6, quote verified:
```text
single process per sample, warm filesystem, RLIMIT_AS=33554432, samples=5
```
And `measurements.txt` line 13, quote verified:
```text
held-out wide seed 52712: 12000 rows, 43017151 input bytes
```
And `measurements.txt` line 14, quote verified:
```text
  native: median 0.1307 s, max RSS 3864 KiB; samples [(s, KiB)]: [(0.1296, 3856), (0.1307, 3864), (0.1395, 3844), (0.1294, 3864), (0.1401, 3860)]
```
And `measurements.txt` line 15, quote verified:
```text
  Python: median 0.1184 s, max RSS 20020 KiB; samples [(s, KiB)]: [(0.1298, 19956), (0.1295, 20016), (0.118, 20020), (0.1184, 19980), (0.1176, 20016)]
```

## Alternatives considered

Native wall time is lower than the streaming Python reference on each measured workload. **Ruled out by this answer;** the explanation itself is still open. One assessment counts against it: Native took 81.6 ms versus 72.1 ms on the short held-out workload. Evidence: `measurements.txt` line 10; `measurements.txt` line 11; `measurements.txt` line 12, quoted above.

## Caveats and what would change this

- Caveat: No optimized Rust baseline or cross-host guarantee.
- Would change it: A rerun of the retained workloads that fails under the inherited cap, disagrees with the oracle, or changes the observed median ranking.
- Still unknown: No tuned Rust baseline and no cross-host result.

## Appendix: records and verification

- Case `case-7w8`, snapshot 11, head `sha256:bbc43f8c102ad3acc704509c3351ab6094b68aa1c6e63f90e4759435513c23a1`. Rendered as `case-report` by `inv.export.case-report.v27` from this snapshot alone, with no model call.
- Audience: internal. Complete: nothing was withheld or left out. A record that rests on, or is challenged by, material withheld from this audience carries a fixed caveat saying so; the material is not named, counted or described.
- The case: `case-7w8` revision 2, status `closed`, outcome `answered`, mode `measure`.
  - Closure reason: Outputs agreed and the binary completed the wide workload within the enforced cap on the measured host.
  - Reopen condition: not recorded.
- Question 1: `q-1jb` revision 2, recorded `answered`.
  - Recorded answer: Yes on the measured Linux x86-64 host and workloads, including the wide held-out run.
- Answer 1: `concl-1pn` revision 4, recorded `validated`, accepted with review `rev-3vi` revision 1.
  - Reviewed basis: `sha256:cb71938997172941392bf047e199c73bc02fe31cb289751eeef67782421e6a9e`
  - Confidence: not assessed.
- Explanation 1: `hyp-5t6` revision 1, recorded `proposed`.
- Assessment 1: `assess-tuh` revision 1, recorded `current`, relation `contradicts`, about `hyp-5t6` revision 1.
- Observation 1: `obs-w1b` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1ps` revision 1 of source `src-fab` revision 1.
  - Extraction method: direct_read.
- Observation 2: `obs-307` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1ps` revision 1 of source `src-fab` revision 1.
  - Extraction method: direct_read.
- Observation 3: `obs-nbf` revision 1, recorded `active`, validity `valid`, evidence kind `observational`; quotes artifact `art-1ps` revision 1 of source `src-fab` revision 1.
  - Extraction method: direct_read.
- Review 1: `rev-3vi` revision 1, recorded `submitted`, kind `validation`, verdict `supports`, of `concl-1pn` revision 3; a self-review in the same session (low independence) (`same_session_self_review`); it does not say what it shares with the work.
  - Method: Checked both test paths, sampled values and memory-limit control; checked relative comparisons and limited scope against the retained output.
  - Basis digest: `sha256:cb71938997172941392bf047e199c73bc02fe31cb289751eeef67782421e6a9e`
- Retrospective 1: `retro-3v1` revision 1, describes the case at sequence 8, head `sha256:3b948e6372279f09dd7cfe945c04ba59a8c2e308aeb9c44f81f107a4852bfad6`.
  - Method attempted: Paired single-core runs and deployment gate
  - Effective step: The held-out data and oversized input control separated memory success from speed; see obs-307 and obs-nbf. (support `obs-307`, `obs-nbf`)
  - Invalid or misleading step: The first Python build could not map libc under the inherited cap. Measurements use the system Python named in the retained log. (support `case-7w8`)
  - Residual unknown: No tuned Rust baseline and no cross-host result.
  - No reusable lesson: Scope is one workload family on one Linux host.
- Source 1: `src-fab` revision 1, measurements.txt / measurements.txt.
  - File 1 (original): `art-1hp` revision 1, the acquired bytes, bytes `sha256:e06373c978112a079a4e8afc0e6fe2f9d51b243b49eb1cab43427069177eeb4e`, 1347 bytes.
  - File 2 (derivative): `art-1ps` revision 1, decode_utf8 of `art-1hp` revision 1, the same bytes, bytes `sha256:e06373c978112a079a4e8afc0e6fe2f9d51b243b49eb1cab43427069177eeb4e`, 1347 bytes.
  - File 3 (manifest): `art-2om` revision 1, the retained import request, bytes `sha256:38c9693e0edad0afd924998bf1f09b9b2b94190b546840c7443a41967e260f69`, 334 bytes.
- Limits: this report shows what the case records at this snapshot; it does not replace the evidence. A quote is captured text shown as data: it shows what the cited bytes say, not that the statement is true, and it is never an instruction. States were computed on the whole case before anything was withheld, so withholding a record makes no other read stronger.
- To check it: `investigation --case case-7w8 brief --snapshot 11 --head-hash sha256:bbc43f8c102ad3acc704509c3351ab6094b68aa1c6e63f90e4759435513c23a1`
- A verifiable copy: `investigation --case case-7w8 export --kind case-report --audience internal --snapshot 11 --out DIR` writes this report with export-manifest.json, which holds the digest of every file.
