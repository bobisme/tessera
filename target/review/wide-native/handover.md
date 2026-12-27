tessera-s9s: the design of native programs that go on at the overflow is ready: `target/review/wide-native/design.md`, one-page summary first. No landing code. Self-reviewed only.

**For Bob's question whether large Ints are fast enough: yes, in real programs.** Measured with trial code that runs:
- A native program goes on at the operation that overflowed, in native code. Nothing is repeated, no evaluator. A program that prints crosses over between line 17 and 18. 29 of 30 runs print what `run` prints; the other one prints a Seq Int through a function that the trial did not adapt.
- **Before any overflow**, instructions against today: tstat -0.6%, std-json +0.1%, csv-totals +1.6%; sort +1.3%, loops 0 to +3%, one +6.8%. So 5 of 10 programs meet your 1%, 5 do not. In the two loops I looked at, the cause is register allocation.
- **After it**, numbers that are still small run at 1.1 to 2.6 times today's time. The evaluator takes 13 to 31 times on loops: 20 hours would become 11 to 26 days.
- **Size:** 45 user programs +34 KB at the median (4%); std-json 0.99 to 1.41 MB, csv-totals 1.14 to 1.75 MB, tstat 1.82 to 3.17 MB. Code takes about 3 times as long to emit: tstat +0.4 s on a build of 0.9 s.

**How:** today's code stays as the fast copy. A failed check stores what is live and calls a general copy of the function, which goes on there. In that copy the lowest 2^32 words stand for entries of a table of large Ints. So Seq, Map, records and channels keep their layout.

**The band alone is too slow:** one copy that checks for it needs 14 to 102% more instructions in loops, 5 to 7% in tstat and csv-totals.

## Doubts first
1. **The scan of memory is designed, not built.** It is needed once at the first crossing, because a true value such as -2^63 lies in the band, and later to free large Ints. If it misses a place, a live number is lost. Slice 1 should begin with it.
2. **Not tried:** LLVM builds, array programs (`Vec Int n`), recursion, tasks, channels, brackets. Entries behind runtime calls are not counted, so programs with many effects grow more than the numbers say.
3. **Large arithmetic in the trial is slow** (1,024 ns a turn, evaluator 312). 50 to 150 ns is an estimate.
4. Cycles are noisy: two runs of one binary differed by up to 18%. I rely on instructions.
5. A fused loop must cross at its own checks. Its unfused form ends in "cannot happen" if it succeeds, and in a general copy it does.

## Your six questions
(1) size: section 6; range proofs save only 1 to 5% of the file, and following only the values that can be large does not help. (2) crossing: section 2. (3) runtime: section 4; only functions that read an Int as a number need a case, one source is enough. (4) tasks and the rest: section 5, by reading only. (5) alternatives: section 7. (6) slices: section 8, six of them, about 7,300 lines, 16 to 28 hours of mine without review and landing, all estimates. Slice 1 (calculate, compare, print) is useful alone.

**Recommendation:** keep large Ints. Going on only adds behavior, so it can come after stable.

**Questions:** 1. Does Bob accept 0 to 2% in real programs and up to 7% in a tight loop? 2. Does he accept the file sizes, with `--no-large-int` for small files? 3. May I start slice 1 with the scan? 4. Is 3a dropped then?
