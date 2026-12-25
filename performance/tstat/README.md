# tstat against Rust

[tstat.rs](tstat.rs) does the same job as
[examples/packages/tstat](../../examples/packages/tstat) in straightforward Rust
with only the standard library. It reads the file in the same 64 KiB chunks,
checks the same CSV rules and limits, and prints the same tables. It is the
baseline for `bn-2c08`.

```sh
rustc --edition 2024 -O performance/tstat/tstat.rs -o /tmp/tstat-rust
tessera build examples/packages/tstat -o /tmp/tstat-native --native-effects \
  --backend llvm --runtime-dir DIR --runtime-requirement FILE
python3 performance/tstat/run.py --rust /tmp/tstat-rust \
  --tessera llvm=/tmp/tstat-native
```

`run.py` generates four kinds of file, runs on one core and stops if the tables
differ.

## Latest results

2026-12-25, commit 91379428, Threadripper 9970X, summary command, 400,000 rows.
User cycles per row, the least of 25 interleaved runs. The machine was very busy
(load about 250), so treat differences below about 10% as noise. Instructions
per row hardly depend on the load.

| File | Rust | LLVM | Times Rust | Cranelift | Times Rust |
|---|---|---|---|---|---|
| plain: 50 groups | 383 | 493 | 1.3 | 690 | 1.8 |
| quoted: doubled quotes and a comma in the group | 496 | 709 | 1.4 | 1,099 | 2.2 |
| simple: quotes around every field | 455 | 592 | 1.3 | 868 | 1.9 |
| comma: one quoted field with a comma | 433 | 579 | 1.3 | 930 | 2.1 |
| wide: ten more columns | 1,032 | 1,043 | 1.0 | 1,881 | 1.8 |
| groups: nearly every row its own | 2,243 | 2,714 | 1.2 | 2,824 | 1.3 |

| Instructions per row | Rust | LLVM | Cranelift |
|---|---|---|---|
| plain | 1,552 | 1,962 | 2,592 |
| quoted | 1,934 | 2,855 | 4,000 |
| simple | 1,787 | 2,301 | 3,216 |
| comma | 1,864 | 2,403 | 3,266 |
| wide | 4,069 | 4,199 | 6,266 |
| groups | 3,598 | 6,752 | 7,585 |

Replace these tables when `tstat` or native builds get faster or slower. The
comments of `bn-1gsm` say what each change did.

## History

These tables are for Cranelift only. The load on the machine differed, so compare
within a table, not between them.

2026-12-22, commit 8eaa3b6f, Threadripper 9970X, summary command. Median CPU
time of 11 runs, or 5 for `groups`. Other jobs were running, so treat
differences below about 10% as noise.

| File | Rows | Rust | Cranelift | Times Rust | Memory, Rust and Cranelift |
|---|---|---|---|---|---|
| plain: 50 groups | 400,000 | 0.044 s | 0.43 s | 9.8 | 5 MB, 40 MB |
| quoted: quotes and a comma in the group | 400,000 | 0.057 s | 1.29 s | 23 | 5 MB, 45 MB |
| wide: ten more columns | 400,000 | 0.114 s | 0.52 s | 4.6 | 5 MB, 40 MB |
| groups: nearly every row its own | 20,000 | 0.015 s | 1.06 s | 69 | 5 MB, 15 MB |

The `groups` row was slow because building the report copied it for every line.
Appending in place (`bn-3h38`) fixed that. In a later run on a quieter machine,
20,000 rows took 0.010 s in Rust and 0.040 s in Cranelift (4.0 times), and
200,000 rows took 0.16 s and 0.54 s (3.4 times), down from 17 s.

Reading and writing record fields without a runtime call (`bn-1gsm`), same day,
400,000 rows or 200,000 for `groups`:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 0.025 s | 0.218 s | 0.178 s | 7.0 |
| quoted | 0.030 s | 0.691 s | 0.655 s | 22 |
| wide | 0.064 s | 0.287 s | 0.242 s | 3.8 |
| groups | 0.078 s | 0.258 s | 0.223 s | 2.9 |

Writing an appended item in place, comparing the lengths of texts first and
splitting a quoted row in one pass (`bn-1gsm`), same day, 400,000 rows of every
file, on a machine busy enough to slow all three programs:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 0.043 s | 0.331 s | 0.262 s | 6.0 |
| quoted | 0.056 s | 1.007 s | 0.398 s | 7.2 |
| wide | 0.085 s | 0.288 s | 0.256 s | 3.0 |
| groups | 0.181 s | 0.486 s | 0.450 s | 2.5 |

Passing a borrowed text through a conditional instead of a copy, and working out
the layout of a row once per copy (`bn-1gsm`), same day, 400,000 rows, on a
quieter machine:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 0.026 s | 0.140 s | 0.105 s | 4.0 |
| quoted | 0.032 s | 0.223 s | 0.187 s | 5.9 |
| wide | 0.065 s | 0.198 s | 0.154 s | 2.4 |
| groups | 0.162 s | 0.366 s | 0.354 s | 2.2 |

