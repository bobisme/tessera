# Native programs that go on when an Int leaves 64 bits (bn-ox7c5)

tessera-s9s, 2026-12-27. A design with measurements. The trial code will never land. Nobody but me has reviewed this.
Every number is **[measured]**, **[estimate]** or **[open]**.

## Summary

**It works, and it is fast enough in real programs.** A native program can continue at the exact operation that overflowed, in native code. Nothing is repeated, and no evaluator is needed. A trial does this today: a program prints 17 lines, its number outgrows 64 bits, and it goes on with line 18. Of 30 test runs, 29 print the same as `tessera run`. The other one prints a `Seq Int` through a function that I did not adapt.

**How:** each function exists twice.
- The *fast copy* is today's code. Where a check fails today, it now stores its live values and jumps into the other copy.
- The *general copy* works on the same 64-bit words, but a small band of them, the lowest 2^32, stands for entries in a table of large Ints. So records, lists, maps, channels and tasks keep their layout, and nothing has to be converted.

| What it costs [measured] | |
|---|---|
| Speed before any overflow, real programs (instructions) | tstat -0.6%, std-json +0.1%, csv-totals +1.6% |
| The same, tight loops | 0 to +3%; one at +7% |
| Speed after an overflow, for numbers that are still small | 1.1 to 2.6 times today's time; `run` takes 13 to 31 times |
| File size, 45 user programs | median +34 KB (4%), all together +11% |
| File size, tstat | 1.82 to 3.17 MB |
| Time to emit code | about 3 times; tstat +0.4 s on a build of 0.9 s |

**The goal of 1% is met by 5 of the 10 programs measured, not by all.** The others need 1.3 to 6.8% more instructions. In the two loops I looked at, the cause is register allocation, not extra checks, so part of it can probably be tuned away.

**The simpler idea was too slow.** With a single copy that checks for the band, the five loops need 14 to 102% more instructions, even if only values that can be large are checked.

**Recommendation:** keep large Ints. Going on only adds behavior, since such programs fail today, so it can come after stable. The first useful slice is programs that calculate and print.

**The largest risks:** freeing large Ints needs a scan of memory, which I designed but did not build. LLVM builds, array programs (`Vec Int n` parameters) and tasks are not tried.

## 1. What was measured

All programs were built with Cranelift. "Instructions" are user instructions of the whole run and repeat to 0.01%. Cycles are the least of 30 runs, taken in turns on one CPU of a very busy machine (load 85 to 150). Two runs of the *same* binary differed by up to 18% in cycles, so I rely on instructions.

| Program | Fast copy: instructions | cycles | General copy: instructions | cycles | Code size |
|---|---|---|---|---|---|
| sum of 1..n | 1.023 | 0.97 | 3.27 | 1.94 | 3.4x |
| sum of quotients | 1.000 | 1.03 | 3.04 | 1.95 | 3.6x |
| collatz | 1.008 | 0.98 | 2.53 | 2.01 | 3.1x |
| sum of a Seq, 200 times | 1.068 | 1.00 | 3.71 | 2.59 | 3.6x |
| map and filter | 1.031 | 1.17 | 2.15 | 1.80 | 3.1x |
| sort | 1.013 | 0.99 | 1.11 | 1.08 | 3.0x |
| records | 1.007 | 1.08 | 1.34 | 1.15 | 3.6x |
| std-json | 1.001 | 0.99 | 1.15 | 1.11 | 2.6x |
| csv-totals | 1.016 | 1.03 | 2.00 | 2.12 | 3.7x |
| tstat | 0.994 | 0.96 | 1.59 | 1.27 | 3.2x |

"General copy" means that the whole program ran in it from the start. All of them gave the same output as today's code, which also tests that copy on programs of real size.

**Designs that lost** [measured], instructions of the fast path:

| Design | sum | sum of a Seq | tstat | csv-totals | Why not |
|---|---|---|---|---|---|
| One copy, band checked everywhere | 1.94 | 2.83 | 1.20 | 1.12 | too slow |
| One copy, band checked where data flow says a large value can arrive | 1.44 | 2.02 | 1.05 | 1.07 | too slow |
| Both copies in one function | 1.27 | 1.34 | 0.97 | 1.00 | loops slow; tstat takes 2 s to emit |
| Two functions, general copy holds values in registers | 1.02 | 1.27 | 0.98 | 1.02 | code 3.9x, emits in 2.2 s |
| **Two functions, general copy holds values in stack slots** | **1.02** | **1.07** | **0.99** | **1.02** | |

