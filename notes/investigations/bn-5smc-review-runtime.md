# Which defects do the storage verifier, task stacks, row blocks and files of the native runtime have before native becomes the default (bn-5smc)?

**Final.** Case `case-uhs`, closed 2026-12-26. Answer `concl-1px`, validated by a self-review in the same session (`rev-1nk`).

## Summary

I found no wrong result, no memory error and no way around a file grant. I found
two bugs: native programs whose memory grows with each map update (`bn-25bgh`,
`obs-1k3`), and a valid program that does not build (`bn-2faoo`, `obs-2g1`). Both
are fixed on main. I reviewed main at `326d348a0`, and not the later changes.

This report was written by an agent that wrote none of the code. Bob has reviewed
none of it.

**What to do:** Nothing here still blocks the switch to native. Add the tests of
`bn-3ngtg`, which can wait until after the switch. Code that reached these parts
after `326d348a0` needs its own review.

## Findings

### 1. Memory grew with each update of a map (`bn-25bgh`, fixed in `6963f3dba`)

If a loop updated a map and still read the old version, the replaced bytes were
never dropped. The results were right. I advised fixing this before the switch.

One missing line in `rows_v1.rs` caused it. 4,000 updates of a map with two texts
of 16 KB, before and after I added that line in a copy:

Before, `Initial attachment` lines 305–306 (`obs-1k3`):
```text
native 0 158564KB 9.74s
⟨result: (2, 8000)⟩
```

After, `Initial attachment` lines 309–310 (`obs-1k3`):
```text
native 0 2180KB 0.01s
⟨result: (2, 8000)⟩
```

### 2. A valid program did not build (`bn-2faoo`, fixed in `a242af560`)

A list that begins with an `if` on constants, such as `limit > 3`, was refused.
The storage verifier stopped the wrong code, so nothing wrong was built. One of
2,000 random programs showed it. The other 1,999 matched `tessera run`.

`Initial attachment` line 88 (`obs-2g1`):
```text
{'same': 1999, 'no build': 1}
```

### 3. Storage verifier: it accepted nothing faulty, but its tests have gaps

- I made 1.8 million attempts at random intermediate code. They gave about
  213,000 programs and over 1.3 million changed versions. A separate interpreter
  found no fault in any version that the verifier accepted.
- I planted 30 faults in the verifier. The four groups of tests closest to it
  missed 14 (`obs-k30`). My random code noticed 6 of those 14. The other 8 include
  bounds that survive a join. I did not run the slower tests against these faults.

### 4. Task stacks: tasks, brackets and sockets followed the rules

- 1,000 random programs whose concurrent tasks share data matched `tessera run`,
  without a leak (`obs-2yy`).
- 12 new seeds of the project's own random task programs passed.
- Signals at 600 random moments released every open bracket exactly once
  (`obs-1zb`).
- 250 rounds with cancelled socket tasks gave no wrong answer and no leak
  (`obs-21e`). `tessera run` takes no network flags, so I checked fixed rules here.

### 5. Row blocks: nothing went wrong when memory ran out

- In 386 programs of the project's coverage table I refused 11,975 allocations,
  one at a time. None gave a wrong result or a memory fault (`obs-w3w`). A
  program could still abort, as `bn-85nop` describes for task stacks.
- The table and 300 random programs also ran clean with LLVM (`obs-3uj`,
  `obs-378`), without refused allocations.
- Extreme sizes and numbers matched in 136 of 144 cases (`obs-2jn`). The other
  eight are very long lists, which `bn-6j773` covers.

I planted 24 faults in the task and row code. The tests that I ran missed 6 of
them, for example a cancelled task that stays the receiver of its channels
(`obs-2kk`). A few may change nothing that a program can see. I did not decide
that. The control without a fault passed the wide tests (`obs-1zo`).

### 6. Files: grants held, also while paths changed

- Names with `..`, links and special files gave the same output, errors and
  files on disk as `tessera run` in eight setups (`obs-1xn`).
- A path was swapped 799,482 times during 240,000 reads. No read returned the
  file outside the root (`obs-1rf`). Most reads found no file at all.
- No replacement was torn. With a bracket, SIGTERM left no temporary file behind
  (`obs-212`). Without one it can leave one, in `tessera run` as well (`obs-2gi`).

## What else we considered

**A defect that gives wrong results, damages memory or passes a grant**
(`hyp-3m4`): rejected only for what I ran, and open beyond that. The random
programs, the refused allocations and the swapped paths show none (`obs-2g1`,
`obs-w3w`, `obs-1rf`). Tests cannot show that none exists.

## Limits

- Main has changed since `326d348a0`: serve loops, file streams in brackets and
  more. I reviewed none of that.
- The author of this report also reviewed it. Nobody else has.
- Not looked at in the verifier: whether each runtime function keeps the
  contract that the verifier assumes, one function at a time.
- Not looked at in the task code: how much stack LLVM code needs (`bn-1evza`).
  My signal, socket and shared-data programs ran with Cranelift only.
- Not looked at in the blocks: arrays and file streams in random programs, and
  allocations after the first 40 of each program.
- Not looked at in the files: a full disk, a power failure, and file systems
  other than that of this machine.
- The memory checker finds use after free and writes past the end of a block. It
  does not find every read of memory that was never written.

## What would change this

A program whose native result differs from `tessera run`, a memory fault, or a
file that is reached without a grant.

---
Terms: a *planted fault* is a mistake that I put into a copy of the code to see
whether a test notices it. A *join* is the place where the branches of an `if` or
`match` meet. A *bracket* is `task.bracket`, which releases something after its
body ends. A *grant* is the permission for one file, given when a program starts.
*Main* is the main branch of the repository.
