# Packaged UTF-8 builds pass the nine-program latency target

**Final.** Case `case-1u7`, closed 2026-12-21. Answer `concl-2do`, validated by a self-review in the same session (`rev-25v`).

All nine original programs built and produced their expected output
with both emitters, including Unicode scalar counting. Cranelift stayed
below 50 ms in two full runs. This resolves the specific build failures
in the [earlier grid](bn-zml4-grid.md) on this revision. Keep the overall
rollout on hold pending conformance and execution measurements.

Cranelift wall time through publication, ms (`obs-rle`, `obs-1bh`):

| Source | Median | p95 | Repeat median | Repeat p95 |
|---|---:|---:|---:|---:|
| Sum | 22.37 | 23.74 | 22.66 | 26.99 |
| Squares | 23.46 | 37.17 | 22.59 | 23.48 |
| Energy | 22.50 | 23.83 | 23.10 | 26.27 |
| Filter | 22.94 | 25.72 | 22.24 | 38.48 |
| Fused expression | 23.55 | 33.40 | 24.24 | 39.15 |
| Dot | 22.54 | 33.73 | 23.66 | 24.64 |
| Matrix product | 23.02 | 30.59 | 23.21 | 31.09 |
| Branch | 22.91 | 26.12 | 22.84 | 26.95 |
| Text | 23.35 | 32.38 | 22.63 | 23.58 |

Cranelift peak measured RSS was 20,624 KiB then 20,444 KiB. LLVM
reached 88,112 KiB and had build medians of 59.74–84.12 ms across
the runs. Executables grew: the Cranelift branch binary went from
530,200 to 656,832 bytes since the array-only grid. Several components
changed, so this comparison cannot isolate the cost of text alone.

## Reproduction and limits

Use `7dded42d` with the scratch reuse changes in this commit. Reuse
and fusion were both disabled. Follow the [earlier grid commands](bn-zml4-grid.md#reproduction)
twice on the same CPU 6 host with the updated distribution. The
[harness](../../performance/native-ir/research/release_grid.py) checks
the original seed 7463 input for each fixture after every build.
`grid-text.jsonl` and `grid-text-repeat.jsonl` beside the harness retain
all samples, including separate first invocations. Nearest-rank p95 is
the largest of eleven measured samples per cell.

Unchanged source, warm filesystem possible. No execution-speed claim.
Terra reproduced both summaries from the archived rows.
No independent rerun. Eleven measured builds per cell cannot establish long-term tail reliability.