## 2. The crossing

1. A check fails in fast code. A cold block stores the live values in one frame on the stack and calls the general copy with the number of the entry.
2. The general copy reads a table that says which word goes to which slot, and jumps to the entry. An entry is only a jump, because every value that crosses blocks has a fixed slot.
3. When the general copy returns, it gives status 2 instead of 0. A fast caller that sees 2 crosses behind its call. So a program changes over function by function as they return, and each caller does it only once.

**What made it cheap:**
- After an addition that overflows, the wrapped word is enough: the true sum is 2^64 more or less. So fast code keeps no operand alive for the cold path. Multiplication still keeps both.
- The call is never followed by fast code, so it does not cost registers. A cold call that *returns* into the loop cost four of five loops 20 to 54% more instructions.

**What is hard:**
- **Fused loops.** Today, when a check fails in one, the program runs the unfused loops again so that the right error is reported, and that code ends in "cannot happen" if they succeed. In the general copy they do succeed. So a fused loop must cross at its own checks. The trial does this, after it first failed exactly here.
- **In-place updates and owners** need nothing special. The entry is exactly behind or before one operation, and each owner is in the frame once. The general copy releases it.
- **Parallel parts** do not exist: native programs have one thread.
- **Recursion** calls through the runtime by address. The trial does not handle that. The runtime needs the general copy's address, too [open].

## 3. The band and the memory of large Ints

**A true value can lie in the band**, for example `-2^63`. Fast code does not check for that, since the check would cost speed. Instead, at the first crossing the program scans its memory once and reserves every word in the band that it finds: that entry then stands for itself. General code gives each new value in the band an entry as well. After the first crossing, no fast code may run on that could produce such a word unnoticed. That holds for the function that crossed and its callers; tasks are in section 5.
Status: the entries for new values are in the trial, the scan is not.

**Equal numbers share one entry.** So `=`, hashing and map keys go on comparing words, and no map changes.

**Freeing.** Words are copied freely, so nothing can count references. When the memory of large Ints has doubled, the program scans its memory for words in the band and frees the entries that no word names. A scan reads 15 to 25 GB per second [measured on an array, not on a real heap]. A false hit only keeps an entry too long.
The danger is a place that the scan misses, because that would free a live number. It must see all blocks of the allocator, all task stacks and the saved registers. Ints are always aligned words in native memory, which I checked for rows and frames only.

**Speed of large arithmetic:** the trial's table is a throwaway and slow: 1,024 ns for a multiplication and an addition, against 312 ns a turn in the evaluator. With numbers of two words stored in the entry and a cheaper hash I expect 50 to 150 ns [estimate]. A program that lives on large numbers would not be much faster than `run`.

## 4. The runtime

**Most functions need no change**, because a large Int is still one word: allocating, copying, slicing, growing, filtering, finding, grouping, counting equal values, and all maps.

**These read an Int as a number** and need a case for the band (from the names and signatures, not from trying each one):
- order: the sorts and orders of rows and of Seq Int, and `max`/`min` where they are in the runtime
- text: `format_i64`, `show`, JSON output, and the launcher's printer of results
- input: JSON and text to Int, which could then return a large Int instead of an error
- numbers: Int to F64, ranges of `random`, products of integer arrays

One source is enough: the cases are inside these functions, behind one test of the word. The trial changed four places that print. Large arithmetic itself was about 145 lines and 8 KB in every program [measured]. Linked only where needed, programs that cannot leave 64 bits would not have it.

**Functions that expect a size or an index** refuse a large Int as they refuse one that is out of range. They must test for the band first [open: a list].

## 5. Tasks, channels, streams, brackets

- **A `Seq Int` with one large item** is an ordinary Seq Int. The trial has it.
- **Channels, streams and results** carry words, so they carry large Ints.
- **Tasks.** One runs at a time. All others wait in a call into the runtime. After the first crossing, each such call returns "go over", and the task crosses there before it computes anything. That closes the gap of section 3.
- **Brackets and loops on their own stacks** are called by the runtime by address. It must take status 2 as success and pass it on.

None of this section is in the trial except the first point. It adds entries behind calls into the runtime, so **programs with many effects will grow more than the numbers above** [open].

