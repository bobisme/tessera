# Which defects do serve loops, spawned tasks, file streams and withFile have in native programs (bn-3irdr, bn-9endk, bn-27205, bn-2pwjv)?

**Final.** Case `case-jdy`, closed 2026-12-26. Answer `concl-3q3`, validated by a self-review in the same session (`rev-3f2`).

## Summary

I found two defects. Both are fixed on main (`bn-3mvem` in `6fdee525c`,
`bn-2bchn` in `89d736ce7`). With both fixes, 1,594 random programs behave as in
`tessera run` (`obs-ldb`). I found no crash, hang, leak, lost item or forgotten
file. One small difference in the exit status stays on purpose.

This is an agent's review. Bob has reviewed none of it.

**What to do:** Add the two tests in `target/review/three/loops-tests.patch`.
They close the gaps that two planted faults showed. Nothing else is needed.

### Doubts first

- **I am not independent.** I wrote both fixes. I also wrote parts of the task
  scheduler and of the sockets that these features stand on.
- **Half of one fix may be unnecessary.** The fix of `bn-2bchn` checks for a
  signal at two places. No test and none of my programs needs the check at the
  end of a group without a time limit (`obs-9ig`). I do not know whether a
  program can get there. The check is harmless.
- **Signals came at chosen moments of a false clock.** Only the servers with
  sockets and the idle servers ran on the real clock.
- **Most programs ran before the last fix.** 3,894 of the 5,488 programs that
  agree ran on `1a68e6cf9`, before `withFile` and before the fix of `bn-2bchn`.

## Findings

### 1. Two defects, both about signals

| Bone | What went wrong | Seeds |
| --- | --- | --- |
| `bn-3mvem` | A serve loop gave `Requested` as the reason to stop, although a signal had come first | 1485, 5120 |
| `bn-2bchn` | A signal came during the last release of a group. The owner of the group went on, and the program failed with an internal error or a false `division by zero` | 30091, 30417, 10205 |

The second one also hit servers. One SIGTERM that should end the program with
status 0 could make it fail with status 1 (seed 10205).

Without a fix, these were the only differences in random programs (`obs-3bd`).

### 2. The accepted difference

A signal can come during the last release when nothing follows, so that the
program would only return. Then `tessera run` ends with status 0, and the native
program ends by the signal. If anything follows, both agree (`obs-3tp`). This is
written on `bn-2bchn`.

### 3. Files close in the right order, and the right failure is reported

I made closes fail after each kind of cancellation: a failing sibling, a time
limit, `cancel`, a failing owner and signals. 2,560 of 2,576 comparisons agree
(`obs-1vb`). The other 16 are the accepted difference above.

`evidence-loops.txt` line 121 (`obs-1vb`):
```text
compared 2576 bad 16 with a close in the report 372
```

- Under `strace`, opens, reads and closes come in the same order as in
  `tessera run` in 93 runs (`obs-37e`). Three runs left a file open: a signal
  ended the program during its first open. `tessera run` leaves it open too.
- `wait_in_file` decided as expected in all 78 programs (`obs-221`). It also
  refuses a wait in a branch that is never taken. That is strict, not wrong.

### 4. Nothing grows, and nothing is lost

- 28 kinds of loops use the same memory after 3,000 and after 100,000 turns,
  with at most 24 open files (`obs-3nu`).
- In 640 server runs, every accepted request got one answer, unless a second
  signal cut it (`obs-z9c`).
- I refused one allocation in each of about 32,900 runs. No run gave a wrong
  answer (`obs-vdc`). A file that cannot be opened for lack of memory is
  reported as `Unavailable`, which is accepted. About two thirds of the runs
  abort, and an abort releases nothing.
- In 11,200 more such runs I counted the releases. Each bracket was released
  once, unless the process aborted (`obs-zl0`).
- The limit of 256 tasks holds exactly as in `tessera run` (`obs-9n3`).

### 5. The tests noticed 19 of 22 planted faults

The faults and their results are in `obs-qqd`. Three were missed:

| Fault | What a user would see | Now |
| --- | --- | --- |
| A later signal replaces the reason given by `requestStop` | A wrong reason to stop | New test fails with it (`obs-2eb`) |
| A stop does not end the wait for a connection | An idle server ends 1.0 to 1.7 seconds late (`obs-j4l`) | New test fails with it (`obs-2eb`) |
| No check at the end of a group without a limit | Nothing that I could find (`obs-9ig`) | Open, see the doubts |

## Limits

- Testing cannot show that there are no errors.
- Not looked at: systems other than x86-64 GNU/Linux, compilers built for
  release, speed, and code that landed after `951308a8a` except the two fixes.
- I ran the tests that belong to these features, not the full suite.
- `a_signal_at_any_moment_releases_everything_once` failed once on a loaded
  machine. It demands more than 5 hits and got 4. The program was right; the
  test depends on timing.
- Programs that the native target refuses were not compared. In the programs
  with `withFile` that was 101 of 1,700.

## What would change this

A program whose native result differs from `tessera run` beyond the accepted
exit status.

---
Terms: a *planted fault* is a line that I changed on purpose to see whether a
test notices. A *release* is the cleanup function of a bracket. A *seed* is the
number from which a random program is made again.
