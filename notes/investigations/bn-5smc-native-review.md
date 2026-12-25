# Which defects do values below a collection, the builtin linker and helper sharing have before native becomes the default (bn-5smc)?

**Final.** Case `case-1yu`, closed 2026-12-25. Answer `concl-nva`, validated by a self-review in the same session (`rev-2wc`).

## Summary

I found no wrong result, no memory error and no missing refusal in these three
parts, and nothing that should block the switch to native. The evidence is
weakest for helper sharing: the tests noticed only 3 of 8 faults that I planted
there (`obs-cnm`). The missing tests are `bn-2v1ek`.

I am the agent tessera-zfl. I did not write these three parts, but I am one of
the agents of this project, and code of mine lies below two of them. Bob has
reviewed none of this.

**What to do:** Add the tests of `bn-2v1ek`. This does not have to wait for the
switch or hold it up. Three other parts (storage verifier, task stacks, files)
are partly my own work. Another reviewer has them, with a report of its own.

## Findings

### 1. Values below a Seq, Map or Set behave as in the interpreter

2,114 random programs gave the output, exit status and failure of
`tessera run` (`obs-39f`). They ran once normally and once with an allocator
that fences freed memory. The programs contain values that hold themselves
through a list, map or set, rows with up to 19 texts and lists, and values that
pass between tasks.

`evidence-all.txt` lines 3–4 (`obs-39f`):
```text
big14 {'same': 597, 'rejected': 100, 'refused': 3}
big30 {'same': 199, 'rejected': 96, 'refused': 5}
```

- The tests caught all 6 planted faults (`obs-368`). My programs missed 2 of
  them, so they alone would not be enough.
- When one allocation was refused, a program stopped with a message or was
  aborted. It never went on with damaged memory or a wrong answer.
- Values nested 300,000 deep work in native programs. The interpreter overflows
  its stack there.
- Memory does not grow with the number of updates: the peak is equal for 2,000
  and 8,000 updates (`obs-9re`). I measured this only after another reviewer
  found such growth for plain maps (`bn-25bgh`, fixed in `6963f3dba`). My random
  programs could not have shown it.

### 2. The builtin linker makes the same programs as the system linker

On main at `5b781a8ed`, 368 builds of the fixtures and of three programs of my
own gave equal results with both linkers (`obs-2h4`). A changed or shortened
runtime image is refused.

The linker leaves out parts of the runtime that a program does not need. I
checked the finished images without the project's own code: nothing that stays
refers to a part that can be missing (`obs-2si`). I repeated this after
`http.get` changed the parts. The same check does find 14 parts that I marked
wrongly on purpose.

I also gave it 342 objects from a C compiler, many of a kind that Tessera never
writes. The linked ones behaved as with `cc`.

`evidence-all.txt` line 158 (`obs-2uy`):
```text
{'same': 92, 'refused': 250}
```

The tests caught 5 of 6 planted faults (`obs-1go`). Only an object from another
compiler could reach the sixth.

### 3. Helper sharing gives right results, but its checks are little tested

1,312 random programs matched `tessera run`, with the whole text of each
failure (`obs-10k`). 826 of them had more than one function, so sharing or task
bodies were in use.

The tests did not notice 5 of 8 planted faults (`obs-cnm`):

| Removed check | What happens without it |
| --- | --- |
| One value is passed twice and used up | A later check refuses the program (`obs-qp5`). No wrong program was built |
| A join treats an argument differently | It decided in 3 of 787 programs (`obs-225`), with equal results and allocations |
| The owner of a returned view changes later | None of my programs reached it |
| A failure belongs to a step outside the copy | None of my programs reached it |
| Compared lengths count for each call | By reading: a valid program would be refused |

For the third and fourth row I do not know whether a program can get there. That
is a gap, not a defect that I can show.

## Limits

- Testing cannot show that there are no errors. Not looked at: the layout of
  blocks in memory below the first part, wrong intermediate code made by hand
  for the call checks, other systems than x86-64 GNU/Linux, and speed.
- I am not fully independent. The layout below the first part and the cleanup
  after failures, which sharing relies on, are partly my own code.
- The random programs ran mostly on `0b30297b4` and the planted faults on
  `326d348a0`. The reviewed files are the same in both. On `5b781a8ed` I ran 553
  more programs (`obs-2h4`), all equal.
- The check of the linked images follows calls through registers only where the
  address is stored in data.
- Memory figures include about 14 MB of the measuring process, so smaller growth
  would not show.

## What would change this

A program whose native result differs from `tessera run`, or one that the
fencing allocator stops.

---
Terms: a *planted fault* is a check that I removed on purpose to see whether a
test notices. *Helper sharing* compiles a function once if several calls use it.
A *view* is a value that points into another one. A *join* is the place where
the branches of an `if` or `match` meet.
