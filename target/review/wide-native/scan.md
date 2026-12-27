# The scan for large Ints in native programs (bn-ox7c5)

**STOPPED on 2026-12-27 by Bob's decision** (bn-2ejx2: I64 everywhere, BigInt as an ordinary type). This says how far it got. tessera-s9s; nobody else has reviewed it. Trial code only: `scan-88df48118.patch`, on main 88df48118.

## Where it stands

**The question:** can a native program find every word that may stand for a large Int?

**For the first crossing: yes in everything I tried, but the work is not finished.** A true value between -2^63 and -2^63 + 2^32 has to be found in memory once, before the same words stand for large numbers.

**For freeing: not answered.** The trial also freed entries by scan. With a scan before every new entry, no freed entry was ever used, in 32 small programs (Cranelift only). That is no proof.

## How the scan works

It reads all memory that the process can write, as `/proc/self/maps` lists it, and for true values also the read-only parts of the program's own file. `/proc/self/pagemap` lets it skip pages that were never touched. So it does not have to know any block, stack or static of the runtime.

This works because of three facts, from reading the code:
- A native program has one thread.
- An Int is always one aligned 8-byte word. Nested lists in the memory of rows are aligned on purpose (`Arena::open` and `Arena::span` in `rows_v1.rs`).
- The only altered form is the sort key (`sortable`, sign bit flipped). It exists inside one call, during which no scan can run.

## What was tested

| | Result |
|---|---|
| The scan alone, 21 cases (`tests/native_memory_words.rs`): blocks, large and grown blocks, statics, thread locals, constants, registers, stacks of tasks, sparse, huge and paged-out mappings, 3,000 mappings | all found; the last full run still failed, see below |
| 17 programs that put true values of the band into lists, maps, sets, records, trees, captures, channels, tasks, brackets and recursion, then cross (Cranelift) | same output as `tessera run` |
| The same without the heap | 22 runs wrong or stopped, as they should |
| The same without large mappings, or without constants | noticed, one program each |
| 45 user programs, 149 cases, where every result beyond 300 counts as large | 148 right; the other one asks for a list whose length was "large" |
| `--release`: LLVM's fast code crosses into Cranelift's general copy | right in all 26 small programs that built, except for the form of large numbers in JSON; 6 did not build, because of a mistake in my trial |

**Time of the first scan:** 0.06 to 0.4 ms in small programs, 8 to 10 ms with 200 MB in use, 54 to 88 ms with 2 GB. A program without such values had 9 or 10 false hits, which only reserve a word.

## Found on the way

1. Newer kernels put guard pages into readable mappings, and the page list calls them swapped. Reading them crashes. The scan now asks through `/proc/self/mem` first.
2. The kernel can join the current stack's mapping with its neighbor. Skipping "what is below the stack pointer" then skipped the stack of another task. Only `[stack]` may be cut.
3. A process that its user may run but not read cannot open `/proc/self/maps`. Then there is no scan, and such a program must stop at 64 bits.
4. A fused loop must cross at its own checks (design.md, section 2).

## Open

- **The last run of the scan's own test failed.** Leaving out a place was not noticed for "collections" and "thread local". Whether the test or the scan is wrong was not looked into.
- **Leaving out the translation of frames was not noticed.** The likely reason is that the frames lie on the stack, which the scan reads too. So that step is not shown to be needed or right.
- True values that appear *after* the crossing need the same care: JSON numbers, `random`, times, F64 to Int, bit operations. The trial handles only constants and arithmetic.
- The scan reserves 1 GB of addresses for its notes. A limit on address space, or strict overcommit, would refuse that.
- Bytes added to programs: not measured. Streams and network: not tried.

## Owned large numbers instead of a table

The rule was: parameters are borrowed, results pass ownership, old loop states are released, and only storing makes an entry. **I had not begun to check it against the compiler.** What follows is reasoning, except where it says measured.

- **(a) Present rules for owners:** not examined.
- **(b) Equal numbers:** without a shared entry, `=` has to compare digits, and hashing and map keys have to read them. Today's helpers compare and hash words, so all of them would change.
- **(c) States that are tuples or records:** not examined.
- **(d) Cost of a release test:** not estimated.
- **(e) Entries that remain after n turns:** `a × b mod p` through a helper: none. Factorial by fold: none but the result. Fibonacci with a pair: none if the fields are followed, else about n. A sum kept in a record: about n, unless the field is followed. A list of n large numbers: n, rightly.

Measured, and in favor of the rule: nearly all large numbers die at once. `product(1..=60)` made 40 entries, and 2 were in use at the last scan. A loop of 400 turns made 1,406, and 5 were in use.