Counting the quotes of a CSV row once, copying flat rows inside other rows the
same way, and reading ASCII characters directly (`bn-1gsm`), same day, 400,000
rows. "Before" is the table above, from a separate run:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 0.025 s | 0.105 s | 0.094 s | 3.7 |
| quoted | 0.031 s | 0.187 s | 0.169 s | 5.4 |
| wide | 0.063 s | 0.154 s | 0.138 s | 2.2 |
| groups | 0.178 s | 0.354 s | 0.362 s | 2.0 |

Stack slots shared by values that are never live together (a patched
`regalloc2`, see `third_party/README.md`), valid decimals read in one pass, and
short texts copied without a library call (`bn-1gsm`), same day, 400,000 rows.
Both builds took part in the same rounds, 15 of them, with other jobs on the
machine:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 0.026 s | 0.117 s | 0.071 s | 2.8 |
| quoted | 0.032 s | 0.168 s | 0.138 s | 4.4 |
| wide | 0.063 s | 0.139 s | 0.110 s | 1.7 |
| groups | 0.218 s | 0.472 s | 0.441 s | 2.0 |

A small text arena in the allocation of its rows, and `split` with one copy of
the line (`bn-1gsm`), same day, 400,000 rows. The machine was too busy for
stable times, so these are user cycles per row, the least of 40 interleaved
runs:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 311 | 851 | 775 | 2.5 |
| quoted | 385 | 1,671 | 1,663 | 4.3 |
| wide | 1,274 | 2,184 | 1,589 | 1.2 |

Quoted rows split on commas once and joined by offset, separators of up to eight
bytes found a word at a time, and single bytes read without a call (`bn-1gsm`),
same day, 400,000 rows. Again user cycles per row, the least of 40 interleaved
runs. `simple` has quotes around every field, and `comma` has one quoted field
with a comma in it:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 310 | 757 | 754 | 2.4 |
| quoted | 382 | 1,652 | 1,480 | 3.9 |
| simple | 351 | 1,722 | 1,208 | 3.4 |
| comma | 358 | 1,443 | 1,202 | 3.4 |
| wide | 952 | 1,162 | 1,155 | 1.2 |
| groups | 1,105 | 2,372 | 2,383 | 2.2 |

These are from before the change was merged with native JSON. The merged build
(`3ce72b82`) runs the same number of instructions but takes about 300 more
cycles per row: plain 1,066 (3.4 times Rust), quoted 1,913 (4.9), simple 1,519
(4.4) and comma 1,508 (4.2). The processor restarts about six times per row
where a loop copies its state between stack slots. Whether that happens varies
from build to build.

Scalar block parameters that only repeat another value removed (`bn-1afpn`). Ten
versions of `tstat` with small source changes, such as another field order, show
how much depends on the layout of one build. Least user cycles per row of 9 runs,
and pipeline restarts per row, on a busy machine:

| File | Cycles before, mean of 10 | After | Versions with over 1 restart before | After |
|---|---|---|---|---|
| plain | 1,040 | 911 | 5 | 0 |
| quoted | 2,282 | 2,180 | 6 | 2 |

The rest were in copies of owned buffers. An owner that one arm of a conditional
takes is now released by the other arms instead of being passed on. The same ten
versions, in a later and quieter run:

| File | Cycles before, mean of 10 | After | Versions with over 1 restart before | After |
|---|---|---|---|---|
| plain | 792 | 795 | 0 | 0 |
| quoted | 1,727 | 1,644 | 2 | 0 |

Grouping with an index that grows with the number of groups, and sorting texts by
eight bytes after their shared prefix (`bn-1gsm`). User cycles per row, the least
of 15 interleaved runs:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 313 | 728 | 714 | 2.3 |
| groups | 1,095 | 2,443 | 2,107 | 1.9 |

Numbers sorted in place, texts copied with their whole block when little of it is
left out, and a map that only renames fields skipped (`bn-1gsm`). User cycles per
row, the least of 15 interleaved runs on a busy machine:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 311 | 779 | 604 | 1.9 |
| quoted | 383 | 1,600 | 1,461 | 3.8 |
| groups | 1,179 | 2,176 | 2,126 | 1.8 |

Instructions per row fell from 3,860 to 3,336, 7,913 to 7,354 and 9,317 to 8,470.

Rows whose fields are all in quotes split once instead of appending each field to
a list, and appending to a list with room does less (`bn-1gsm`). User cycles per
row, the least of 15 interleaved runs on a busy machine:

| File | Rust | Cranelift before | Cranelift after | Times Rust |
|---|---|---|---|---|
| plain | 331 | 691 | 635 | 1.9 |
| quoted | 383 | 1,544 | 1,391 | 3.6 |
| simple | 362 | 1,152 | 689 | 1.9 |
| comma | 362 | 1,119 | 1,036 | 2.9 |

## Known differences

Two messages differ on purpose: the Rust version has the operating system's text
for a file it cannot open, and its own text for a statistic that overflows. It
also describes a file that ends inside a character as invalid UTF-8, or reports
that before another error in the same row. In 4,032 generated and hand-written
cases, 9 differed, all in one of these ways, and no table did.

The Rust version is not tuned. It searches for newlines byte by byte and uses the
standard hash map.
