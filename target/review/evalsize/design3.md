tessera-s9s: design of diff 3 (the second run). I go on with 3a now. What is not marked as read or measured is my plan, not a result.

**A launcher of its own.** The evaluator goes into a new launcher variant, as regular expressions did, and not into the four that exist. Those compile the same source with the same features as before, so a program that cannot leave 64 bits, and one built with `--no-large-int`, keep the same launcher by construction. As a new form inside the existing launchers it would share their one compilation unit, where any new caller can change what LLVM inlines elsewhere (native-runtime-package.md says so). The price: `tessera` contains one image more for 3a. I measure that size.

**3a: the variant `second-run`** = the plain launcher and the evaluator. It covers programs that use the plain launcher today: no effects, no tasks, no regex. The rest say "no second run yet" by name until 3b.
- The launcher keeps the input text; it is read once and never changed. dni measured no cost without a copy; I measure again.
- The build adds one constant: the plan, and the distances to the runtime functions that `library_symbols` names, in that order. So a program links only the text and F64 functions that its plan needs, and the evaluator can ask for nothing that is not there.
- After a failure at a limit site, with nothing printed yet, the launcher reads the plan and runs it. Result, failure, place, `--json` and exit status are those of the second run. The first run's failure is not shown.
- If the plan cannot be read or a function is missing, the program stops with the limit error of today.
- `--max-memory` and `--snapshot` stop as today: the first run's use could not be counted.
- Owner group `second run`, with a line in `typical_programs.txt`.

**Which programs.** The compiler asks its verified code whether a failure site for the limit is left: the text of `beyond.rs`, and for array kernels the sites that complete their message while they run. The first such site gives the place for the inventory and the build's line. Removing more sites by proof is diff 4.

**Saying so.** The build prints one line with the place, the size and `--no-large-int`. The inventory gets `large_ints`: `included` with size and place, `not_needed`, `left_out` with the reason (option, no second run for arrays, this tessera lacks it). The error in the program stays as it is: a reason there would cost words.

**Opt-out.** `--no-large-int`, and `large-int = false` in `tessera.toml`. The option wins.

**Edit cycle.** Every change in `src/` makes that launcher again: 67 to 98 s when I last measured, on a busy machine. So a debug build of `tessera` leaves it out, and one with `TESSERA_SECOND_RUN=1` has it. Release builds always have it; the suite's landing, gate and CI set the variable. Without it, the build of a program that needs it says "this tessera was built without large Ints for native programs", `tessera --version` says it too, and the tests of the second run are reported as ignored, not as passed. An ordinary edit then costs what it costs today, plus nothing. I measure both.

**3b: effects,** with Bob's decision as you list it: same order, each request compared with the kept one, 64 MB in all, dropped at the first write or wait on another party. One more thing belongs here: a limit failure that the program itself contains (tasks, `attempt`). Native code would go on with it where `run` has no failure at all, so the second run has to start at the first limit failure, not when one reaches the top. 3a has no containment, because such programs use the provider launcher; I check that with a test. 3b needs the variant with everything in it, and I decide there whether it replaces the one of 3a.

**DESIGN.md, commitment 9,** in the patch of 3a, marked for Bob: "Never silently substitute volatile execution or an interpreter. One exception, which the build and the inventory name: a program whose Ints may leave 64 bits contains the evaluator of `tessera run`, and starts over with it when one does, as long as nothing has left the program. `--no-large-int` leaves it out."

**Proof for 3a.** Random programs near the edge, native against `run`, without the known difference for this group; the `beyond_64_bits` rows (agreed with tessera-vx5); every program of the repository that has a second run, on inputs that overflow, both ways; sizes of all native programs before and after, with mold and builtin, where a program without a second run must not differ; time and memory of programs that fit; planted faults after a clean run. Cancellation, deadlines and contained failures come with 3b.

**Order:** variant and launcher, compiler and options, inventory and texts, tests.
