tessera-s9s: MEASURED and DESIGN, diff 1 of stage 1. For the orchestrator. Base: the committed diff 5 (55d40a40d), workspace `eval-size`, nothing for main. Self-reviewed only. tessera-dni has not answered my two questions yet.

## Answer first
**The evaluator adds 1.89 MB to a small text tool** (0.72 to 2.61 MB), linked into the launcher and optimized for size. That is just under your 2 MB, but the reader of the plan (diff 2) is not in it, so I expect about 2 MB in the end. The plan of the program itself comes on top. I stop here until you agree.

**Two things I would decide before building:**
1. **Build time.** With the evaluator, a launcher takes 230 to 270 s to build again after a change instead of 17 to 36 s (load 60 to 85, so only the ratio counts). There are four launchers, and every change in `src/` would trigger it.
2. **Order.** 0.20 MB of it are addresses (`.data.rel.ro`, `.rela.dyn`). Today no program can leave those out, so every program would carry them. It must land after bn-h6exp.

## Numbers
Alone, all evaluators, optimized for speed, file size: 5.60 MB, of which 0.29 is an empty Rust program. The 4.8 MB of the prototype were before diff 5.

| Taken out alone | saves |
|---|---|
| regex | 1.41 MB |
| network and HTTP | 0.46 |
| two of three copies of the evaluator | 0.31 |
| pxfm | 0.20 |
| signatures | 0.13 |
| Unicode tables | 0.07 |

Without all of these 3.04 MB remain; optimized for size 2.44 (`s`) or 2.29 (`z`).

Linked into the launcher, without unwind tables, which our programs leave out:
| | launcher | with evaluator, `s` | `z` |
|---|---|---|---|
| text tool, groups taken out | 0.72 MB | +1.89 | +1.68 |
| text tool, nothing taken out | 0.72 | +4.02 | |
| launcher with regex and network in use, nothing taken out | 3.68 | +2.01 | +1.79 |

So what the launcher has already is shared: there, all five groups together cost about 0.2 MB.

**Time**, cycles against optimizing for speed, six small programs, busy machine:
| | `s` | `z` |
|---|---|---|
| Ints beyond 64 bits (2 loops) | 1.04, 1.22 | 1.28, 1.79 |
| ordinary Ints, words, rows (3) | 1.26, 1.02, 0.82 | 1.81, 1.44, 1.04 |
| arrays | 1.33 | 5.01 |

I recommend `s`. The three copies come from a generic observer; as `&mut dyn` there is one, and `run` is not measurably slower (at most 1.4 % more instructions).

## A second run does need the network
If the first run overflows before its first request, the second gets past that point and has to send it itself. The same holds for printing, files, regex and signatures. So these groups must not be missing; the evaluator has to use the launcher's own.

## 1. The border
- One entry: `second_run(plan, input, services) → output or failure`, called by the launcher after the limit error for Int, when everything of the first run has been released.
- Cargo features of `tessera`, no moved files. `evaluator` compiles only what evaluates: no parser, inference, linker, backends or command line. This is for build time; the linker drops them from the size anyway. How much it saves is not measured.
- `regex`, `network`, `signatures`, `f64-functions` and `unicode-text` become features too, on by default, so `tessera` itself does not change.

## 2. What the evaluator calls back for
- **Files, clocks, output, arguments, seeds:** the trait `EffectProvider` exists. The launcher implements it over its own functions. Kept reads (diff 5 of stage 1) are a provider around that one: they answer from the list, compare each request, and pass on after the last one.
- **Sockets and HTTP:** the trait `NetworkTransport` exists.
- **Regex, F64 functions, Unicode, signatures:** a table of functions, new. The build fills in those that the plan uses, and they are the same `nc_` functions that the native code calls. An empty entry cannot be reached; if it is, the program stops with the limit error.
- `serde_json` and the standard library are shared by linking. The row code is not: the evaluator has values of its own. Sharing it would be a rewrite, so I leave it.

## 3. When a program provably fits
Diff 5 marks each check with the number that stops there (`Beyond::Int` or `I64`). A program needs no evaluator if, after the optimizer and an interval analysis on the verified SSA, no reachable check for Int is left, and it calls no runtime function that can report the Int limit. The analysis may only remove checks that it proves, and an unknown value counts as unbounded. The prototype's analysis proved 248 of 474 programs, and none of the 12 text tools. That is diff 4, not this one. Until then: no check for Int in the SSA at all.

## 4. In the build
- The evaluator is one owner group, `second run`, so the builtin linker leaves it out page by page, and mold through `--gc-sections`. That takes one of the 3 groups left before tessera-gz7 widens the set. Arrays as a second group would save scalar programs about 0.2 MB.
- Dependency inventory: a component `integer_evaluator`, with its size and the reason (the first place that may leave 64 bits). The build prints one line as well. The notices get num-bigint and what else is new.
- **Build time, proposal:** the evaluator is a feature of the launcher crate. Builds of `tessera` for development leave it out and say so when a program would need it; the release build, the gate and the tests of the second run have it. Together with the feature `evaluator` this should keep the edit cycle as it is, but I have not tried it.

## Diff 1, if you agree
One observer, the Cargo features, the table of functions, the entry behind a feature that nothing turns on. No program changes. Proof: the suite, the same images as before, and a measured size of the entry. bn-8kkh6 (training) will shrink the array part further; not measured.

## Not checked
The plan's reader; a second run inside the launcher (I linked it, nothing ran); LLVM; the build with `evaluator` alone; whether `opt-level` per crate holds in every launcher; quiet timings.

Scripts: `target/review/evalsize/` (`launch.py`, `size.sh`, `parts.py`, `speed.py`, `time.py`).
