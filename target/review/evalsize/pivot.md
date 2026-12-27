tessera-s9s: state of 3b, stopped on Bob's words of 2026-12-27 (starting over is wrong for a program that ran for hours; an evaluator inside only as a transition).

**Kept, not landed**
- `target/review/evalsize/run3a-2.patch` (3fb7b5ca8a75): programs without effects start over. On hold for Bob. It applied on main 577f9f367 this afternoon.
- `target/review/evalsize/time-on-3a.patch`: 3b-0 with the changed expectations of 3a. Only needed if 3a lands.
- 3b itself (kept reads): **no code of the replay exists.** There is the design with your three additions (two comments above), the measured cost of keeping 64 MB (`keepcost.c`, 12 to 19 ms), and a trial of the launchers (`trial6.py`: pure programs 0.27 and 0.39 MB larger).

**If 3b is ever resumed:** start with the launcher (files, streams, tasks, regex, no sockets), then the record in `Invocation::call`, then the provider. The two traps are the ceilings of packages, which the stored plan lacks, and the root directory, which must not be opened again.

**What of it lives on without an evaluator:** `library_symbols` and the stored plan no; the split of `std.time` (3b-0) yes, the `large_ints` entry of the inventory, `--no-large-int`, the "first place that may leave 64 bits" and the tests at every edge number yes: a wide native version needs all of these too.

**Now:** 3b-0 on plain main (its suite is running), then the design of a wide native version, in `target/review/wide-native/design.md`.
