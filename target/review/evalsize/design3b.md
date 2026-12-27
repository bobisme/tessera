tessera-s9s: design of 3b (kept reads). I build nothing of the replay before you have read it. [read] is from the code, [ran] is measured, [plan] is neither.

**The rule.** The program may start over as long as nothing has left it. One flag, `open`, starts true and only ever becomes false. It becomes false before a request that leaves the program is even tried, and then all kept answers are freed.

## 1. What is kept, and a request that differs
All host calls of native code pass one function, `Invocation::call` [read]. While `open`, it appends an entry for each kept request: the operation, its arguments (path, limit, name, chunk size) and the answer, errors included. The second run gets an `EffectProvider` of its own [plan]:
- **While entries are left**, it takes the next one, compares operation and arguments, and gives the kept answer. It has no way to reach the host in this phase.
- **After the last entry** it passes on to the evaluator's own `StreamProvider`, the one that `tessera run` uses, with the grants of the launch, the clock's origin and the files that are still open.
- **If a request differs**, or the program ends while entries are left, the provider is closed for good: this and every later request fails, also one from a bracket's release. The result is thrown away, and the program ends with today's limit error of the first run. This should never happen; a test plants it.

## 2. What leaves the program
| Request | | When |
|---|---|---|
| print, printOrFail, printError | ends it | before the call, also if it is refused or fails |
| writeText, rename, replaceFileAtomic | ends it | before the file is opened |
| every socket operation, resolve | ends it | before the call |
| wait of the scheduler for the clock or a socket; a comparison with a deadline | ends it | before the wait: which task goes on depends on real time |
| sleep, sleepUntil outside tasks | kept as "done" | the second run does not wait again |
| readText, readBytes, stdin (whole), withFile, readUpTo, chunks of a stream | kept | after the answer |
| arguments, environment | kept without a copy, they cannot change | |
| wallNow, monotonicNow, systemSeed | kept, the value | |
| spawn, join, channels, yield | nothing to keep | run and native promise the same order [read] |
A file is never open for writing between two calls [read]. A task never "waits for another party" in any other way than the two waits in the table.

## 3. Limit failures inside tasks and brackets
- **Where.** A failed body comes back at one place, `call_with`, and the entry at one other, `Invocation::fail`. Both are before anything is cancelled or released [read]. If the failure is the limit and `open` is true, the second run starts right there, on a new stack, and the process ends with its outcome. Control never returns to the first run.
- **So the first run releases nothing**: no cancellation, no bracket release, no error path. The second run does all of it, once. A release that wrote before the limit has closed `open`, so then there is no second run.
- **Files** open for reading stay open; the second run continues with them after their last kept chunk.
- **Memory** of a failed task is not freed, so for these programs the peak is both runs together. If the entry itself fails, its values are freed first.
- **Signals.** If one has arrived already, there is no second run. During the change they are blocked for the process, so none is lost; then the evaluator installs its own handling, as `run` does.

## 4. 64 MB
Entries count with their size and 64 bytes each. When the sum would pass 64 MB, `open` becomes false, everything is freed, and nothing is copied any more. Measured on a stand-in in C that reads and counts lines, 15 rounds in turn [ran]:
| Stream | without | keeping |
|---|---|---|
| 60 MB, chunks of 64 KB | 8.5 ms, 14 MB | +11.8 ms, 59 MB |
| 1,000 MB, chunks of 64 KB | 142 ms, 15 MB | +15 ms, 66 MB |
| 1,000 MB, chunks of 4 KB | 189 ms, 15 MB | +19 ms, 66 MB |
So a fixed cost of 12 to 19 ms and about 50 MB at most, however long the stream is. Only programs that contain the evaluator pay it.

## 5. std.time alone: 3b-0
Yes, no provider is needed. The ordinary lowering has all of its arithmetic already [read]; only `needs_provider` asks for "any host operation". With a change of 5 lines, 12 programs agree with `run`, and `addDuration` alone takes 476 KB, where a program with a clock takes 753 KB [ran]. On main it still stops at 64 bits; together with 3a it starts over. `formatTimestamp` keeps the provider. Own patch on main, independent of 3a. It comes first.

## 6. Launchers
The same program, `product(1..=n)`, in trial launchers [ran]:
| Launcher | program | image in `tessera` |
|---|---|---|
| 3a, plain | 2.23 MB | 3.9 MB |
| with files, streams, tasks | 2.50 MB | 4.3 MB |
| with everything | 2.62 MB | 6.5 MB |
One launcher for all would make each pure program 0.39 MB larger. **I propose two:** that of 3a, and one with files, streams, tasks and `std.regex` but without sockets. That costs `tessera` between 4.3 and 6.5 MB more; I expect about 5.5 [plan].

**Programs with sockets** then have no second run and say so by name. Those that compute before their first socket operation would profit, but the evaluator would need its own network code and grants. I would do that only if you want it.

## Proof [plan]
- **Counting:** a preloaded library logs every `write`, `rename`, `open` for writing, `ftruncate` and `connect` of the process, over both runs. For each program the log must equal that of `tessera run`: nothing twice, nothing missing.
- **At every point:** programs with k reads, then the limit, then m writes, and with the limit after a write, inside tasks, bodies and releases of brackets, `withFile` and streams. After a write, today's error, and the log ends there.
- **Changing input:** the file is replaced between the runs. The result must be that of the old content.
- Random programs with effects against `run`, if tessera-rev1 agrees with that part of the generator; else my own small one.
- A signal at each stage; the 64 MB mark, one byte below and above; planted faults, among them a request that differs, a write that does not close, and a late close.

## Questions
1. Two launchers, and none with sockets: agreed?
2. A comparison with a deadline ends it even if nothing waits. That is stricter than Bob's words ("wait on another party"), because the order of tasks would depend on the clock. Agreed?
3. The peak of both runs together, for a limit inside a task: acceptable?
