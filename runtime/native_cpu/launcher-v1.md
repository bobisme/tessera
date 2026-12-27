# Precompiled native CPU launcher

This launcher runs pure primitive scalar, UTF-8 and ordered whole-buffer kernels under the private
`tessera_fn_N` ABI on x86-64 GNU/Linux. Production Rust remains the reference
for execution behavior.

## Distribution and application build

`tessera` contains the launchers, so
`tessera build main.tes -o main --backend cranelift` needs no more than that. For
LLVM or another linker, build the CLI and stage a matching runtime from the
repository root:

```sh
CUDA_VISIBLE_DEVICES= CARGO_PROFILE_DEV_DEBUG=0 cargo build -j4 --locked \
  --no-default-features --features native-cranelift \
  --bin tessera --example native-runtime-distribution
stage=$(mktemp -d)
mkdir "$stage/runtime"
target/debug/examples/native-runtime-distribution \
  "$stage/runtime" runtime/native_cpu/package_core_v1.c > "$stage/requirement.json"
printf 'main(x) : Int → Int ← x + 1\n' > "$stage/main.tes"
```

Keep the requirement as trusted distribution configuration and pass it
separately from the runtime manifest. Use that same CLI and requirement for
application builds. On x86-64 GNU/Linux, Cranelift is the default backend. The
`cranelift` and `llvm` backends compile admitted scalar, ranked-array and
integer-vector plans using the prebuilt launcher. They use the builtin
linker unless told otherwise, which needs no C toolchain or binutils. LLVM also requires a runtime package that includes
`tessera-llvm`, the [LLVM helper](../../notes/language/native-backend-guide.md#build-the-llvm-helper).
Application builds do not need Rust, Cargo or clang.

```sh
for backend in cranelift llvm; do
  target/debug/tessera build "$stage/main.tes" --backend "$backend" \
    --runtime-dir "$stage/runtime" --runtime-requirement "$stage/requirement.json" \
    --dump-ssa "$stage/$backend.ssa" --build-timings -o "$stage/$backend"
  printf '41\n' | "$stage/$backend"
done
target/debug/tessera build "$stage/main.tes" --backend rust \
  --build-timings -o "$stage/rust"

printf 'main(x,y) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← x @ y\n' \
  > "$stage/matrix.tes"
target/debug/tessera build "$stage/matrix.tes" --backend cranelift \
  --runtime-dir "$stage/runtime" --runtime-requirement "$stage/requirement.json" \
  --dependency-inventory -o "$stage/matrix"
printf '1 2 3 4\n' | "$stage/matrix" --dims m=1,k=2,n=1
```

`--build-timings` emits a JSON record with stage durations in nanoseconds to
stderr on success. `--dump-ssa` creates a new file with the common verified
SSA and a backend-independent explanation of the native passes. Use fresh dump
and executable paths for each build. An unsupported plan or unavailable
selected backend fails without falling back to Rust.
The inventory reports `native-launcher-v1` for scalar and array/vector
builds. Stage a fresh package with the matching CLI: the older
`scalar-launcher-v1` package cannot run the new array metadata.

### Effect-free tasks

```sh
target/debug/tessera build tests/fixtures/tasks/concurrent-pair.tes \
  --backend cranelift --native-tasks --dependency-inventory \
  --runtime-dir "$stage/runtime" --runtime-requirement "$stage/requirement.json" \
  -o "$stage/tasks"
printf '[[3, -2, 4]]\n' | "$stage/tasks"
```

Use `--backend llvm` for the same profile. The runtime
requirement must advertise `task-stacks-v1`. Application compilation emits
machine code and a data object; the launcher and the task runtime are prebuilt.

`native-provider-v1` runs an entry that uses `task.scope`, `spawn`, `join`,
`cancel`, `yield`, channels, `mapConcurrent` and `both`, with any arguments an
entry may have. Captured values, items, messages and results may be of any type
that a native collection can hold, which includes `IOError` and `Bytes`. A
callback that calls itself is refused. `task.bracket` needs the feature
`task-brackets-v1`; see [below](#brackets-and-signals). `task.serve`, `clock.every`
and `task.requestStop` need `serve-loops-v1`; see [below](#serve-loops). The
operations with a deadline are effects.

`--native-tasks` promises a program without effects, whose entry opens a scope
or a group. With `--native-effects`,
the entry and its tasks may also use `print`, `tryPrint`, `printOrFail`,
`printError`, `readBytes`, `tryReadBytes`, `readText`, `tryReadText`, `cli.args`,
`cli.decode`, `wallNow`, `monotonicNow`, `sleep`, `sleepUntil` and the task
operations with a deadline, if the package
has the feature `task-effects-v1`, and [sockets](#sockets-and-http). File streams
beside tasks or in a bracket need the feature `task-streams-v1`. `withFile` is
refused in an entry that opens a scope or a group.

- Each task has its own stack and one task runs at a time, in the order that
  `tessera run` uses. Output, failures and task paths are therefore the same.
  See the table below.
- A cancelled task resumes in the call where it waits, which fails. The task
  leaves by its ordinary failure path, so it releases everything it owns.
- A stack takes 1 MiB of address space, of which the lowest 64 KiB are a
  guard. Only touched pages use memory, about 8 KiB for a small task, and the
  next task reuses the stack of a finished one. A frame larger than a page
  touches its pages in order, so it cannot step over the guard.
- Two failures have no counterpart in `tessera run`, both `resource_limit`: a
  task that uses up its stack, and a process that may map no more stacks.
  15,000 waiting tasks need about 30,000 mappings; Linux usually allows 65,530.
  A `mapConcurrent` of 256 tasks that each run another of 256 needs about
  131,000, so under that limit it fails natively. That failure is an ordinary
  one and releases everything. For that, the first stack comes with a reserve of
  another MiB of address space that nothing uses. It is given back when a stack
  is refused, before the other tasks are cancelled, and from then on finished
  tasks give their stacks back (`bn-85nop`).
- Any other refusal of memory for the launcher itself aborts, as in
  `tessera run`. With tasks that was seen in two cases: if the reserve and the
  first stack do not fit (`ulimit -v` below about 4.4 MB), and if the heap cannot
  grow although no stack was refused yet.
- Thousands of tasks that all wait at once are slower than in a stock Rust
  build: 15,000 took 108 ms and 126 MB, against 24 ms and 19 MB (`bn-2qopj`).
- A task has the rights that `spawn` names and its spawner has. An effect
  without its right gives `Denied`, as one without a grant does. The rights
  belong to the task, so they hold again after a scope that it opened ends.
- An effect runs to its end before another task runs. A task that waits for a
  full pipe stops the others too. A sleep, or a wait for a
  [socket](#sockets-and-http), in a task or in the owner of a scope lets the
  others run.
- A task that has less than 64 KiB of its stack left (32 KiB during a release)
  cannot start an effect. It
  fails with `resource_limit`, which releases everything and can be reported as
  usual. A read of a 4000-byte path takes 14 KB of stack in the packaged
  launcher and 23 KB in one built without optimization.
- A task that uses up its stack ends the process at once, after the failure is
  written. Nothing else is cleaned up, and no bracket releases. The reserve above keeps this from
  happening during an effect, so each line that was written is whole.
- The entry itself runs on the stack of the process, which has no such check.
  Native source nests at most 64 calls, and recursion has a stack of its own, so
  with frames of up to 14 KiB it needs
  about 1 MiB of the 8 MiB that Linux usually gives. Under a lower `ulimit -s`
  it can end with SIGSEGV, also during an effect.

**Which task runs next.** Tasks that are ready wait in line in their scope. A
group is a scope of its own, which its caller waits for. Each turn runs one task
until it waits or ends. The entries of `tests/fixtures/tasks/turns.tes` show the
lines of this table, and `tests/tasks.rs` states their order.

| Entry | What happens | Who runs next |
| --- | --- | --- |
| `owner` | The owner of a scope waits | The task of that scope that has been ready longest, again and again until the owner can go on |
| `spawned` | A spawned task or the owner of a scope yields | One other task, chosen as for a wait in the scope that the task belongs to, or that the owner opened; then the one that yielded goes on |
| `items` | An item of a group yields | It goes behind the other ready items |
| `scopes` | An item that owns a scope yields | One task of that scope; then the item goes on |
| `aside` | A spawned task or an item, without a scope of its own, calls a group | The caller steps aside. The owner above it then takes turns between its scope and every group below it whose caller stepped aside: each turn uses the next of them that has a ready task, in the order they were opened, after the one that ran last |
| `refill` | An item ends | Its caller becomes ready, behind the tasks of its scope that already are. It takes every result that is there, in the order the items were started, and then starts more |
| `driven` | The entry or the owner of a scope calls a group | The caller runs the group itself. Its other tasks wait until the group ends |
| `reach` | A spawned task yields beside a group | As for `spawned`, so the one task can be an item of that group |
| `groups` | An item calls a group | As for `aside`: all the groups take turns |
| `mixed` | Two spawned tasks call groups | As for `aside` |

**Sleeping tasks.** `src/task/scope.rs` keeps them, for the interpreter, stock
builds and this runtime. The programs in `tests/support/shipped.rs` state the
order.

- Every wait first looks at the clock, if any task sleeps. Each task whose time
  has come, in any open scope, goes behind the tasks of its scope that are ready.
  Several at once keep the order in which they were spawned, not that of their
  times.
- A wait blocks the process only if no task that it could run is ready and one of
  them sleeps, until the next time at which any task wakes. If none of them
  sleeps, it fails as a deadlock, whatever sleeps outside.
- `yield` wakes tasks, but never blocks.
- The owner of a scope that sleeps runs its tasks meanwhile. When its time has
  come it goes on before any of them, also one that is ready.
- Inside a scope or a task, a sleep ends at a time. If that is out of range, the
  sleep fails, although the same sleep elsewhere would begin. A clock that fails
  during a wait is reported at the step that waits.
- A signal ends the process at once, also while it waits, unless the program
  has a [bracket](#brackets-and-signals) or a [serve loop](#serve-loops).

**Deadlines.** `joinUntil`, `receiveUntil`, `drainUntil`, `bothUntil` and
`mapConcurrentUntil` need the rights to the timer and to the monotonic clock, at
each reading.

- What is ready at the deadline, to the nanosecond, is in time and `tied`. A
  group that ends then is late, and gives `None`.
- A wait inside the child of a `joinUntil`, however deep, ends at that deadline
  if it would last longer. The child is cancelled there and stops. If two such
  joins are due at once, the outer one cancels its child.
- When the deadline of a group has passed, nothing below the group runs any more.
  Its owner goes on, behind the tasks that are ready, and cancels the items.
- `joinUntil` returns only when its child has stopped. If the child works past
  the deadline, it returns later than that.
- `drainUntil` closes the sending end, takes what is in the channel and closes
  the receiving end. A sender that waits gets its message back.
- Without a wait in between, a task that yields lets an owner with a deadline
  look at the clock.

### Brackets and signals

`task.bracket(resource, body, release)` follows
[the rules of `tessera run`](../../notes/language/expansion.md#release).
`tests/native_brackets.rs`, `tests/task_bracket.rs`, `tests/signals.rs` and the
random programs of `tests/task_cancellation.rs` compare both. The code is in
`bracket_stacks_v1.rs`.

- The body and the release are functions of their own, which the runtime calls on
  the stack of the task that opened the bracket. A failure ends only the function
  that it is in, so the release can run after it.
- The program makes two calls. The first gives the runtime the release and the
  values that it captures. The second does the same with the body, runs both and
  returns the value of the body. The release reads the outcome in place, so
  nothing between the body and the release can run out of memory.
- If the memory for the values of the release is refused, the bracket fails
  before its body, and **nothing is released**. If the memory for the values of
  the body is refused, the release runs with `Err(Failed())`. Both are failures
  that `tessera run` does not have. The runtime also needs a few small blocks of
  its own, some of them just before the body. If one of those is refused, the
  process ends at once, as anywhere else in the launcher, and nothing is released.
- A body that fails because its task has too little stack left is released like
  any other. The release may use 32 KiB of the 64 KiB that the body could not. If
  it needs more, its own effects fail too, and that is reported.
- **Files.** A file stream may be the resource, or be captured or made by the
  body or the release. It crosses in a row as its path, its chunk size and its
  step, and the row owns the path. The body and the release may use `withFile`, and
  read a file that is open around the bracket. That file has no value at run time:
  a read names the step that opened it.
- **Open files.** A file belongs to the task that opened it, as in `tessera run`.
  A bracket, a turn of a serve loop and a task close what they leave open, from
  the innermost file or scope. If a task was cancelled, a close that fails is its
  failure. A started task cannot wait inside its own `withFile`, because
  `tessera run` lets no other task run there: the compiler refuses `sleep`,
  `yield`, `send`, `receive`, a socket and a group there by name. It can wait if
  it owns a scope at that step.

A program with a bracket or a serve loop handles SIGINT, SIGTERM and SIGHUP by
[the rules for signals](../../notes/language/expansion.md#signals), with the same
source as `tessera run` (`src/modules/stop.rs`). It names the
[launcher form](../../notes/language/native-runtime-package.md#launcher-forms) for
that, `launcher-signals-v1`. The handler runs on a stack of its own, which it
shares with the report of a task that used up its stack. In any other program, a
signal ends the process at once.

### Serve loops

`task.serve(next, work, shutdown)` follows
[the rules of `tessera run`](../../notes/language/expansion.md#loops-that-run-until-the-program-stops),
and `clock.every` is library code on top of it. `tests/task_serve.rs`,
`tests/native_loops.rs`, `tests/signals.rs`, `tests/socket_waits.rs` and the random
programs of `tests/task_cancellation.rs` compare both. The code is in
`loop_stacks_v1.rs`.

- `next` and `work` are functions of their own, as in a bracket. The program makes
  one call, `nc_task_serve_v1`, and the runtime runs the loop on the stack of the
  task that made it. It returns the reason, and `shutdown` is ordinary code after
  that call.
- **Who releases what.** The program keeps the values that `next` and `work` capture.
  The runtime only borrows them, in every round, and the program releases them after
  the call, however that ended. The runtime owns the item from the end of `next` to
  the end of `work`, which reads it in place.
- Nothing is allocated between `next` and `work`. So an item that `next` has
  returned reaches `work`, also if memory runs out. If the memory for the item itself
  is refused, `next` fails, as does any function whose result has no room.
- No signal is lost while a loop begins. Until the loop counts, a signal ends the
  process, or cancels the program in a bracket. After that it asks the loop to stop.
  Each round looks for both before `next`.
- The scheduler has a table of functions for loops, which the first call of either
  helper installs. Linkers leave the code out of a program that names neither helper.
  These two call the scheduler directly, and not through `dispatch`, which is in every
  program with effects.
- **Files.** `next`, `work` and `shutdown` may use `withFile` and file streams, and
  read a file that is open around the loop.

Checked child failures preserve the source location and logical task path.
A build without mode options picks this launcher for a program that performs
effects or opens a scope. `--native-tasks` and `--native-effects` ask for it and
cannot be combined with each other, fusion or snapshots, and the task executable refuses
execution-limit options.

### Compare ordered and fused builds

After staging a matching runtime as above, build both variants of the same
typed chain. Set `CLI`, `stage`, or the program/input paths to reuse this
hook on other workloads. Omit `--native-fusion` for the ordered baseline;
Rust remains available through `tessera run`.

```sh
CLI="$PWD/target/debug/tessera"
printf 'main(x,k) : Vec Int n × Int → Int ← sum ((x + k) * k)\n' \
  > "$stage/fusion.tes"
printf '1 2 3 2\n' > "$stage/fusion.txt"
for backend in cranelift llvm; do
  for mode in ordered fused; do
    set --
    if [ "$mode" = fused ]; then set -- --native-fusion; fi
    app="$stage/$backend-$mode"
    "$CLI" build "$stage/fusion.tes" --backend "$backend" \
      --runtime-dir "$stage/runtime" --runtime-requirement "$stage/requirement.json" \
      --dump-ssa "$app.ssa" -o "$app" "$@"
    "$app" "$stage/fusion.txt"
  done
done
"$CLI" run "$stage/fusion.tes" "$stage/fusion.txt"
```

The pass explanation lists selected fusion regions from launcher metadata,
with half-open ranges of ordered stages, SSA kernel IDs, and planner barriers.
It also shows the ordered schedule and until which stage the cells of each slot
are needed ([when arrays are freed](#when-arrays-are-freed)). For the fixture above, the ordered build stages two
dense buffers; fusion stages none. See the
[fusion contract](../../src/native_ssa/README.md#opt-in-pointwise-fusion) for
admission and replay behavior.

### Inspect and verify a scalar artifact

`--native-snapshots` adds inspection calls to an explicitly selected native
build for entries with primitive scalar slots (`Int`, `Bool`, `F32`, or
`F64`). The SSA dump identifies the synchronous collectors that act as
barriers after successful slot evaluation. This mode requires a runtime that
advertises `snapshot` and cannot be combined with `--native-fusion`. Other
plans, including plans with `Secret` data, cannot be instrumented by this mode.

After staging the runtime as above, run these commands to compare an ordinary
build, an instrumented build with capture disabled, and the same instrumented
build with capture enabled. Each build and capture needs a fresh output path.
Use `backend=llvm` with a CLI built without the `native-cranelift` feature.

```sh
CLI="$PWD/target/debug/tessera"
backend=cranelift
printf '41\n' > "$stage/inspect-input.txt"
for mode in ordinary instrumented; do
  set --
  if [ "$mode" = instrumented ]; then set -- --native-snapshots; fi
  "$CLI" build "$stage/main.tes" --backend "$backend" \
    --runtime-dir "$stage/runtime" --runtime-requirement "$stage/requirement.json" \
    --dump-ssa "$stage/$mode.ssa" -o "$stage/$mode" "$@"
done
"$stage/ordinary" "$stage/inspect-input.txt" > "$stage/ordinary.out"
"$stage/instrumented" "$stage/inspect-input.txt" > "$stage/capture-off.out"
"$stage/instrumented" "$stage/inspect-input.txt" --snapshot "$stage/capture.json" \
  > "$stage/capture-on.out"
cmp "$stage/ordinary.out" "$stage/capture-off.out"
cmp "$stage/capture-off.out" "$stage/capture-on.out"
"$CLI" inspect "$stage/main.tes" "$stage/inspect-input.txt"
```

The version 1 JSON capture lists completed values in execution order with
their graph slot, type, display value, and raw ABI word in hex. Join the slot
to `locations` and follow the matching `origin` in the verified SSA dump to
find instructions and authored spans, including inlined calls. On a checked
failure the capture keeps the completed prefix and the failing SSA site and
structured diagnostic. Guards and their reasons are present in the SSA
dump. Input parsing and admission refusals occur before capture starts.
Capture is written to a new private file; successful capture preserves the
program's stdout, stderr and exit status. Ordinary artifacts refuse `--snapshot`.
Edit the source, rebuild with a fresh dump and output path, and compare the
new capture to `tessera inspect` on the same inputs. Source-level `plan`,
`inspect` and `certify` still use the Tessera CLI; the snapshot does not
implement proofs or the source-step work and termination checks.

The `flat-collections` package feature selects the `TSLAUNF1` metadata
profile for standalone `Seq Int` and integer entry pairs. JSON admission
retains sequence order and passes read-only spans. The launcher
formats a verified independent result before releasing it and recovers the
signed index from checked-bounds failures. The profile acquires no provider
context and cannot be combined with snapshots.

The `flat-structured` feature adds results made of several values: a named
record of at most 64 fields, a tuple of at most 64 leaves, or an `Option`. A
record field is a leaf, an `Option` of a leaf or a tuple of leaves; a leaf is
a primitive scalar or one of the flat collections above. Result tag 11
announces a layout after the parameter tags, naming the fields in source
order. The decoder rejects unknown or nested tags, empty, duplicate or
excess fields, and any layout for a result that has its own tag. Each leaf
takes one word, or two for a span; an `Option` puts a zero or one tag word
first, and an absent payload is zero or an empty owner.

The launcher takes ownership of every span and formats every field before it
writes anything, then releases each span once. An unknown `Option` tag, a
payload under `None`, a span shared by two fields or an impossible span is an
infrastructure failure that publishes nothing. A checked failure returns no
owners. The feature also adds slice and filter diagnostics, which need two
integers: a kernel then writes lane count 2 and a fourth failure word. A
build whose runtime package lacks the feature refuses these programs.

The `flat-text` feature adds Rune values, String leaves of structured
results, sequences with Rune or String fields, and every `Map` and `Set`
(`rows_v1.rs`). A program that only builds a table inside also needs it. A
collection tag packs its container and field kinds: bits 0–1 hold the key or
element, bits 2–3 the value, bits 4–5 the container (sequence, map, set), and
bit 6 marks the encoding. Admission copies the parsed strings into one block
per argument, applies the interpreter's duplicate-key policy to a table and
builds its index, with the interpreter's messages for a wrong element. A
result block must describe the expected schema, carry an index if it is a map
or set, and stay within its own arena, or nothing is published; a block that
does not describe itself is not freed.

The `flat-values` feature adds nested layouts for results and for arguments:
unit, bounded Int, rank-one Int arrays with an optional extent, tuples,
records, `Option`, `Result` and variants. Tag 21 introduces one, and tags 22
to 28 describe its parts; an argument whose tag is 21 has its layout after the
result's. A value that an earlier feature can describe has only its earlier
encoding. The decoder bounds depth and node count. The launcher first
takes ownership of every lane, then checks each case index and that inactive
lanes are zero or empty, and formats the whole result before it writes
anything. A `Result` that the entry returns has its own layout form (2): an
`Err` exits with status 1 and a `returned_error` diagnostic, as in the
interpreter, whatever the entry's name. An `Err` inside another value is
printed as data. Variant arguments are refused with the
interpreter's message, since only a program can construct them. The feature
also adds the extent-mismatch diagnostic and the text helpers for trimming,
splitting and interpolation.

The `flat-nested` feature adds collections with elements of any layout above.
Tag 29 holds a sequence (0), a map (1) or, with `composite-keys`, a set (2),
and the layout of its element, which for a map is the pair of key and value. Tag 30 names an enclosing variant by
its distance, and is valid only if a collection lies between. Tag 31 is
`Seq Bool`. Each collection is one lane, a `buffer<rows>` block whose schema
is the address of a descriptor (`rows_v1.rs`). The launcher writes the
descriptors of arguments itself and keeps them until it exits, because a
result may contain copies of argument rows. It formats a result block by the
layout, reading only lanes that the block's own descriptor declares. The
feature also covers the helpers that update an owner in place.

The `flat-bytes` feature adds Bytes to entries without effects, as an argument
(a JSON array of integers from 0 to 255) or a result, and tag 18 for
`Utf8Error`, one word that holds a byte offset. It also adds the helpers that
encode, decode, index and slice text and bytes. An entry with effects could
already return Bytes, and does so without this feature.

The `bytes-extend` feature adds `nc_bytes_extend_v1`, which takes an owner of
bytes and appends to it. `bytes_layout.rs` gives the allocation of an owner,
so only `nc_bytes_release_v1` may free one.

The `bytes-rows` feature adds lane kind 10 to the descriptors of rows: Bytes in
a collection. The lane is stored as a String is, an offset and a length in the
arena, but no helper may read it as text, because it need not be UTF-8. It has
equality and no order. `nc_effect_chunks_v1`, which
returns the `Seq U8s` of `takeUpTo`, belongs to the same feature.

The `text-tokens` feature adds `nc_rows_join_v1`, which joins strings,
`nc_rows_replace_v1`, which joins the pieces of a split without storing them,
`nc_rows_set_replaced_v1`, which does so into a lane of rows, and
`nc_json_look_v1`, `nc_json_token_v1` and `nc_json_quote_v1`, which compile the
lexer and quoting that the interpreter uses for `std.json`. The `utf8-lossy`
feature adds `nc_bytes_decode_lossy_v1`. Each text they return is an
independent owner.

The `bytes-find` feature adds `nc_bytes_find_v1`, which searches a range of
bytes in linear time. Programs that are built with Rust compile the same
`byte_search.rs`.

The `sha256` feature adds `nc_bytes_sha256_v1`, which returns an independent
owner of the digest as 64 lowercase hexadecimal digits. It compiles the source
of the interpreter's `sha256Hex` and the same version of the `sha2` crate, which
uses the SHA instructions of a processor that has them.

The `recursion` feature adds the stack for functions that call themselves
(`bn-592ew`). `nc_recursion_ready_v1` maps it before a call from outside and
returns whether the system refused: 256 MiB of address space, of which only
touched pages use memory, above a guard of 1 MiB. `nc_recursion_enter_v1` gets the
address of the callee and the three words of a call, moves to the top of that
stack, and comes back. If the program is on it already, it calls directly.
`nc_recursion_room_v1`, before every call inside, returns whether less than 8 MiB
are left. One stack serves all tasks, because a recursive function has no effects
and so never waits. While the program is on it, neither the check of a task's
stack nor the report about its guard applies.

The `f64-functions` feature adds a function for each F64 function of `std.math`,
such as `nc_f64_sin_v1`. They compile `src/composite/scalars/f64_math.rs`, which `run`
uses too, with the same version of the `pxfm` crate (`bn-ckec8`). None of them calls the
C library, so a result does not depend on its version. The crate has two versions
of each function and asks the processor once which one to run: with or without
fused multiplication (FMA). Both give the same bits, and both are in a program that calls the
function. A function returns the value, and the address and length of the text of a
failure, which is `Detail::Text` below. In a call that succeeds, both are zero.

The `unicode-text` feature adds the functions of `std.text` that need Unicode data,
besides `lower` (`bn-72zt2`): `nc_unicode_upper_v1`, `nc_unicode_normalize_v1` with
the number of the form, `nc_unicode_graphemes_v1`, `nc_unicode_grapheme_offsets_v1`,
and one function for each property, such as `nc_unicode_is_letter_v1`. They use the
crates of `run`, and a test compares the versions in both lock files. The tables lie in
pieces of their own, so other programs leave them out. `normalize` adds about 130 KB
to a program and the others 1 to 28 KB. For more than four combining marks in a
row, `normalize` needs memory inside the crate. If that is refused, the process
ends, as in `run`.

The `regular-expressions` feature is `std.regex`. Its launcher `native-regex-v1`
is the network launcher with `nc_regex_spans_v1` and the form for `tessera
bench`. The helper searches with the source that `run` uses and the same version of the
`regex` crate (`bn-yz57o`). It is a launcher of its own because the crate's tables
hold addresses: they lie in `.data.rel.ro`, which no program can leave out, and
would add 330 KB to each. The helper returns the matches as rows, and for a
pattern that is not valid the text of the failure. It runs on the stack of the
`recursion` feature, because compiling a deeply nested pattern needs more stack
than a task may have left. Up to 64 compiled patterns are kept, as in `run`. An
allocation that the crate itself is refused ends the process, as in `run`.

The `timestamp-text` feature adds `nc_timestamp_text_v1`, which returns an
independent owner of the text of a timestamp in a fixed zone, or the number of
the reason why there is none. It compiles `src/modules/timestamp_text.rs`, which
the interpreter's `formatTimestamp` uses too.

The `random-keys` feature adds RandomKey on either side of an entry,
`nc_random_derive_int_v1`, `nc_random_derive_text_v1` and `nc_random_int_v1`. A
key is one owner of bytes with a single encoding, which `random_keys.rs`
describes, so `nc_bytes_same_v1` compares keys. That file also reads and prints
the JSON of a key as the interpreter does. Draws compile the interpreter's
`src/random.rs`.

The `value-text` feature adds `nc_rows_show_v1`, which returns an independent
owner of the text of any value. It takes a block whose only row holds the value,
and its layout: the encoding that the entry's descriptor uses, as text with one
character for each byte. It writes what the launcher prints for a result of
that layout. Each layout is decoded once for each thread. A value that holds an
IOError goes through `nc_effect_show_v1` instead, since only the invocation knows
the text of one.

The `rows-match` feature adds `nc_rows_match_v1`, which joins two sequences whose
rows begin with a key of one Int, Rune or String lane. Each left row comes once
for every right row of its key, in the order of both, followed by the right lanes
after the key. Its last argument keeps a left row without a match: a tag then
precedes the right lanes, zero with zeroed lanes or one. The descriptor and entry
name the layout of the result. `nc_rows_match_left_i64_v1`,
`nc_rows_match_right_i64_v1` and `nc_rows_match_i64_v1` take spans of
interleaved Int keys and values on the left, on the right or on both sides.

The `schema-codecs` feature adds the codecs of `std.schema`. They compile
`src/composite/scalars/schema/codec.rs` and the document reader of `std.json`,
as the interpreter does, so every limit and message exists once. A layout is
text, as for `value-text`.

- `nc_schema_read_v1` takes a document, a layout, a revision, what to do (0
  `ingest`, 1 `parse`, 2 `wireVersion`), and the descriptor and entry of the
  result. It returns a block whose only row is a whole Result: the tag, the
  lanes of the record or the version, and the text of the error. Lanes of the
  other case are zero.
- `nc_schema_print_v1` takes a block whose only row is the record, a layout and
  a revision. It returns the lanes of a Result: the owner of the document, the
  owner of the error, and the tag. The owner that does not apply is empty.
- The reader also says whether the allocator refused its block. That, and a
  refused block for the record that is printed, gives `HostAbort` at the codec.
  Other memory has no such answer: if the JSON reader or the document that is
  written gets none, the process aborts, as `run` does. The limits of 8 MiB and
  65,536 values bound what they ask for.
- The reader is recursive, up to the 127 levels that a document may have. The
  deepest one takes about 25 KB more stack than a flat one in the packaged
  launcher, so it fits in the stack of a task.

The `composite-keys` feature adds tables whose key is not one Int, Rune or
String. In the descriptor of a row, bit 16 beside the kind of a lane says that
the next lane belongs to the key too. `nc_rows_find_key_v1`,
`nc_rows_place_key_v1` and `nc_rows_remove_key_v1` take a table, the descriptor
and entry of its layout, and the lanes of a key as the last arguments.
`nc_rows_index_v1`, `nc_rows_count_v1` and `nc_rows_items_v1` build a table from
entries, the frequencies of items, and the sequence of a table's rows; the
layout they take is that of the result. `nc_rows_distinct_v1` keeps the first of
each item. Those with `span` in their name take bare words. In the last argument
of a join, the bits after the first hold the number of lanes of such a key.

The `sorted-values` feature adds `nc_rows_json_v1` (`sorted_v1.rs`), which takes a
table and its layout, as text like that of `value-text`. It returns the JSON that
`sorted_json` in `src/composite/scalars/tables.rs` gives. Tables at any depth are
ordered by all lanes of their key: signed words, false before true, texts by
UTF-8 bytes, and items of a sequence before its length. The fields of a record are
written by name. The depth of the recursion is that of the type.
`nc_rows_sorted_v1` stays for rows of one or two Ints, Runes or Strings.

The `flat-moves` feature adds `nc_rows_swap_v1` and `nc_rows_swap_span_v1`,
which exchange an owned collection with the one in a lane of a block. They
take both owners and return both, also when they refuse. A lane may afterwards
hold the address of a separate allocation, which only the helpers of the same
package can read and release.

`nc_rows_reorder_v1` takes a sequence and puts its rows in a given order without
copying what they hold. Every package has it.

The `text-extend` feature adds `nc_utf8_extend_v1`, the same for text. An owner
of text has the allocation of an owner of bytes, and `nc_utf8_release_v1` frees
it.

The `rows-grow` feature adds `nc_rows_grow_v1`, which adds zeroed rows to a
sequence that it takes. `nc_rows_set_text_v1` then reads the place of its lane,
in words, from its last two arguments.

The `from-runes` feature adds `nc_rows_from_runes_v1`, which returns the text
made of a sequence of runes as an independent owner.

The `bytes-join` feature adds `nc_rows_join_bytes_v1`, which returns the Bytes
of a sequence, one after the other, as an independent owner with one
allocation.

The `bytes-pack` feature adds `nc_rows_from_bytes_v1`, which returns the
`Seq U8` with one row for each byte of Bytes, and `nc_rows_to_bytes_v1`, the
inverse. Each result is an independent owner with one allocation.

The `timestamp-values` feature adds tag 19 for `Timestamp`, one word that holds
signed nanoseconds since 1970, in arguments and results.

The `duration-values` feature adds tag 35 for `Duration`, one word that holds
signed nanoseconds, in arguments and results, and tag 36 for `Instant` in
results. An instant prints without its time, and is refused as an argument.

The `named-extents` feature adds layout tag 32: an Int vector in an argument
and the name of its extent. The launcher compares the lengths of vectors that
share a name before it decodes any argument, and names the lengths in messages.

The `flat-dense` feature adds layout tag 33 for a rank-one array of any other
element in an argument: its extent (tag 24 or 32), then the layout that a `Seq`
of the element has. The launcher checks the length before any element,
and refuses more than 16,777,216 after the last one, as for an Int vector. A
result has the plain layout of the `Seq`.

The `array-bounds` feature adds arrays whose items are Ints with bounds, such as
`U8` or `Int[0..9]`, in arguments. Instead of the layout of a `Seq`, tag 33 then
has the layout of one item: tag 28 with the name of its type, and tag 23 with the
bounds. The words are those of the same array of Int. The launcher compares each
item as it compares a scalar argument, after the lengths that `tessera run`
checks first. The feature also covers the inputs of array programs (`TSLAUN02`).

The `flat-shapes` feature adds arrays of rank two to eight, with tag 33 in
arguments and results: an extent (tag 24 or 32) for each axis, then the layout of
a `Seq` of the element, which may also be Int. The first tag that is not an
extent is the storage. The lanes are those of the cells in row-major order, then
a word for each extent. The launcher checks the shape as `tessera run` does, axis
by axis, and reports an earlier bad element first. In a result every extent is
unknown (tag 24 without a number), because the kernel has compared the declared
ones. The launcher refuses extents that do not count the cells.

A failure of such an array can report up to 16 integers. Site detail 9 marks a
message that holds the character U+0001 for each of them, in order. A failure
record has 18 words: the site, the number of lanes and the lanes. A launcher
without the feature reserves four, so a build also requires it for any kernel
with such a site, whether or not an array is an argument or a result.

Site detail 11 marks a failure whose message a helper of the runtime makes. Its
two lanes are the address and the length of UTF-8 text, which follows the
message of the site. Nobody owns or frees this text, so what a failing program
releases on its way out cannot include it. The launcher refuses text that is not
UTF-8, and an address of zero with a length.

The `io-error-sets` feature lets the entry return an error set with an `IOError`
inside. The provider payload then has 2 where 1 marks a bare `IOError`.

The distribution builder uses the locked manifest in `runtime/native_cpu`
to compile a static launcher archive with the same JSON parser as stock.
It then partially links the archive, retaining `main` and the approved
text, Unicode, snapshot and flat collection helpers referenced by generated kernels:

```sh
cargo rustc --release --locked -j4 --manifest-path runtime/native_cpu/Cargo.toml \
  --target x86_64-unknown-linux-gnu --target-dir "$stage/launcher-target" \
  -- -Crelocation-model=pic -Ctarget-cpu=x86-64
cc -r -Wl,--gc-sections,-u,main \
  $ROOTS \
  -o launcher-v1.o "$stage/launcher-target/x86_64-unknown-linux-gnu/release/libtessera_native_launcher.a"
strip --strip-debug launcher-v1.o
```

`ROOTS` is the list of `-u` arguments in `runtime/native_cpu/build_launcher.rs`,
one for each helper that generated code may call.

Ship the relocatable object, not the intermediate archive. It contains the
Rust code and the needed standard-library objects, but uses the normal Linux
C startup, libc and toolchain unwind libraries when linked by `cc`. Associate
the launcher with its distribution compiler/runtime identity like other
runtime objects. It has no CUDA, Rust compiler or Cargo dependency at
application build or runtime.

The native build driver selects the launcher metadata from the checked
entry plan. The scalar callback is `(Verified, FunctionId, Launcher)` and the
array/vector callback is `(Verified, Launcher)`. Both callbacks receive the
verified module for object emission plus the matching `Launcher`.
`Launcher::object()` returns the metadata object, `metadata.o`, without an
assembler. Link the kernel, `metadata.o` and the distributed `launcher-v1.o`
with the existing object linker.
There is no generated Rust/C code at application build:

```sh
cc kernel.o metadata.o launcher-v1.o -o application
```

Append `-lm` when `kernel.o` imports `exp`, `expf`, `logf` or `hypot`. `--linker builtin` does
the same from an image, without `cc`; see
[the runtime package](../../notes/language/native-runtime-package.md#launcher-images).
Pass `-Wl,--gc-sections` to leave out the
[launcher forms](../../notes/language/native-runtime-package.md#launcher-forms)
that the metadata object does not name.
Use one generated module and exactly one metadata object per executable.
The unchanged scalar `TSLAUN01` table and tail-jump shim still work with
this launcher. `TSLAUNT1` adds a UTF-8 tag and an optional diagnostic for
unsupported memory contracts. It uses the same tail jump, passing text
as two words (address and byte length) and a text result as one independent
owner released before publishing output. Text builds require the verified
package's `text` feature. `TSLAUN02` describes array/vector inputs, the result slot,
ordered input, guard and kernel stages, and diagnostics. Its shim consumes
one function ID before forwarding the remaining words to the unchanged
private ABI. Neither table uses Rust layout. Link a table only with the
kernel object it was emitted for; objects and tables are trusted compiler
outputs.

The launcher binds input extents with the same code as stock Rust. It admits
each input when its plan slot is reached, runs guards and allocates each
private output only after predecessors succeed, and retains operand roots
through each call. Filtering propagates only the initialized prefix. Matrix
products use the bound batch/row/depth/column dimensions; swaps materialize
a canonical output. A matrix product first tries the stock kernels, which are
already in the launcher: for integers when the largest magnitudes prove that no
product or sum can overflow, for reals when every resulting cell is finite.
Otherwise the emitted kernel runs and finds the first failure. Checked failures validate the site and logical lane
against the selected stage and reconstruct the stock diagnostic, including
helper origins. Matrix lanes distinguish product from accumulation failures
through their site IDs; stock matrix diagnostics omit the cell number.
Invalid status, lane or site values are infrastructure failures.

The `f32-math` feature adds the index count 3 of a `Layout` failure site. It
marks a bad token ID, which is a `bounds` failure without an index. The launcher
images of such a package also supply `expf` and `logf`. A program that imports
either function needs it.

The `entry-axes` feature adds view axis 4 and product factor 3 of a `Reshape`
stage. Each is followed by the name of a dimension of the entry signature,
whose value the launcher has bound before the first stage. A program needs it
if it reshapes to a dimension that no earlier slot has as a whole axis, such as
`b` in `Vec F32 b*c`. An unknown name is a protocol error.

The `array-bounds` feature adds kind 4 to the header of `TSLAUN02`, for ranked
inputs of which at least one has items with bounds. The shapes are then followed
by a flag for each input and, if it is 1, the first and the last Int as signed
64-bit words. The launcher compares the items when it admits the input, with the
code and the message of `tessera run`. A program without such an input keeps kind
0. Kernels do not use the bounds.

The `array-maps` feature adds stage tags 21 (`Each`) and 22 (`Stack`). They delimit the body of `map` or
`mapRows`. `Each` names its source slot and its closing stage, the result axes
for a source without items, and optionally the same body lifted over a block of
items. Intervals must nest. A lifted stage has blank diagnostics: if one fails,
its block runs again through the ordinary stages, one item at a time. With
`TESSERA_NATIVE_ARRAY_STATS=1`, `native-array-maps blocks=N reruns=M` counts
the lifted blocks and the maps that fell back.

The `nested-results` feature adds a `TEXT` section after `FLDS`. It has the text
before each published value and after the last one, for a result with a tuple or
a record inside. The name of such a value is its path, such as `result.0.total`.

## When arrays are freed

The launcher of an array program frees the cells of an array after the last
stage that reads them. It works this out from the stages before the first one
runs (`launcher_lifetimes.rs`). The input goes by the same rule: all inputs are
ranges of one array, and its text is freed once it is parsed. Shapes are kept
apart and stay, for guards, extents and messages.

These live longer:

- published fields, until they are printed;
- a field with an `ensures` clause, and the input if there is any such clause;
- an array as long as any view into it: an alias, `flatten`, `reshape`, `take` or
  a slice without a copy;
- all results of one kernel, until the last stage that picks one of them;
- what the body of a map reads, until the map ends, because a block of items
  that fails runs again one item at a time.

A freed array is gone. A stage that reads it by mistake stops the program with an
internal error and cannot use other cells. `TESSERA_NATIVE_ARRAY_STATS=1` prints
to stderr, after success, how many arrays were allocated and freed, and the bytes
of all arrays with the input: `peak_bytes` at most between two stages, and
`retained_bytes` at the end. Scratch buffers inside a kernel are not counted in
the bytes.

## Execution profile

`application [INPUT|-] [--dims m=2,n=3] [--json]` uses stock UTF-8
whitespace-separated input from a file or stdin, or a JSON argument array
if any argument is a `String`. JSON escapes (including `\u0000`) and
Unicode scalar decoding follow the stock interpreter. `--dims` applies to ranked
arrays only. Scalars check arity before values; arrays parse the entire
input before shape binding and apply finite-value checks at input admission.
Results use stock scalar and dense formatting, including `[]` for any empty
array, and publish stdout only after success. A result of several values is
listed in an optional trailing `FLDS` section of `TSLAUN02` (after any `FUSE`
section) as `(name, slot)` pairs in the order of printing; the first pair must repeat
the header's result slot and label. Names must be distinct and non-empty,
slots must be materialized (not internal to a fused region), and every field
is kept until it is printed. The launcher formats all fields only after the
last stage succeeds; a checked failure in any stage, including a later
helper call, publishes none of them. Failure exits 1, with a plain
diagnostic or one structured failure on stderr. The old 1 MiB byte cap has
been removed; ranked arrays still observe stock shape/resource limits,
including limits on nonzero extents of empty shapes.

`--max-memory=N` on scalars charges the stock scalar slot table and argument
vector in `memory_units`, after parsing and before execution. For admitted
text plans it also charges decoded string payloads by byte length; plans
with operations outside the stock execution contract retain the stock
refusal. The allocation-free scalar subset has no later logical allocations. For arrays
and vectors, `--max-memory`, `--max-work`, and `--require-termination`
return the same structured admission refusal as stock.

Limits of the pure launcher:

- Scalar and array operation support is bounded by their checked native
  lowering. The result of arrays and vectors has at most 64 arrays or numbers,
  in records and tuples of any depth. Arrays require homogeneous numeric
  inputs and rank at most eight. The items of an input may have bounds. F64 `exp` (dense or after a reduction)
  is admitted and calls the C library `exp` that the interpreter's
  `f64::exp` binds, so its executable links `libm`; F32 `exp`
  and `sign` refuse. `sqrt` is admitted for F64 and F32. `einsum` is admitted for every element type;
  `softmax` and `layerNorm` for F64 and F32; `attention` for F64 only;
  `causalSoftmax` and `crossEntropy` for F32, their only type. `grad` is admitted
  through every operation in the [reverse profile](../../notes/language/native-cpu-views.md#reverse-passes).
  F32 `embedding` gathers weight rows for a vector
  of F32 token IDs. The result extent is bounded first; then every ID is
  checked in order, including for zero-width rows, and a fractional,
  negative or too-large ID fails as `bounds`. Integer vectors support every stage the language has: filters,
  maps, windows, scans, products, indexed sums, frequency tables, ordering,
  checked `take` prefix views, and F64 arithmetic and sums over them. A
  vector input may have a fixed length and an element range such as `Int[0..255]`;
  the launcher checks length, then range, before any stage.
  Top-level `requires`/`ensures` clauses on integer vectors are checked by
  the launcher with the interpreter's own predicates
  (`src/contract_rules.rs`): preconditions after input admission and before
  any stage, then promises on published fields, in declaration order,
  before anything is published. Each failure reports the interpreter's
  class, operation, message, counts and span. Helper-scoped clauses, rank
  properties and real-valued targets refuse. Text supports Unicode
  scalar length, root-locale Unicode lowercase using the interpreter's pinned
  ICU data, scalar slicing with static offsets, byte slicing with an explicit
  checked result branch, and split followed by a field count. Lowercase
  intermediates are owned and released on normal and checked-failure exits.
  General JSON values, materialized split sequences, structured results,
  callbacks and effects still refuse
  before code generation. Empty scalar input succeeds
  for zero-argument entries, and NUL is preserved and rejected in a numeric
  word.
- Array stage action 19 runs a kernel whose private buffers and trailing
  extents are listed in the metadata as shape witnesses. The launcher checks
  the listed shape conditions in order, then passes the retained operands,
  one fresh zeroed allocation per buffer, and the extents. The first buffers
  are results; the rest are scratch and are dropped. Action 20 publishes
  another result of an earlier action-19 stage. The decoder rejects a stage
  that names a later slot, or one hidden inside a fused region. In integer
  vector programs an extent can also be a window count or a bounded prefix
  length, and the metadata says whether result cells hold integers, binary64
  values or key/count rows, whether the kernel returns a row count, and how
  many indices each failure names. Actions 11 and 17 are retired.
- Scalar `--max-work` and `--require-termination` are still unsupported;
  this launcher does not implement the stock scalar source-step meter.
- Private metadata is capped at 4 MiB. Ordinary fallible staging allocation
  refusal reports infrastructure failure; process-wide allocator abort is
  outside the checked contract. Native executable input uses stock Rust
  ingress allocation behavior, without a separate byte quota.
- Interactive tracing and the CLI's terminal decoration are outside the
  executable profile.

### Ordered streams, file reads and arguments

An explicit native backend can package a supported ordered entry with
`--native-effects`. The distribution advertises `ordered-values-v18` and carries
the separately verified `native-provider-v1` launcher. A program that uses
[sockets](#sockets-and-http) gets `native-network-v1` instead. Pure builds still
select `native-launcher-v1`; their wire formats and command options are
unchanged.

A build that needs a missing feature is refused before it writes a dump or an
executable. Independently of features, a requirement must carry the compiler's
exact build ID, so a package from another Tessera build is refused.

```sh
target/debug/tessera build "$stage/ordered.tes" --backend llvm \
  --native-effects --runtime-dir "$stage/runtime" \
  --runtime-requirement "$stage/requirement.json" \
  --dependency-inventory -o "$stage/ordered"
"$stage/ordered" --stdout --stderr < "$stage/input.txt"
"$stage/reader" --stdout --fs-root=/srv/data --read=orders.csv < "$stage/input.txt"
"$stage/tool" --stdout --args -- first "second word"
```

The inventory identifies the launcher and required `host_effects`. The
runtime binds only the explicitly granted streams, files and arguments. It
opens the root, checks missing providers, then opens input, unless the entry
takes none and no input file is named. It intersects the grants
with the compiled package ceilings and preserves committed writes up to a
checked failure. Modeled errors remain `Result` values; a returned `Err` or
an unmodeled failure uses the production diagnostic and source spans.

File authority follows `tessera run`, including its flag diagnostics:

- `--read=NAME` grants one exact key under `--fs-root=DIR`. The key must also
  appear in every reachable package's `reads`. Any other key is `Denied`
  before the path is examined.
- The open resolves beneath the root without following symbolic links or
  crossing mounts. Empty, `.` and `..` components, absolute paths, hard-linked
  files and anything other than a regular file are `Denied`. The kernel
  requirement is the same as for the interpreter's directory provider.
- `withFile` joins and releases its handle once: after the callback, on its
  `Err`, and when a checked failure unwinds. Nested scopes close inside out.
  A cleanup failure never replaces an earlier failure.
- `streamFile` opens on the first pull and closes before `takeUpTo` or
  `countUtf8Words` returns. Canceling or taking zero chunks opens nothing.
- `countUtf8Words` checks its limits before it opens the file. It compiles the
  same source as the interpreter and stock programs (`streams/words.rs`, with
  the names that file imports in `launcher_words.rs`), and copies the counts
  once into the rows of the `Map`. It keeps one chunk, one word and the counts,
  never the whole file. Malformed text or a file over the size limit is an
  `IOError`, also after a word exceeded its own limit.
  A program that counts no words has no counter with the system linker or
  mold. The builtin linker keeps it in every program with host effects.
- `readText` and `tryReadText` check the grant, then the limit (8 MiB if none is
  given), then open. They decode while they read, so the first malformed byte
  or the limit fails, whichever comes first in the file. `InvalidUtf8` counts
  from the start of the file. The buffer of the read becomes the `String`
  without a copy; a read that fails keeps nothing of it.
- A key is a `String` or a `Path`.
- `--write=NAME` grants `replaceFileAtomic` for one exact key, which must also
  appear in every reachable package's `writes`. It does not grant reading, and
  a read grant does not grant writing.
- `replaceFileAtomic` checks the grant, then the name, then whether the file
  system can do it, and creates nothing before that. It compiles the same
  source as the interpreter and stock programs (`directory_provider/atomic.rs`):
  a staging file, an fsync of it, a rename, and an fsync of the root. The
  contents are borrowed from the program, not copied. In a program that
  contains this operation, a name that starts with `.7317-` is `Denied` for
  every operation from the start.
- A replacement is one provider call. No other task runs during it and a
  cancellation cannot stop it halfway; one that was made is not taken back.

Arguments also follow `tessera run`. `--args` grants the words after the first
`--`; words without the grant are an error. `cli.args` returns them in order,
also when they are empty or not valid UTF-8, and `cli.decode` returns
`InvalidText` for one that is not. Inside the program a native string is stored
as text: UTF-8 is itself, and other bytes are a NUL, which no process argument
contains, and hexadecimal digits. The form is injective, so equality is exact.
A `Path` has the same form, so `path.fromNative` does nothing. A program can
make a `Path` from text that starts with a NUL, so `path.fromText` writes such a
text in hexadecimal too. The launcher decodes the name before it looks for the
grant. Neither form is ever shown: an entry result that holds a native string
or a `Path` is refused, and so is a `Path` argument.

`--clock-wall` binds and grants the system's wall clock for `wallNow`. The
reading comes from `src/modules/wall_clock.rs`, which the interpreter and stock
programs also use: nanoseconds as the system reports them, negative before
1970, and a checked `arithmetic` failure outside a signed 64-bit integer.
Without the flag, a program that may read the clock fails before it reads its
input. If the package does not grant `wall_clock`, the call itself is `Denied`.

`--clock-monotonic` grants `monotonicNow`, and `--timer` grants `sleep` and
`sleepUntil`. Both come from `src/modules/monotonic_clock.rs`, which the
interpreter and stock programs also use. An `Instant` is the nanoseconds since
the first reading, so a sleep until an instant reads the clock too, without its
grant. Without tasks a sleep blocks the process. It never ends early.

- One provider serves all clocks, so any of the three flags binds every one. A
  call without its own flag is then `Denied`, before its argument is checked.
- With tasks, a sleep lets other tasks run; see above.
- `formatTimestamp` is refused.

The payload lists the providers that the program needs, in the order of the
steps that first need them, and what preflight reports without each. Preflight
looks at one step after the other. So a launch without several of them reports
the first in the list, and no table for every set of them is needed.

### Standard input

`std.io.readText` and `readBytes` read standard input up to its end. `--stdin`
binds and grants it. The arguments of the entry then come from a file, because
nothing else may read standard input. An entry without parameters needs no file.

- The helpers `nc_stdin_text_v1` and `nc_stdin_bytes_v1` (`stdin_v1.rs`) pass the
  address of the read through `dispatch`, as the transport `ADDED`. A launcher
  has the code of the read only for programs that call them. Limits, UTF-8 and
  errors are those of `src/modules/bounded_read.rs`, which `tessera run` uses.
- There is no buffer: a read that is refused at its limit leaves the rest, after
  one more byte, for the next one.
- A read blocks the process. No other task runs meanwhile, and a deadline does
  not end it, as in `tessera run`. In a program that handles signals, a signal
  that cancels the task ends it, and so does a request to stop if the read is
  part of `next` in a serve loop. What was read until then is lost. If the read
  has its result already, the loop still gets it.
- A task needs the right `io.stdin`, and a package with `[grants]` must have
  `stdin = true`. Otherwise the read gives `Denied`.
- The feature is `host-stdin-v1`.

### Environment

`std.env.get` reads one name. `--env=NAME` grants it, and can be repeated. Each
package with `[grants]` must list the name in `env`, and a task needs the right
`env.get`. Otherwise the result is `Denied`. A name that is not set gives
`Ok(None)`, and an empty value `Ok(Some(…))`.

- `nc_env_get_v1` (`environment_v1.rs`) passes the address of the lookup through
  `dispatch`, as a read of standard input does.
- A value has the text form of an argument (see above), so bytes that are not
  UTF-8 stay as they are until `decode` refuses them.
- The names of the packages end the payload, before the limits of sockets. They
  are one text, with `=A=B=` and a NUL for each package. The compiler leaves out
  names with `=` or a NUL, which no launch can grant.
- The feature is `host-env-v1`.

### Plain file writes

`std.fs.writeText` and `tryWriteText` create a file or truncate one, through the
provider of `tessera run` (`DirectoryProvider::write_native_text`). `--write=NAME`
and every package with `[grants]` must name the file, and a task needs the right
`fs.write`. This write is not atomic and does not sync.

- `nc_fs_write_text_v1` (`file_writes_v1.rs`) passes the address of the write
  through `dispatch`. That returns an owner too, which this helper drops.
- An error of `writeText` stops the program at its call (`Op::aborts`), and
  `tryWriteText` returns it.
- The feature is `host-writes-v1`.

`std.fs.rename` and `tryRename` rename an entry of the root itself, through
`DirectoryProvider::rename_native`. Both names need the grant for writing, and a
task the right `fs.rename`. `nc_fs_rename_v1` works as the helper above. The
payload has one byte for the two names, with a bit for each that is a Path. The
feature is `host-rename-v1`.

### System seeds

`std.random.systemSeed` makes a key from eight bytes of the system, with the
version of the crate `getrandom` that `tessera run` uses. `--random-system` and
every package with `[grants]` must allow it (`random_system = true`), and a task
needs the right `random.system`. Otherwise the result is `Err(Denied)`, and
`Err(Unavailable)` if the system gives no bytes.

- `nc_random_system_v1` (`system_seed_v1.rs`) passes the address of the operation
  through `dispatch` and returns the bytes of a key (`random_keys.rs`).
- A `RandomError` is an interned I/O failure whose step is a `systemSeed`, so it is
  kept, compared and shown as an `IOError` is. Reports of the entry leave out where
  it came from (`Host::is_io`), as `run` does.
- `seedKey` asks `nc_random_refused_v1` why there is no key. In a program without
  `systemSeed` there always is one, so it only checks the tag.
- The feature is `system-seed-v1`.

### Text of paths

`std.path.join` and `display` need the bytes of a path, and only the launcher
knows the text form of one that is not UTF-8 (see above). `nc_path_join_v1` and
`nc_path_display_v1` (`paths_v1.rs`) pass their address through `dispatch`. They
use no file, so they need no flag, grant or right. A child that starts with `/`
gives `Err(RootedChild)`. The feature is `path-text-v1`.

### Sockets and HTTP

The operations of `std.net` and `std.http` run the same sources as in the
interpreter and stock programs (`src/modules/network.rs`, `network_state.rs`,
`http.rs`, `network_client.rs`). `launcher_network.rs` connects them.

- `--network` binds the loopback transport. `--net-listen=ADDR` and
  `--net-connect=tcp,IP,ADDR` each grant one address, which must also appear in
  every reachable package's `net_listen` or `net_connect`. The flags and their
  diagnostics are those of a stock program (`network_grants.rs`); `tessera run`
  has none, and only an embedding binds a transport there. Without `--network`,
  the program fails before it reads its input. A missing grant gives `Denied`.
- `--net-host=NAME,IP` gives a name an address. No other names exist, so
  `resolve` never waits. `--net-resolve=NAME,PORT` grants the lookup, and
  `--net-connect=http,NAME,ADDR` the connection of an `http.get`. Manifests limit
  both, as `net_resolve` and `net_connect`. There is no TLS: an `https` URL gives
  an error, and nothing is sent.
- `http.get` needs the right `net.connect`, and `net.resolve` if the URL or a
  redirect has a name. The second is checked when it comes to that.
- A task needs the right `net.listen`, `net.connect` or `net.stream`. It alone
  can use its sockets, and they close when it ends or is cancelled, or when the
  scope closes that it was in.
- The number of a socket is never used again, so an old handle gives `NotFound`,
  also when there are new sockets. A program has at most 64 at a time.
- A call that waits for a socket gives `TimedOut` after 2 s. Other tasks run
  meanwhile, by the rules in
  [expansion.md](../../notes/language/expansion.md#waiting-for-sockets). `connect`,
  also that of an `http.get`, and a program without tasks block instead.
- The wait is a sleep that ends early. Its timer is when the operation gives up,
  and the same operation is then attempted again. `Invocation::wait_until` is
  the only place where the scheduler blocks: it polls the sockets that tasks
  wait for. It may return early for any reason, because `Runtime::admit` looks
  at the clock and at the tasks again.
- Ctrl-C and SIGTERM end the process at once, also during a call. In a program
  with a [bracket](#brackets-and-signals) or a [serve loop](#serve-loops), they end
  a wait to accept, read, receive or get, but not one to write. In a loop, the
  first one ends only waits of `next`. What has arrived is never lost: the signal is
  only looked at before an attempt.

The code is in a launcher of its own, `native-network-v1`, which has everything
that `native-provider-v1` has. The compiler selects it for a program that uses
sockets. In one shared launcher, constants, relocations and unwinding tables of
the socket code would stay in every program with effects: 9 KB with the system
linker and 32 KB with the builtin one.

Against `96780316c`, a program without sockets grew by 104 bytes with the system
linker when sockets came (`bn-19f2`). With the builtin one, a program without
effects grew by 120 bytes and one with effects shrank by 8,088.

Letting tasks wait for sockets (`bn-3sz2x`) made a program with sockets 28 to 32 KB
larger, against `efd03d7c7`. With the system linker, one with effects and no
sockets grew by 1.0 KB, or by 5.1 KB with tasks and LLVM. With the builtin one it
shrank by 11 to 15 KB. A program without effects did not change.

With `resolve` and `http.get` (`bn-19f2`), against `b27b26cca`, a program with
sockets and neither of them grew by 5 to 6 KB with the system linker and by 22 to
27 KB with the builtin one. None of the code or tables for host names is in it,
which `native_network.rs` checks. A program without sockets did not change. The
two operations are groups of their own in `build_pieces.rs`: as one group, a
program with only `resolve` would be 171 KB larger.

An entry with effects uses the same general value profile as an entry without
them. Variants, `Result`, `Option`, `String`, records, tuples and flat
collections cross effects, joins and the entry boundary, and the entry may return
a `Result` of any of these. `requires` and `ensures` clauses run in source
order around the effects. The provider adds two kinds of value:

- `IOError` is a word that names an interned failure. A failure is its error
  and the places that reported it, so a loop that fails often interns no more.
  The low half of the word stands for the error alone (`io_errors.rs`), and
  equality reads only that, so a collection can hold and compare errors. The
  failures live until the invocation ends. A run that makes more of them than a
  half can count stops with `resource_limit`. An `InvalidUtf8` at another offset
  is another error, so a program that reads many malformed files keeps about 200
  bytes for each offset and place.
- A file stream is its path, its chunk size and the number of the `streamFile`
  that made it. It holds no open file, and its path is a text like any other, so
  a stream that nothing reads ends with the turn of the loop that made it. The
  provider keeps nothing for it. It checks the chunk size at `streamFile`, and
  the right of the task, the grant and the path at the first pull, as `run` does. The `Seq U8s` that
  `takeUpTo` returns is an owner of rows like any other.

**Release rule.** An owner made in an iteration ends with it unless the next
state or the result of the loop takes it. Copies at joins and the release on
every edge, including a failing one, enforce this, and the storage verifier
checks it. Printing, reads, `withFile`, file streams, `cli.args` and
`cli.decode` may therefore repeat, inside `loopFuel`, folds and `iterate`. Each
reading of a stream closes its file before it returns, so at most one is open at
a time, however many a loop reads. The checker refuses to use a stream twice.

This profile admits `print`, `tryPrint`, `printOrFail`, `printError`,
`withFile`, `readUpTo`, `readBytes`, `tryReadBytes`, `readText`, `tryReadText`,
`streamFile`, `takeUpTo`, `countUtf8Words` and `cancelStream`, `cli.args` and `cli.decode`,
`path.fromText` and `path.fromNative`, `replaceFileAtomic`, and `std.time`
without `formatTimestamp`, and what the sections above name. `openFile`, stream transforms, other host capabilities, fusion, snapshots and execution limits are
refused. An entry that uses tasks
admits fewer of these; see above. When the entry returns an error set
whose member holds one `IOError`, the report names where that error came from,
as `run` does.

The entry uses the v1 native call frame, with the invocation context as a last
hidden argument. Its metadata is `TSLAUNE2`: the number of typed slots, the
provider payload, then the flat metadata of an entry without effects.
Application compilation still needs only the selected native emitter and
system C/ELF tools.

## Verification

Both emitters can be tested against real stock executables on a CPU-only
machine with the LLVM helper and a GNU/Linux assembler/linker:

```sh
CUDA_VISIBLE_DEVICES= cargo build --locked --no-default-features \
  --features native-cranelift -j4 --bin tessera
CARGO_PROFILE_DEV_DEBUG=0 CUDA_VISIBLE_DEVICES= cargo test --locked \
  --no-default-features --features native-cranelift -j4 --test native_cli
TESSERA_STOCK_EXE="$PWD/target/debug/tessera" CUDA_VISIBLE_DEVICES= \
  cargo test --locked --no-default-features --features native-cranelift -j4 \
  --lib native_ssa::launcher::tests
```

`native_cli` stages a real distribution and restricts `PATH` to system
tools for each application build and run. It exercises both emitters,
stock comparisons, and deterministic refusals. The launcher unit tests
compile the distribution launcher once before assembling metadata and
linking each kernel. With
`TESSERA_STOCK_EXE` it compares status, stdout and stderr against real stock
execution for both scalar and array/vector entries. Without it, the scalar
executables are still compared against the production Rust interpreter
in-process.