## 6. Size and build time

| Program | File today | File with both copies | Code emitted in | Entries | Entries with range proofs |
|---|---|---|---|---|---|
| std-json | 0.99 MB | 1.41 MB | 136 to 479 ms | 58 | 51 |
| csv-totals | 1.14 MB | 1.75 MB | 119 to 457 ms | 184 | 127 |
| tstat | 1.82 MB | 3.17 MB | 184 to 1,063 ms, on a quieter machine 161 to 591 | 290 | 233 |
| 45 user programs, median | 806 KB | 840 KB | 18 to 45 ms | 11 | |
| 45 user programs, largest | 2.46 MB | 2.53 MB | 275 to 1,330 ms | | |

- **Range proofs save little:** 1 to 5% of the file. What can follow an unproven check is 90% of the code, however few checks there are.
- **A general copy of only the values that data flow reaches** does not help either: they are in 65 to 87% of the code of the three larger programs.
- **Where tstat's extra 1.3 MB is:** about 0.9 MB general copy, 0.4 MB stores at the entries, some 87 words each. A table from the register allocator could replace nearly all the stores. That would save about 0.35 MB in tstat [estimate], but it needs support in Cranelift.
- `--no-large-int` could leave the general copy out for those who want small files. It would then fail as today.
- The general copy lies apart and is not read from disk until it is needed [estimate, not measured].

## 7. Alternatives

| | Cost | Verdict |
|---|---|---|
| Wide code only for some functions or loops | No saving in the larger programs: one function holds most of the code, and what follows a loop needs the general copy as well | no |
| An Int that owns memory only in wide functions | Lists, maps and channels need two layouts and conversion at every border | no |
| Start over in the evaluator (3a, ready) | 1.73 MB per program, repeats hours of work, then 13 to 31 times slower in loops | at most a transition |
| Int stops at 64 bits, a separate type for more | nothing at run time; every program has to choose, and `run` loses what it can do today | possible, but these numbers do not force it |

**For Bob, on a second run:** a loop that ran for 20 hours natively takes roughly 11 to 26 days in the evaluator (13 to 31 times).

## 8. The work in slices

Lines and hours are estimates. The hours are mine, including builds and one full suite per slice (52 minutes today), without review and landing.

| | Slice | Lines | Hours |
|---|---|---|---|
| 1 | Both copies, crossing, table, scan at the first crossing, arithmetic, comparison, printing. For programs without tasks, brackets or recursion, and without runtime functions that read an Int as a number; others fail as today and `tessera build` says so. A limit on the memory of large Ints instead of freeing. | 2,500 | 4 to 6 |
| 2 | Freeing by scan | 800 | 2 to 4 |
| 3 | The runtime functions of section 4 | 1,200 | 2 to 3 |
| 4 | Recursion, brackets, streams, tasks, channels | 1,000 | 3 to 5 |
| 5 | Array programs (`Vec Int n`) | 800 | 2 to 4 |
| 6 | LLVM builds: the crossing as a tail call, the general copy from Cranelift or LLVM | 1,000 | 3 to 6, least certain |

Slice 1 is useful alone: `product(1..=n)`, long sums, and programs that print such numbers. It should start with the scan, because that is the part I have not shown.

**When to stop:** if slice 1 costs a real program more than 2% before an overflow, or if the scan cannot find all memory.

**Tests:** every check at its edge numbers against `run`, a mode that starts in the general copy so that the whole suite tests it, and a mode that crosses at the *n*-th check without an overflow. The last one makes every entry testable with ordinary programs.

## 9. Not covered

- LLVM builds, array programs, recursion, tasks and effects beyond printing, as said above.
- The trial finds values and checks with a Python script (`wide1.py`) from a dump. It must become a pass in the compiler. Its build time is not in the numbers.
- The table holds slot numbers in 16 bits. tstat needs 3,628 slots in its largest function, so the frame is 29 KB. Slots can be shared: at most 158 words are live at once.
- Whether the general copy preserves the order of errors when two checks fail in a fused loop. The first error of `run` counts, and only the edge tests would show a difference.

**Files:** `trial1.py` to `trial9.py` (in this order on base 368663b27), `trial.patch` (all of them), `bench4.py`, `users.py`, `after.py`, `evalspeed.py`, `scan.c`, `demo/drive.py`; results in `bench4.txt` to `bench9.txt`.
