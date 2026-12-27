tessera-s9s: on addition (c) of the design of 3b: where the evaluator's provider and the native one differ. From reading the code; nothing of this is tested yet.

**The same source file in both** (`#[path]` in `runtime/native_cpu/`): confined open, rules for paths, hard links and special files, the mapping of OS errors, bounded and chunked reads with their limits, plain and atomic writes, renames (`directory_provider.rs` with `linux.rs` and `atomic.rs`, `bounded_read.rs`, `file_write.rs`); printing and its errors (`stdio_v1.rs`); wall clock; monotonic clock; signals and interruptible stdin (`stop.rs`).

**Written twice, with the same content today:** the mapping of stdin errors (two lines), reading an environment variable, the system seed (`getrandom::u64`). I make the first a shared function; the other two are one call each.

**Really different, and what 3b does about it**
1. **Ceilings of packages.** The launcher has them in its metadata. `tessera run` takes them from the linked program, and the stored plan does not contain them. Without care, the second run could read or write a file that a dependency's manifest does not allow. So the launcher passes its ceilings on as restrictions of `EffectBindings`, and a missing one is an error, not "no limit". Test: a package without the right, with the request behind the kept ones.
2. **The root directory.** `run` opens `--fs-root` by its path. If the second run did so again, the path could lead to another directory by then. It gets a duplicate of the descriptor that the first run opened. Test: the directory is replaced between the runs.
3. **The clock's origin.** Each clock counts from its own first reading, so kept and new instants would not fit together. The second run continues the first clock, with its origin and last reading.
4. **Files that are still open** are passed on with their position, not opened again.
5. **Grants and names** are checked by two pieces of code (`Bindings` and `EffectBindings`). The suite compares their refusals already. I add the same comparison for requests behind the kept ones.
6. **Reserved names of atomic replacement** are switched on by a property of the plan in `run` and by the sites in the launcher. The second run takes the launcher's answer.

**On (b), what appears twice:** the launcher prints its own message only at the end, so the first run has printed nothing when the second starts. Warnings of the compiler come from the launcher's metadata and those of the run from the evaluator; the stored plan has no lints. A limit inside a task ends the process from within `call_with`, so it has to go through the same function as the normal end, which prints each kind once. The test compares stderr with that of `run` for programs with both kinds of warning, also for 3a.

**On (a):** agreed, over all programs of the repository with effects that can reach the limit. For each I also report which of them never did, so that the number is honest.
