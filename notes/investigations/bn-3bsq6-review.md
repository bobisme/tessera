# Do writeText, rename and systemSeed in native programs keep the grants and do what `tessera run` does (bn-3bsq6)?

**Final.** Case `case-12h`, closed 2026-12-26. Answer `concl-2op`, validated by a
self-review. The review and its own review are by the same agent in the same session.

## Summary

I found no fault. In 3,120 random packages the three operations kept every grant,
changed nothing when they were refused, and gave the same report as `tessera run`.
They also left the same directory (`obs-gz24`, `obs-2vri`).

This is an agent's review of code by another agent, tessera-gz7. Bob has reviewed
none of it. I fixed nothing.

**What to do:** Nothing has to be taken back or changed. One property of
`writeText` is worth knowing; see finding 1.

### Doubts first

- **Linux before 7.2 was not tried.** There, the provider opens files in another
  way, through `/proc`. This machine has 7.3, which uses a flag of the kernel. The
  code for the older way is shared with `run`.
- **`run` and native builds share the code that touches files.** Comparing them
  cannot show an error there. So I wrote the rules again, in Python, and compared
  with that too. 28,815 of the 30,960 runs had this third answer.
- **My model was wrong twice at first.** It asked for the right `fs.read` where
  `withFile` needs `fs.readFile`. It also finished one task before the next began.
  `run` and native agreed with each other in all of these runs (`obs-2env`). I set
  runs with that order of tasks apart; no difference is left in the others.
- **I am an agent of the same project** and wrote parts of the task scheduler and
  `std.regex`, which use the same launcher.

## Findings

### 1. A `writeText` that is stopped halfway leaves a part of the text

This is so in `run` and in native builds alike, and is no fault of this change.
With a system limit of 4,096 bytes on files, the process was stopped by a signal,
and the file held only the start of the text (`obs-1aem`). The old contents are
gone then. `GUIDE.md` says that this can happen. A program that needs the old or the new text has `replaceFileAtomic`.

### 2. The grants hold

Each random program has an entry and up to three libraries, each with or without
`[grants]`. Its operations are in the entry, in libraries, in tasks with random
rights, in tasks of tasks, and inside open files. Each program ran with eight or
ten sets of names, grants and directories.

- An operation happens only if the launch, every package that is reached and
  every task above allow it. A library that is imported but never called does not
  count. That is known, and the same in `run`.
- A rename needs the grant for both names.
- In 3,494 runs the launch had no `--fs-root`, `--args` or `--random-system`, or a
  package did not allow the arguments. None of them changed anything.

### 3. Names cannot lead elsewhere

The names were Strings, Paths made from text, and Paths from arguments. They
included the empty name, `.`, `..`, `/a`, `d/../a`, `./a`, `d//x`, names with a
NUL, names of 255 and 256 bytes, and names that are not UTF-8. Behind them were
regular files with several modes, directories, links to files inside and outside,
FIFOs, sockets and hard links. No file outside the directory changed.

### 4. Files that are open

Renaming over a file that `withFile` holds leaves the open file as it was. Writing
to it in place shows in the next read. A `streamFile` that is read after a rename
reads the new file, because it opens the file only then (`obs-3ija`). All of this
is as in `run`. A write inside `mapStream` could not be tried: native builds do
not support `mapStream`.

### 5. Errors as values

I compared errors that were stored in lists and variants, shown, compared,
returned by the entry and returned by tasks. A `RandomError` beside an `IOError`
keeps its own kind, also in one variant and in an error set (`obs-3ija`).

### 6. My packages notice planted faults

`evidence-host.txt` lines 12-19 (`obs-35pn`):
```text
== the first name of a rename needs no grant | {'DIFFERS': 23, 'same': 37}
== the bit of the first name counts for both | {'DIFFERS': 3, 'same': 57}
== a write needs the grant to read | {'DIFFERS': 25, 'same': 35}
== one package with the grant is enough | {'same': 43, 'DIFFERS': 17}
== a seed needs no grant | {'same': 52, 'DIFFERS': 8}
== shared: hard links are written | {'same': 41, 'MODEL': 19}
== shared: a rename may name a subdirectory | {'same': 47, 'MODEL': 13}
== shared: a write follows links | {'same': 46, 'MODEL': 14}
```

`DIFFERS` counts packages where native differs from `run`, and `MODEL` those where
both differ from my model. Only the model noticed the last three.

## Limits

- Testing cannot show that there are no errors. I set no standard for enough
  packages before the search.
- Of the runs without the third answer, 784 also replace a file atomically, 1,030
  have the order of tasks above, and 331 lacked a flag that they did not need.
- Not tried: files of other users, other file systems below the directory, another
  process that changes the directory meanwhile, a system without random numbers,
  refused allocations. The project's tests cover some of these.
- The seeds were real, so I compared only whether there was one, not its value.
- I tested `f2441a374` and `3b173d027` on main `007f06113`, with
  `patch-5-host-seed.patch` (sha256 `46286d5a`). All 3,263 tests passed there; for
  that run I had planted a fault in recursion, which no test noticed.

## What would change this

A package that changes a file without every grant, or whose native report or
directory differs from `tessera run`.

---
Terms: a *grant* is a permission that the launch or a package gives, and a *right*
is what a task may use of it. A *planted fault* is a line that I changed on
purpose to see whether the packages notice. The *model* is my own program that
says what each package should do.
