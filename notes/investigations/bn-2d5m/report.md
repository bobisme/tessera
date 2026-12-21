# Direct string output for indexed Unicode scalars

**Final.** Case `case-31u`. Reviewed only by its author, in the same session (low independence); no one else has checked it.

For 16,384 selected characters, building the string directly saved 3,407,888
requested bytes in all six dense workloads. The savings were identical
when measured from the first interpreter step. The best Rust baseline
remained faster (`concl-12z`).

| Pattern | Buffered ms | Direct ms | Buffered → direct bytes after admission |
|---|---:|---:|---:|
| ASCII ascending | 1.623 | 1.298 | 3,588,258 → 180,370 |
| ASCII repeated | 1.871 | 1.452 | 3,588,258 → 180,370 |
| ASCII random | 1.579 | 1.271 | 3,588,258 → 180,370 |
| Mixed ascending | 2.096 | 1.775 | 3,932,322 → 524,434 |
| Mixed repeated | 2.244 | 1.906 | 4,178,082 → 770,194 |
| Mixed random | 2.516 | 2.254 | 3,940,855 → 532,967 |

The reductions after admission were 95% for ASCII (`obs-3fc`) and
82–87% for mixed text (`obs-3lw`). Full-call savings were 32–34%.
Three-position and tiny controls saved 637–1,680 bytes; timing differences
were small (`obs-19t`). [All measurements](results.tsv).

## Reproduce

```sh
cargo run --release --example rune_benchmark --config 'target.x86_64-unknown-linux-gnu.runner=["taskset","-c","7"]'
```

The [benchmark](../../../examples/rune_benchmark.rs) ran on CPU 7 of a
Threadripper 9970X. It checks identical output across six paths, rotating
their order over twelve batches. Times are medians including JSON decoding
and formatting. Both compared paths use the [same indexing strategy](../bn-16ao/report.md);
`materialize_gathered_runes()` disables only direct output. Separate untimed
passes count allocation requests for the full call and from the first
`before_step` hook. The difference includes decoding, conversion, and
interpreter setup. It does not isolate parsing time.

## Limits

Single machine, no confidence intervals. Requested bytes are cumulative
and include formatting. Inputs are synthetic. The CPU interpreter only
fuses an ordered gather with an immediate, sole `fromRunes` consumer
in the same evaluation region. Sharing the runes, inspection, strict
verification or metering preserves the source sequence. The rewrite has
differential tests and no Lean certificate. Native code is unchanged.
