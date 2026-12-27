# Concurrency, integration and evolution

Design constraints for `bn-2ddb`, `bn-3huq`, `bn-2zbh`, `bn-3ske` and
`bn-61d0`. These proposals reserve room for later features while keeping
the first package and CPU implementation small.

## Concurrency

The CPU interpreter exposes two interfaces. `parMap` schedules independent
**pure** calls and returns results in input order. It reports the earliest
logical failure, even when a later worker finishes first. A reduction requiring
left-to-right checked semantics cannot silently become a tree. For example
`[Int.max,1,-1]` fails in a left fold but a regrouping could succeed.
Allow tree reduction only with proved relevant laws or an explicit policy
specifying the alternative rounding and failure behavior.

`parSum` implements checked integer addition without changing that rule.
It computes each partition's total and minimum and maximum prefixes in
widened exact arithmetic. In input order, add the incoming accumulator to
both extrema and check that they fit. If so, all of that partition's
original prefixes fit; otherwise replay that partition left to right to
locate the first overflow. For `[Int.max,1,-1]` this still reports index `1`
(zero-based). This validation does not justify a floating-point tree:
widening alone cannot preserve intermediate rounding. For example, the
ordered floating sum of `[1e16,-1e16,1]` is `1`; adding the last two
elements first produces `0`.

Structured task scopes own child tasks. Each child inherits at most the
parent's delegated capability set, receives a stable spawn path and has one
join owner. No detached tasks in the initial design. A scope returns only
after all children finish and owned resources close. A child `Err` is an
ordinary value for `join`; a checked failure requests sibling cancellation.
The enclosing scope propagates the first observed non-cancellation failure
and attaches subsequent failures in spawn order. Concurrent failure order
can vary with scheduling. Record which task won; do not claim sequential
equivalence for a race.

The CPU scalar interpreter supports `std.task`:

```tessera
use std.task as task

work(unit) : Unit → Option Int ←
  child ← task.spawn(unit ↦ 6 × 7, [])
  task.join(child)

main() : () → Option Int ← task.scope(work)
```

`scope` runs a callback with `Unit` and owns its children. `spawn` queues a
callback, taking a list of capability names to delegate. The list can only
reduce the parent's rights; file keys and launcher/package grants still
apply. `join` consumes a ticket once and returns `Some(value)` or `None`
if the child was cancelled. `cancel` requests cancellation without consuming
the ticket. Scope exit finishes any unjoined task; a checked failure cancels
remaining work. A returned `Err` is an ordinary child value. The interpreter
starts ready tasks in spawn order at `yield`, a waiting `join`, or scope exit,
and does not interrupt pure operations between scheduling points.

A scope can start any number of tasks, but it has at most 256 at a time. The
next `spawn` is then a checked failure. A task counts until it has ended and
has been joined. If the program never reads its ticket, as in
`_ ← task.spawn(...)`, it counts only until it has ended. `cancel` reads the
ticket, so join a task that you have cancelled. To limit how many run at once,
use `mapConcurrent`, or start a fixed number of tasks that each run a loop.

A scope inside another scope or a group holds up all tasks outside it until it
ends, also while it only waits (bn-79tl9). So does a group such as `both`, if the
function that was given to `scope` calls it itself. A group in a child task does
not. To run two loops side by side, give both to `both`, and open no scope in
them that waits for long.

```tessera
serve(listener) ←
  taskScope(scope ↦ runWorkers(scope, listener, 4, 16))
```

`runWorkers` is an application helper: four workers, one bounded queue
of capacity 16. A producer awaits capacity **before** accepting another
request. Move each connection to one worker. With four busy workers and
16 waiting connections the next accept pauses. Completed requests may
finish out of order; tag them by request ID. Where a protocol requires
ordered replies, serialize per connection and bound the reorder buffer.
Avoid spawning an unbounded task per request.

