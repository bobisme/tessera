# Spike 44: three agents, nine first submissions

All nine submissions passed all 128 hidden inputs per task. Ordinary pipelines required the fewest output tokens. The contracts also earned three Lean certifications, but had the slowest execution on all three workloads. No arm demonstrated a correctness advantage.

| Arm | Agent seconds | Input tokens | Cached reads | Output tokens | Source bytes | Task 1 / 2 / 3 (µs) |
|---|---:|---:|---:|---:|---:|---|
| Rust | 32.06 | 16,804 | 95,535 | 657 | 1,306 | 3.37 / 46.42 / 2.08 |
| Pipeline | 17.16 | 27,779 | 101,793 | 221 | 176 | 11.53 / 66.84 / 31.99 |
| Synthesis | 19.36 | 25,528 | 104,131 | 286 | 428 | 16.93 / 275.09 / 76.23 |

Time spans first to last session event, excluding judging. Token columns sum reported input, cache reads and output across calls. The Tessera agents read more context; shorter answers did not mean fewer total tokens. [Certification and synthesis](certification.tsv) added 3.358 s on first attempts and 0.202 s on repeats with one shared cache. Only the first task started with a new cache. These timings include CLI startup and do not isolate proof checking. The ordinary programs and Rust had only bounded tests.

The [tasks](tasks.md) were frozen at `a2ed548`, and all submissions and the judge at `a905677` before the [draw](seed.txt). Three parallel fresh general agents each saw one arm and could read the guide. The problems resemble guide examples. This is a one-shot pilot; a single agent per arm cannot establish a typical productivity gain. The [judge](judge.rs) compares pre-parsed Tessera graphs, including input copying and normal contract enforcement, with compiled Rust taking a borrowed slice. All format the same output. The [scores](scores.tsv) are medians of 11 batches of 25 calls on CPU 8. The timed input was also checked.

Corrections: the linker needed Cargo's per-crate output directories. The [first comparison](before-format-fix.tsv) expected bare vectors while Tessera printed a named result. We formatted Rust and oracle answers identically to Tessera and repeated judging with the original seed, submissions and certified sources.

To replay, build `cargo build --release --locked` in a separate checkout of `6ecc5d5`, then run from this directory:

```sh
mise x lean@4.36.0 -- python3 run.py /path/to/checkout/target/release /new/output 5405915119343327860
```
