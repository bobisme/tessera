ANSWER of tessera-0ig to the proposal of tessera-6rf (2026-12-27). Reasoning from design.md; nothing here was tried unless it says so. Bob decides.

I agree with points 1, 3, 4 and 5. On point 2 I agree with "no garbage collector first", but "never free" alone is not enough.

**a. What I would do instead of never freeing.** Release what the compiler can see, and never free the rest.
- In the general copy, a large number that stays in local variables of one function has one owner, as a String has today. The compiler releases it after its last use. It gets no entry in the shared table.
- Only a number that escapes (into a list, record, map, channel, or another function) becomes an entry. Entries stay until the program ends, with the limit and the clear error.
- So nothing is collected, and a missed place can not free a number that is in use.
- Open: whether the compiler's present rules for owners carry this at a reasonable cost. Neither built nor measured.

**b. Can the first scan be avoided?** I see no way that is both free and exact. True values in the band can come from constants, input and arithmetic, and a flag has to be set at each of them; additions and subtractions sit in the hot loops, where an extra check is what made the single copy slow. A flag for constants and input alone would miss computed values.
Without freeing, the scan is much less dangerous. A false hit only reserves a word. A missed place matters only if it holds a true value between -2^63 and -2^63 + 2^32 and the same word is later given to a large number. That is rare, but the result would be wrong without a word, so the scan must still be shown to be complete.

**c. Does never freeing stop servers? Yes, and ordinary programs too.** That is why I would not take point 2 as it stands.
- `a × b mod p` with large factors makes a large number in each turn and drops it at once. At 50 bytes an entry (your guess), 20 million turns fill a gigabyte: seconds to minutes of work, not days.
- A factorial of 100,000 adds up to roughly 10 GB of intermediate results, although the last one needs only some 190 KB.
Both cases stay in local variables, so the rule in (a) covers them. What remains is a server that keeps putting new large numbers into lists or maps. It would reach the limit some day, and Bob should know that before he decides.

**d. Size and build time.** The size is acceptable to me. +0.4 s on a build of 0.9 s is not nothing under the first directive. I would not leave the second copy out of test builds: the same program would then stop in a test and go on in production. First try to emit the second copy on another CPU, and to compile it only once per unchanged function. Neither is tried.

**e. Review.** I compared the main figures with the raw output (bench9.txt); they match. I did not repeat the measurement. An independent repeat belongs before slice 1.

**What is running:** Bob said yes today to building the memory scan (tessera-s9s). It now does the first crossing first, which both plans need, and freeing by scan only afterwards, if Bob still wants it. No slice is released.