* FIFO channels preserve committed send order. A full queue suspends a
  sender. A closed sender set lets readers drain, then returns end. Losing
  every receiver wakes senders with their undelivered value. Concurrent
  sends are ordered by the scheduler, never by a memory address.
* [Cancellation](#cancellation-points) is cooperative and happens only
  while a task waits.
* A handoff commits once or returns ownership; cancellation cannot discard
  a moved handle. A timed race cancels and joins losers, including
  cleanup. Match concurrent readiness by a recorded choice.
* On listener shutdown stop intake, close the producer, drain or cancel
  under a stated deadline, join workers and release the listener. Retain
  outstanding buffers until native completion. Hard process termination
  has no cleanup guarantee.

Run with capacity one: producer sends A, blocks on B, consumer takes A,
producer resumes, closes, consumer gets B then end. Cancel the consumer
before the first take: producer must recover B and the channel owner
must dispose of A. A pair of tasks waiting on each other's empty channels
with no pending event is a simulated deadlock. The [virtual scheduler](systems.md#deterministic-simulation)
records task paths, handoffs and timer decisions. No promise of identical
interleaving on a native host.

In the scalar interpreter, `task.channel(capacity, sample)` returns
`sender` and `receiver` fields. The sample determines the message type.
`task.send(sender, value)` first compares the value with that type: a
`Vec Int _` of another length than the sample `[0, 0]` fails with the class
`Precondition`. Then it waits for capacity, returns `Ok(())`
on commitment, and returns `Err(value)` when the endpoint closes before
commitment. `task.receive(receiver)` waits for a message and returns
`Some(value)`, or `None` once it reaches the end. `task.closeSend(sender)`
lets receivers drain the backlog. `task.closeReceive(receiver)` drops
buffered messages and wakes blocked senders. Capturing a receiver directly
in a spawned callback assigns that receiver to the child. Its cancellation
or exit closes reception. The owning scope closes remaining channels on
exit. Endpoint references cannot escape the scope.

Place potentially blocking operations in the scope body or directly in
a spawned callback's statement list (including its final expression).
A blocked child retries only the pending send or receive when it wakes.
If no child can make progress, the scope reports a checked failure and
cancels its parked work. Use `task.fileChannel(capacity)` for owned read
handles, `task.openFile(path)` to acquire one, and `task.readFile(file,
count)` to read it. Sending transfers the handle: after the call completes,
use the received handle or the `Err` payload, never the original alias.
Closing reception joins and releases queued files. The scope joins
outstanding work and releases other owned files in reverse acquisition
order. The file loan from `withFile` cannot be moved or captured by `spawn`.
The [virtual scheduler](systems.md#virtual-task-scheduling) can run these
scopes and replay their dispatch choices. Use `virtual-monotonic/1` for
sleep and deadlines. Scalar replay artifacts still exclude task scopes.

The CPU interpreter exposes absolute monotonic deadlines to scope owners:

* `joinUntil(ticket, deadline)` consumes the ticket whether it joins a
  completed child or cancels and joins it at the deadline.
* `receiveUntil(receiver, deadline)` distinguishes an expired wait from
  the end of a drained queue. Waiting does not own or cancel producers.
* `drainUntil(receiver, deadline)` closes sends, collects the bounded
  backlog in committed order up to the deadline, and closes reception.
  Blocked producers recover their unsent values. Drain handles ordinary
  data; use `receiveUntil` for individual file handle transfers.

These calls return `⟨value, timedOut, tied⟩`. `tied` records observing both
alternatives ready at the deadline tick for `inspect` and callers.
Join and receive prefer the ready outcome; draining prefers the deadline
when there is still buffered work. The current interpreter switches at a
child's direct `yield()` or blocking channel operation. The clock is checked
after each turn; a synchronous provider call or an uninterruptible pure
operation may finish after the deadline, but a late result does not win.
Timed runs require both monotonic
clock and timer grants. Serialize requests or responses that share a
connection through one FIFO; use separate bounded queues for independent
connections.

### Cancellation points

**A task can be cancelled before it starts and while it waits, and at no
other time.** `tessera run`, simulations and native builds all follow this
rule for the programs they accept. A task waits:

* in `sleep` and `yield`;
* in a `send` or `receive` that is blocked;
* while it joins a child or a group;
* when it leaves a scope that has unfinished children;
* [for a socket](#waiting-for-sockets), if the task is in a scope or a group;
* before each call of `next` in [`task.serve`](#loops-that-run-until-the-program-stops).

Between two waits a task runs to the end of what it is doing, so a
cancellation cannot separate two effects with no wait between them. Put
effects that belong together after the last wait.

Deadlines take effect at the same points:

* `joinUntil` cancels its child at the deadline if the child is waiting
  then, and otherwise at its next wait. A child whose wait ends exactly at
  the deadline still gets a turn, unless another task is busy at that
  moment. If it finishes in that turn, it wins and the result is marked
  `tied`.
* Tasks take turns. If one is busy when a deadline passes, the others are
  cancelled when it waits or finishes.
* A timed group ends at its deadline, even when a child is due at the same
  time.
* No deadline interrupts long pure work, a file call or a `connect` in
  progress. Call `task.yield()` inside long work that must stop.

A `withFile` callback or a stream pull inside a child cannot be suspended.
In `tessera run`, a `sleep` there holds up the other tasks and is not a
cancellation point. A simulation refuses to run it, and native builds refuse
such a wait by name. Read the file first and wait afterwards.

`tests/task_cancellation.rs` compares `tessera run` with stock Rust builds
on random task programs. Simulations are checked on fixed programs only.

### Waiting for sockets

Other tasks run while one waits in `accept`, `read`, `write`, `receive`,
`respond` or `get`. So requests to other servers can overlap, and a server can
do other work while it is idle. It still answers one connection at a time,
because a task cannot give a connection to another one; `net.serve` will
(bn-35nap).

* Each operation has 2 seconds, and then returns `Err(TimedOut())`. If other
  tasks were busy at that moment, what has arrived by then still counts.
* A task can be cancelled while it waits for a socket. After a cancelled
  `accept` or `read`, nothing is lost, and a bracket around it can still use
  the socket. A `write` that was cancelled after a part closes the connection
  at once, and so does a cancelled `receive` or `respond`. Using it again
  returns `Err(NotFound())`.
* A stop ends the wait of an `accept`, `read`, `receive` or `get` inside the
  `next` of a serve loop. It does not end a `write` or `respond`, because the
  other side would get part of a message.
* If a deadline around the task passes while it is busy, its next operation
  returns `Err(TimedOut())`, even if the socket is ready. This is how a task
  ends whose socket never lets it wait.
* An operation whose socket is ready does not wait, so no other task gets a
  turn. A task that reads from a fast connection for long holds up the others
  until it waits (bn-ft93y). Call `task.yield()` in such a loop.
* A task whose socket is ready gets a turn like one whose sleep has ended. If
  some task can always run, the sockets are looked at after every 64 turns.
  A child that computes for long must call `task.yield()`.
* `connect`, name lookups and the connecting part of a `get` still hold up all
  tasks (bn-2bkg5). So does every operation inside a `withFile` callback of a
  child.
* The limit of 64 open sockets does not include the connections of `get`. The
  limit that you pass to `mapConcurrent` decides how many run at once. If the
  process has no descriptors left, the others return an error.

`tests/socket_waits.rs` runs each case on real connections, in `tessera run`
and in an ordinary build. Packaged native builds run those that need no
serve loop or `get`.

### Release

`task.bracket(resource, body, release)` runs `body(resource)`, then
`release(resource, outcome)`, and returns what `body` returned. The outcome is
`Ok(value)`, `Err(Failed())` or `Err(Cancelled())`. Acquire the resource just before the
bracket. No wait separates the two, so no cancellation can.

* `release` runs exactly once after `body` starts. It may do anything a task
  may do, including wait and start tasks. Cancellation and the deadlines
  around the task do not reach it. Deadlines that it sets itself do. The
  tasks that it starts are protected in the same way until it ends.
* Tasks that were started in the same scope before the release are cancelled
  with the scope as usual, also while `release` waits. If it waits in a scope
  or group that it starts itself, they are cancelled when that has ended.
  Joining one in `release` gives `None`. Do not wait for a message from one,
  because it may never come. A task that must finish something, such as
  writing what is queued, needs a bracket of its own.
* Nested brackets release from the inside out. If `body` starts tasks that use
  the resource, start them in a `task.scope` inside `body`. They then end
  before `release` starts. Tasks that `body` starts in the scope around the
  bracket can outlive the resource.
* A task cancelled during `release` finishes it. The brackets around it then
  get `Cancelled`.
* `joinUntil` returns at its deadline while a cancelled child still releases.
  `join` waits for the child. A scope or group returns after all its children
  have released, so `bothUntil` and `mapConcurrentUntil` can return late.
  A scope inside a child also holds up that child's `joinUntil`, because
  such a child cannot be suspended.
* A failure in `release` fails the task. The brackets around it still
  release. If a release waits for something that can never happen, such as a
  message from a task that was cancelled, that wait fails as a deadlock and
  the others continue. There is no time limit.
* For a section that must not be cancelled, use a bracket with an empty
  body and put the section in `release`.

`release` does not run if the process is killed or crashes, or after a
simulation has used up its budget. The body cannot return an owned file,
because `release` may use it.

Packaged native builds do the same, except that a body or a release cannot use an
open file or a file stream
([details](../../runtime/native_cpu/launcher-v1.md#brackets-and-signals)).

A release function that is used by brackets with different result types must
ignore the outcome, or be written once per type.

### Loops that run until the program stops

`task.serve(next, work, shutdown)` is the main loop of a poller, a worker or
a server. It calls `next(())`, gives the result to `work`, and repeats. When the
program is [asked to stop](#signals), the loop ends the wait in `next`, or lets
`work` finish, and then returns `shutdown(reason)`.

* `shutdown` is required, so that every loop shows how it ends. If nothing is
  left to do, write `reason ↦ ()`. The reason is `Interrupted()` for Ctrl-C,
  `Terminated()` for SIGTERM, `Disconnected()` for SIGHUP, or `Requested()`
  after `task.requestStop()`.
* Every serve loop in the program ends, including one that starts later.
  Nothing outside `next` is cancelled. Other tasks finish, brackets around a
  loop get `Ok`, and the program ends with its own result and status.
* Only waits in `next` end early. If a wait has its result already, `next`
  goes on, and `work` gets the item. Brackets in `next` still release.
* The tasks that this run of `next` has started are cancelled too, also if it
  has its item and only waits for a release or to leave a scope. The item is
  kept then.
* Such a task that has not begun runs nothing, not even its brackets. So if a
  task outside `next` waits for the end of a channel, close that channel in
  `shutdown`.
* Once `next` has returned its item, the tasks that it started finish. So if
  it starts a task for an item, it must not wait after that.
* If a stop cancels the task at the other end of a channel, the channel does
  not end for `next`. A `receive` ends the loop, as if it still had to wait, and
  so does a `send` if the channel was full. A `send` that found room returns
  `Err`.
* A wait that begins after the stop ends at once, and what `next` had taken
  before is lost. So let the wait for the item be the last one, also of the
  tasks that `next` starts.
* A loop inside the `next` of another loop is part of that wait. The stop ends
  it too, also in its `work`, and its `shutdown` does not run.
* Before each item, the loop gives the other tasks in its scope a turn, as
  `task.yield()` does.
* `work` can spawn a task for each item. If more than 256 of them run at a time,
  the next `spawn` fails.
* `next` cannot receive from a channel that was opened outside it. Messages
  would be lost on a stop, and the loop would not end when the channel closes.
* If the task that runs a loop is cancelled, `shutdown` does not run. Use a
  bracket for what must always be released.
* `task.requestStop()` asks the program to stop, as SIGTERM does. The task that
  calls it goes on, and the loops end at the next wait of any task. In a program
  with a serve loop, the first signal after that changes nothing, because the
  program is finishing already.

`clock.every(interval, work, shutdown)` is such a loop for work at fixed times.
It first runs after one interval. The times do not drift, and one that passes
while `work` runs is skipped.

### Signals

Ctrl-C (SIGINT), SIGTERM and SIGHUP ask the program to stop, in `tessera run`
and in native builds on Linux. What they do depends on what is running:

| Running | First signal | Second | Third |
| --- | --- | --- | --- |
| a serve loop and a bracket | finish | cancel and release | end at once |
| a serve loop | finish | end at once | |
| a bracket | cancel and release | end at once | |
| neither | end at once | | |

To finish means that serve loops end as described above, and the program then
ends normally. There is no time limit. Whatever started the program often has
one, and kills the process after it: 10 seconds for `docker stop`, 30 for
Kubernetes and 90 for systemd, unless configured otherwise.

To cancel means:

* The program is cancelled at its next wait, or in the wait that it is in,
  as if it were a task. Every open bracket releases. The process then ends
  with the same signal, so that a shell sees status 130 or 143.
* A signal also ends a wait for a connection, a request, a socket or standard
  input. It does not end other calls or a calculation. Outside a scope, it does
  not end a write either.
* A program that ends without waiting again ends normally. One whose body or
  release fails reports that failure and exits with status 1.

In all cases:

* A signal within 100 ms of the previous one counts as a repeat of it, because
  `timeout` sends its signal twice. After Ctrl-C in a terminal, the program
  says what it is doing and what Ctrl-C does next.
* To end at once includes the moment between acquiring a resource and its
  bracket, and the rest of a release.
* The first process of a container cannot end by a signal. It exits with the
  matching status, such as 143, instead.
* A signal that was ignored when the program started stays ignored, as with
  `nohup`.
* A program without a bracket or a serve loop does not handle signals. As the
  first process of a container, it therefore ignores SIGTERM and Ctrl-C
  (bn-3sjkp).

## Foreign interfaces

Start with a versioned, generated C-compatible adapter for synchronous,
first-order calls. Use the same descriptors for embedding a Tessera entry
and importing an approved primitive. Keep Rust layouts, enum discriminants,
allocator internals and unwinding out of the ABI. Negotiate major version,
descriptor size, feature flags, element kind, byte order and target word
size before accepting data. Reject unknown required features. Exact offsets,
calling conventions and header generation require a platform prototype.

The [C ABI v1 prototype](ffi.md) implements the generated header,
descriptor, scalar, text and status validation, a synchronous embedded
matrix entry with caller-owned and Tessera-owned output, and an explicitly
admitted wall-clock provider on x86-64 GNU/Linux.

| Boundary | Contract |
|---|---|
| Scalars | Fixed-width integers, Boolean 0/1 and declared IEEE precision. Validate ranges and finite policies on ingress and egress. |
| Dense array | Host buffer with extent in bytes, element kind, rank, extents and strides in elements. Row-major contiguous initially. Input borrowed read-only until synchronous return. |
| Text | UTF-8 pointer and byte length, no implicit NUL termination. Validate before constructing `String`. Arbitrary bytes use a distinct type. |
| Output | Caller supplies capacity, or binding returns an opaque owned buffer with a release operation from the same allocator. Copy out before release. |
| Failure | Tagged status plus bounded diagnostic fields and origin. Preserve `Err` versus checked failure. Contain exceptions and panics inside the side that raised them. |

For a `2×3 F32` input require strides `[3,1]`, verified alignment and
at least 24 accessible bytes. Reject a declared 20-byte buffer before
calling. A transposed view needs an explicit contiguous copy. Check all
products, rank limits, output capacities and prohibited overlap. For a zero
extent permit an empty buffer without dereference. A descriptor cannot
establish that an arbitrary native pointer is valid: require a trusted
caller or copy across an isolated process boundary. On error do not
publish partially filled output. Exercise allocation failure and exactly
one release in both directions.

Native imports declare effects, lifetime, threading, numerical guarantees
and simulation support in a reviewed manifest. A foreign wall-clock
function requires `time.wall` and a virtual implementation for DST.
Reject an unmodeled call before simulation. Treat unknown bindings as
unsupported in restricted runs. A declaration alone cannot enforce purity;
require a trusted implementation before sharing, differentiating or
reasoning about a native call. Include library and adapter identities
in build and replay records. Native code never acquires privileges from
a source-level annotation.

No arbitrary callbacks in the first ABI. A later callback needs an
explicit context, stable lifetime, thread and reentrancy contract, effect
bound, cancellation handshake and final release. Test callback-after-close
rejection before enabling it. Do not unwind through foreign frames or let
a borrowed buffer escape into asynchronous work.

## Compile-time evaluation and reflection

Start with required constant contexts such as fixed shape expressions
and pattern limits. Permit pure, closed, typed expressions, immutable
bindings and bounded iteration. Evaluate with reference checked semantics
and target widths; no host clock, filesystem, entropy, network, native
plugins or capability reads. A cross-build must not substitute build-host
floating behavior for an unspecified target operation. Reject unsupported
constant operations explicitly. Include evaluator version, limits, target
and all referenced definitions in cache keys.

`4 × 64` fixes extent 256. `12 ÷ 5` is a real result, so cannot bind an
integer axis: require checked exact integer division. `0 × n = 0` does
not infer `n`. A required overflowing constant fails at its source with
the evaluation chain. For optional folding, leave the original runtime
expression when folding fails or exceeds budget. Never turn an unreachable
division by zero into an unconditional diagnostic. Bound steps, memory,
expansion depth and specialization count. Test deterministic exhaustion
on two hosts using identical inputs and quotas.

Prefer read-only typed metadata over text substitution. A first derivation
can consume an ordered public record schema to build a codec or documentation
page. Preserve declaration order, field classifications and definition
spans. Reject an inaccessible field or missing codec at that field, with a
secondary span at the derivation request. Do not silently omit a private
field and claim a round trip. Generic derivation cannot expose a `Secret`.
An opaque type must provide an explicit public representation.

Runtime inspection requires the observation grant; compile-time metadata
does not reveal runtime values. Defer general macros, arbitrary compiler
plugins and runtime evaluation of strings. Before reconsidering macros,
require hygienic binding, bounded deterministic expansion, formatter and
editor support, provenance and an example that ordinary generics cannot
express. Verify that renaming a caller's local cannot capture a generated
binding.

## Editions, dependencies and locks

Use package-local `edition` for source grammar and name resolution.
For the first edition default an omitted field to `"1"`; standalone files
use edition 1 too, forever, unless their first line names a newer one (`bn-3lbhj`). Record
the effective edition in diagnostics and artifacts. A package selects its
own edition; a consumer cannot reinterpret a dependency. Support mixed
editions only when the compiler understands both and can represent the
resolved interface without semantic loss. Reject unknown editions before
lowering. The initial `.spec` migration is deliberately one-way.

```toml
[dependencies]
stats = { path = "../stats" }
signal = { git = "https://github.com/example/signal", tag = "v1.0.0" }
```

Exactly one of `path` and `git`; at most one of `branch`, `tag` and `rev`
for Git. A bare Git URL selects its default branch at initial fetch.
Restrict initial remote transport to HTTPS and allow explicit local Git
fixtures for tests. Resolve tags to commits. Reject credentials embedded
in manifests. Keep credential management with the operator's Git provider.

* Resolve local paths relative to the owning manifest. Store relative
  logical identity and dependency edges in `tessera.lock`; recompute
  content identities for mutable local sources at build time. Moving an
  intact workspace must preserve resolution. A lock is not a snapshot of
  uncommitted path source.
* `tessera fetch` materializes missing locked commits and resolves new
  edges. `tessera update signal` explicitly advances the selected edge
  and necessary transitive edges; show collateral changes for review.
  Store lock format version, root manifest dependency identity and each
  resolved package's source, selector, exact full commit, subpath, edition
  and outgoing aliases. Sort deterministically, validate the entire graph,
  write atomically and leave the old lock intact on failure.
* Normal build and editor operations perform no remote I/O. A path-only
  project may resolve locally with no lock; require a current lock for Git.
  `--locked` forbids any required lock change. `--offline` forbids network
  including during fetch. A missing cached commit reports dependency chain,
  revision and the explicit fetch command. A moved tag never changes a
  locked build. Never execute checkout scripts, recursively install
  submodules or search the parent filesystem for undeclared dependencies.
* Same canonical source and revision in a diamond share an instance.
  Separate revisions may coexist under separate aliases. Reject a cycle
  with the full chain. Reject incompatible nominal values crossing revisions
  even when displayed names coincide. Registry version solving is deferred.

Test with a temporary Git repository: fetch branch A, advance to B, build
offline twice from A, update explicitly, build from B. Delete only the test
cache and require a precise miss. Change a manifest selector, request
`--locked` and compare the original lock bytes after rejection. Change a
local dependency body and require plan and proof invalidation even when the
lock does not change.

### Interface change review

Diff resolved public interfaces, including inferred types, ordered fields,
contract clauses, possible failures, effects, precision and serialized
schemas. Classify removal, narrower input, changed output kind, stronger
precondition, weaker guarantee, added authority, changed field ordering
and different rounding policy as potentially breaking. Weakening a
precondition or strengthening a promise needs evidence that the body
meets it. Extra exports can conflict with explicit wildcards, and added
variants can break exhaustive matches. Show affected sites rather than
asserting compatibility from a version string.

A toolchain change may invalidate compiled objects and evidence even when
the API is unchanged. Keep data-format versions independent of editions.
Migration produces a reviewable diff, formats, re-resolves, compares
expanded interfaces and reruns examples, tests and applicable proofs.
Fail without overwriting on ambiguous edits. No automatic registry publish.

## Executable documentation

Build CLI `exports`, editor hover and reference pages from one resolved
interface. Preserve source documentation, alias and origin, signature,
inferred requirements, effects, checked failures, target support and
evidence status. Include private helpers only in internal views. Reject a
public signature leaking a private representation unless a public opaque
type hides it. An inaccessible implementation detail must not turn a
conditional result into a proved claim.

```text
analytics.average                  re-export of stats.basic.mean
Arithmetic mean.
Vec F64 n → F64                  effects: {}
requires n > 0                     checked at entry
possible failure: nonfinite sum    proof: unresolved
example [1, 2, 3] ⇒ 2              passed on reference CPU (illustrative)
```

Derive usage from public examples and table rows. For `← ?` display
`implementation missing`, contract and dependent assumptions; no invented
output. Follow re-exports for prose without duplicating example runs.
Keep aliases searchable and link to the exact source snapshot where
authorized.

Extract `tes` examples from `##` documentation fences into isolated
external-consumer modules. Explicitly mark fragments as `illustration`
or `compile-fail` with a required diagnostic class. Check ordinary examples
for actual output or assertions. Fail an unexpected pass of a negative
case. Attribute failures to original doc lines. Default to no host grants;
require simulated fixtures for effectful examples. Reject secret output
before rendering and escape generated markup.

Rendering alone never runs examples. A separate test step attaches results
keyed by source, dependency closure, environment model and toolchain.
Show stale evidence after edits. Publishing requires fresh mandatory checks
and an explicit destination grant. Test a renamed alias, stale output,
unreachable private name, denied read and redacted error. Initial delivery
is a local interface view and doc-test extraction; hosting and search
services can wait.
