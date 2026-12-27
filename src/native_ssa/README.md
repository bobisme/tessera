# Native SSA core

This is a typed control-flow representation between Tessera's linked plans and
machine emitters. The graph or ordered plan still decides evaluation and
failure priority. The production Rust backend remains the reference.

Values and blocks have dense, function-scoped IDs. The entry block parameters
are the function inputs; other block parameters take their values from the
selected predecessor edge. Edge arguments are read before assigning any of
the parameters, so backedges can swap two values. A definition may be used
later in its own block or in blocks it dominates. All blocks must be reachable
and terminated; a transformation that removes an edge must also remove any
blocks it strands before verification.
Emitters receive a read-only `Verified` module. Reverify after every
transformation before handing the result to an emitter.

The core types are `i64`, `f32`, `f64`, `bool`, and logical buffers of one
scalar type. Buffers are typed handles, with an immutable length representable
as a nonnegative `i64` (`0..=i64::MAX`) and zero-based logical element indices.
Both the ordered and fused launch paths check count conversion before passing
buffer words. Admitted private helpers must preserve the same invariant. A
handle carries no address, element layout, ownership class or calling-convention
promise in this IR.
There is no implicit conversion of booleans, numeric widths or buffer elements.
Float arguments, constants and buffer elements are finite.

`checked.add`, `checked.sub`, `checked.mul` and `checked.div` each produce two
independent definitions `(value, failed: bool)`. Integer arithmetic is signed,
and division truncates toward zero. Integer overflow (including
`MIN / -1`), integer division by zero and non-finite float results set
`failed`. Float operations round at their declared width and are not
contracted. A failed computation supplies a deterministic zero payload, and
does not trap or select a Tessera error on its own. The lowering must inspect
the flag and use explicit control flow or carry a pending failure according
to the source plan. A `fail` terminator names the source site and optionally
supplies a logical lane; it does not encode a native status word. `FailLanes`
supplies up to 16, so only a launcher that reserves the failure words for them
(the flat launcher) admits it.
Sites with a completely static diagnostic also carry the interpreter message.
`checked.exp` takes one `f64` or `f32` and produces `(value, failed)` like the
binary checked operations. Both emitters call the C library's `exp` or `expf`,
the functions bound by the reference `f64::exp` and `f32::exp`; `checked.log`
takes an `f32` and calls `logf`, as `f32::ln` does. No width is computed at the
other one and rounded. The LLVM call site is
`nobuiltin` so the optimizer cannot fold or replace it. A non-finite result
sets `failed` with a zero payload. Only an emitted object that uses such an
operation (`Op::libm` lists them, with `hypot`) imports its function, and only
then does the packaged link add `-lm`. The
dependency inventory reports the resulting `libm.so.6`.
`checked.float_to_i64` converts an `f32` or `f64` exactly and produces `(value, failed)`;
a fractional, non-finite or out-of-range input sets `failed` with a zero
payload. It needs no rounding instruction or libcall.
`i64.to_f64` rounds a signed integer to binary64 (nearest, ties to even).
`i64.to_f32` does the same to binary32.
`f32.to_f64` is exact. `checked.f64_to_f32` rounds in the same way and produces
`(value, failed)`; a result beyond the largest finite `f32` sets `failed` with a
zero payload. A small one becomes subnormal or a zero of the same sign.
The conversions of integers never warn; use them for an explicit conversion or when
an implicit operation cannot require a warning.

`load` returns `(value, failed)` and `store` returns `failed`. A negative or
out-of-bounds index sets the flag; an invalid load has a zero/false payload, and
an invalid store changes no memory. `len` reads the handle's immutable extent.
Loads, stores and calls execute in block order
and only on the selected path. Do not speculate or reorder them based on
instruction results being unused. Signatures declare allowed memory reads,
writes, host effects, and whether a body can end in `fail`. The verifier
checks each operation against that declaration, including the effects of a
callee. Direct calls take and return ordered lists of SSA values. A `try.call`
terminator calls a defined function and binds its ordered results to the success
block parameters. On failure it does not enter the success block. It returns the
callee's lanes and site, where `rename` can replace the site (see
[Shared bodies](#shared-bodies)). With a `cleanup` edge it first runs the blocks
that release what the caller owns, which end in `resume`. Without one, storage
verification requires the caller to have no live owned buffers.
The ordinary verifier rejects recursive call graphs; signatures and effect
summaries do not grant host permissions.

Origins can identify a Tessera graph slot, an authored operation span, and
innermost-to-outermost inlining call sites. Guard failure sites reference
origins independently of the branch or instruction that uses them.
Optimization reasons are annotations, never proof that a rewrite is legal.

### Shared bodies

The parser expands every call of a helper, so a program has one copy of its
steps for each call. `composite/scalars/native_ssa/shared.rs` compiles equal
copies once, as a function that their calls use. Results, messages and the
order of effects are the same as without it. Its only purpose is a build that
takes less work.

**What is shared.** The expanded body of a named function or a lambda that
occurs at least twice with the same steps and has at least 32 of them. Equality
is decided twice. `regions/compare.rs` compares the steps, their types and
their operands. Then each copy is lowered on its own, and only copies with the
same code share a function, since what surrounds a step can change its code. For
example, a body can append to a list in place only if nothing reads the old list
after the call. Only copies of the same function or lambda are compared.

Sharing decides only how code is laid out, never whether a program is accepted.
Before it starts, every step of every copy has been prepared in its own place,
with what the whole plan says about that place. So a build that refuses one copy
refuses the program, whatever its other copies are. For example, `x × y` in a
helper needs two lengths that the plan traces to the same place, and a call with
other lengths is refused although its steps equal those of a good call.

A `?` returns from the function or lambda it is written in, so it never leaves a
body. These stay expanded:

- a body that can perform an effect, take a turn of a task, warn, or be metered
- a body that takes or returns a file, stream, task, channel or scope
- a body with a value inside, other than its last one, that a later step reads.
  A function with its own `ensures` is one, because the check follows the result
- every body of a build with snapshots or a metered provider, and of a program
  that the scalar, text or flat profile accepts, which is small

A recursive function has its own form (see
[Captured environments and bounded calls](#captured-environments-and-bounded-calls)).

**Loops.** A call costs up to about 80 instructions. That is too much for a
small helper that a loop calls for each item, so a call that each turn of its
loop makes at most once keeps its own copy. That alone would keep almost
everything: in a parser, one loop over the rows holds most of the program. So
the exception ends for a body that nests more than two loops which themselves
call such bodies (`Policy::NATIVE`). Such a body runs long enough for its call
not to matter, and it has most of the repeated code. The rule reads only the
structure of the program, not its names or a profile.

**The call.** A `try.call` with the same ABI as any other function of the
module. The body gets as parameters the lanes that its steps read from outside.
A call may still have to expand the body, if its own code would know something
about an argument that the body cannot (see the table below). `prune` removes a
body that no call uses in the end.

A call adds a frame. A task has a fixed stack of 1 MiB, and nothing computes
what a program needs, with or without sharing (bn-1evza). Both backends touch
every page of a frame, so an overflow hits the guard page and ends the program
with a resource failure.

A known cost: constants are not folded across a call, so a program that nests
dozens of helpers on constants alone can take LLVM much longer to build and use
more stack than without sharing (bn-1ugox).

**What the lowering knows about a value.** It chooses between a copy, an update in
place and a view from facts about a value, and an argument of a shared body has
lost some of them. *A lowering that makes such a choice has to make the same one
if the value is a parameter; if it cannot, `shared_call` has to expand the body,
and this table gets a row and a test.* Expanding is always correct. A mistake here
costs a copy for each call and never changes a result, so only a test that counts
copies can find it. The tests are in `growth_tests.rs` unless another place is
named. To check one, turn its rule off and see it fail.

`tests/shared_contexts.rs` runs a repeated helper in every construct that lowers a
body in its own context, and random programs of them. Add a row there for a new
construct, and run its ignored tests after a change to the lowering.

| Fact, and where it is read | In a shared body | Test |
|---|---|---|
| A buffer is known to be empty: `is_empty` in `Publication::emit`, `finish_join` and the comparison of texts | not known. This costs a call that copies nothing, and no block. An empty result is made by the caller | `shared_bodies_do_not_copy_nothing` |
| A value is an owner that nothing reads again: `takes` in every append, table update and join | `Mode::Take`: expanded unless the call can hand the owner over | `shared_bodies_update_what_their_callers_would` |
| Something reads the value after the call: `read_later` | `Mode::Keep`: the same, because each copy is compiled in its place | `shared_bodies_copy_no_more_than_their_callers` |
| A join can lend a value, because later steps only view it: `loan`, `settle_loans`, `only_viewed` | `Pass::join`: expanded unless the caller's own code would do the same | `shared_bodies_copy_no_more_than_their_callers` |
| A value is an owner and not a view: `owns` in `enter_join` | `Joins::Own`: expanded if a view is passed | `shared_bodies_copy_the_owners_that_an_arm_returns` |
| A value is a constant: `constant` in `loan` | expanded if the body asked | `shared_bodies_do_not_copy_constants` |
| Two values have the same owner: `roots` in `settle_loans` | expanded if a join of the body may lend both | `shared_bodies_do_not_copy_two_views_of_one_text` |
| A result is the argument itself: `takes`, and `advance_text_state` for a state that did not change | not shared | `shared_bodies_do_not_return_their_arguments_as_views` |
| A result lies in a table and could move out of it: `access_of`, `moves.rs` | not shared, and any call that returns a view of an argument that is updated later is expanded. Either rule is enough. A table with a hole has no owner to hand over | `shared_bodies_update_what_their_callers_would` |
| A result views an argument: `lent`, `roots` | the caller records whose view it is | `shared_bodies_return_views_that_cost_nothing` |
| What follows the call: `Uses` at every point, and what `prepare` chose | each copy is compiled in its place, also inside other copies, and has to give the same code | `calls_inside_equal_bodies_can_differ` |
| Owners from outside a loop or a condition stay: `floor`, `Join::owners` | the same: the caller applies its own to what it hands over, and the body starts with none | `shared_bodies_update_what_their_callers_would` |
| Which loops join, and so what is stored between them: `joined_loops` | a call in a loop or a branch that would come between two loops that join is expanded. A call that runs once stores one sequence more. Loops inside the body join as they would in place | `shared_bodies_do_not_store_what_joined_loops_would_not` |
| Whether something reads the sequence of a joined loop: `Readers` | each copy is compiled in its place. A copy whose result nothing reads is expanded | `joined_loops_around_shared_bodies_keep_the_first_failure` in `tests/shared_bodies.rs` |
| Where a failure in a joined loop goes: `redirect` | not known in a body, so a joined loop expands every call in it | the same test |
| Owners that the body acquired; loop state; stores into them | the same: nothing outside is asked | |
| Declared lengths: `Operation::Checked` | the same steps; the caller compares what differs | `tests/shared_bodies.rs` |
| Which values exist where the call is: a task has only what it captures, `task_captures` | a body takes the slots that the same rule finds. `shared_call` expands a call that would pass a value that is not there | `tasks_and_contracts_use_shared_bodies` in `tests/shared_bodies.rs` |
| What a failure says: a contract reports the failures inside it as its own | copies that fail with another class, operation or message do not share: `same_meaning` | the same test |
| A separator is a literal: `CountPieces` | not known. This costs a test for an empty separator, and no copy | |

**Failures.** Each copy keeps the failure sites that were prepared for its
steps, in the same order. The function fails with the sites of the first copy,
and a call renames them by adding a constant (`rename site63+19 to site1351`).
So a failure names the lines and calls of the copy that ran. The verifier
checks that both ranges are in the module and that each pair of sites has the
same class, operation, message and number of lanes.

Which call a failure names is one rule, stated at `SiteShift` in `types.rs`. In
short, a module has three kinds of sites, in this order. Its own belong to no
step: no call renames them or renames another site to them. The named ones have
their call already: no call renames them again, but a call may rename others to
them, and is then the last one that decides. All others are renamed by every
call that has a shift. The target of a call lies wholly in the second kind or
wholly in the third. The first two are `Module::common_sites`, and
`Module::named_sites` says how many of those are of the second kind.

**Memory.** These rules hold for what crosses such a call:

- Only memory buffers are owned across it. The lowering labels a lane
  `Resource` if its type in the source holds a file, stream, task, channel or
  scope, on its own or inside another value, and the storage verifier refuses
  every contract with that label. Freeing memory is not observable; closing a
  file or ending a task is, so those keep the order of the source.
- Every block is freed exactly once. An argument that the body takes belongs to
  the body from the call on, and the body frees it if it fails. Every other
  owner stays with the caller, whose `cleanup` edge frees it if the call fails.
- The body frees its own blocks when it returns or fails, where expanded code
  keeps them to the end of the scope around the call. So a block can be freed
  earlier than without sharing, in another order, and never later.
- The body never makes a copy that the code of its caller would not make. A
  conditional lends a value if nothing can update it later, and copies it
  otherwise. In a body, that depends on what the caller does with an argument
  after the call, and on whether the caller owns it or passes a view, which
  nothing can update. So a call expands the body if its answers differ.

### Opt-in guarded integer bounds

`bounds::eliminate` consumes verified SSA and derives intervals from constants,
immutable lengths and the selected edges of signed comparisons. At joins it
unions incoming intervals; loop widening and proof budgets conservatively
retain checks. `bounds::guard::add_entry` can also build a private entry that
checks proposed integer or logical extent bounds and invokes the original
checked function on guard failure. Use `bounds::eliminate_entry` to leave
that original function unchanged. A refinement or length supplied to the
guard builder is a proposal, not an admission proof.

For signed addition, subtraction and multiplication, a successful proof
replaces the operation with modular `wrap.add`, `wrap.sub` or `wrap.mul` and a
false failure flag. It keeps existing edges, sites, and effect order. The
ordered prefix rule recognizes a zero-based, unit-step loop with one update
and verifies that the seed plus **every prefix** fits in `i64`. An extent bound
alone does not bound loaded values. `[MAX, 1, -1]` must still fail at lane 1
despite its representable final sum. Division, floating-point and memory
checks are retained. Diagnostics for checked fallback are not reconstructed
or replayed.

The candidate reports proof intervals, retained arithmetic checks and
budget-limited functions. It reverifies a rewritten module before emission.
This path is not enabled in the CLI or launchers. Current guard construction
allows pure or read-only entries with scalar results; it does not admit user
type refinements, writable buffers or new storage/lifetime contracts.

The linked-plan boundary currently accepts pure entries over already-admitted,
unrefined `Int`, `Bool`, `F32`, and `F64` parameters with one scalar result.
It lowers checked arithmetic, scalar comparisons, and lazy regions in source
order. Unsupported typed steps refuse before the consumer runs, even if they
appear inside a dead region. Launcher admission and metering are outside this
kernel boundary.

The scalar frontend expands ordinary scalar helpers.

### Helpers over numeric arrays

A helper that takes and returns only numeric arrays belongs to the array
evaluator. `arrays/native_ssa/helper.rs` compiles its plan into one function of
the caller's module, which all calls share. The function computes each shape,
makes the comparisons of the interpreter in its order, allocates the result and
lends it to the kernel of an array program. An array is released after the last
step that reads it. The storage verifier checks these functions and the kernels
as it checks everything else, so a load or store in a kernel needs a guard that
it can follow. A call renames the failure sites, as a call of a shared body
does. A clause of a contract gets a function of its own, because its failures
have the class of the clause. Bounded items, `reshape`, slices and `map` are
refused.

### Aggregates and owned text

`Linked::with_native_aggregates` is a private entry for typed products
and alternatives. Tuples and records flatten in declaration order. `Option`,
`Result`, and linked non-opaque variants use an `i64` case index followed by
the typed payload lanes of all alternatives in layout order. `None` and `Ok`
have tag 0 in their respective layouts. Constructors fill unused lanes with
inert scalars or a non-owning, empty UTF-8 or span handle. The caller supplies
admitted words; this is a private layout.

Match tests branch on the tag before testing nested payloads; arm bindings,
guards and bodies run in source order. The scalar profile outlines lexical
`?` regions into private functions over typed captures. The text profile
keeps those regions local so loans cannot escape a call. An `Err` is ordinary
result data; checked traps still use the failure ABI.

`Linked::with_native_owned_aggregates` specializes owned input alternatives.
Case selections address the flattened SSA tag lanes (before expansion into
ABI words). The caller transfers only the independent UTF-8 owners in the
selected cases; generated guards verify that the input tags match. A
projected full owner can move into a result. At success, propagation, or a
checked failure, the storage pass releases any owners left behind. Each
text result lane has one Boolean presence flag appended after the result
layout, in text-lane order. Active lanes convey an independent owner; inactive
lanes must be empty and must not be released. A checked failure leaves the
destination untouched, including when a later text copy is denied.

The profile supports fixed layouts of numeric values, Bool, Unit, text, and
the admitted products and variants of those values. It refuses recursive
layouts and incompatible owner joins before emission. Optional owned
publication is an entry boundary, not a callable internal result contract.

### Ordered provider calls

`OrderedPlan::with_native_effects` lowers the typed plan to a private verified
entry and provides its invocation context. Before running the entry, the
context applies the same provider preflight, package restrictions, and flow
checks as the interpreter. The emitted body performs the supported
calls in source order through the approved `nc_effect_*_v1` shims. A modeled
I/O error is an ordinary `Result`; a provider abort uses a checked failure
site and the invocation's dynamic diagnostic.

The profile supports stdout/stderr, text writes, file byte reads, atomic
replacement, read-only `withFile`/`readUpTo`, and `streamFile` consumed by
`takeUpTo` or `cancelStream`, also in loops. A file stream is a value: its path,
its chunk size and the step that made it. It opens on the first pull. A
zero-item take or a cancellation opens nothing. `takeUpTo` preserves the actual byte
chunks and finalizes the file before returning. Scopes join before release;
checked failures unwind active scopes inside out and preserve the primary
failure and cleanup diagnostics. Stream transforms and task scheduling
are outside this profile. Lambda applications stay expanded in ordered
effects so their source-step charges and failure provenance remain visible.
Native snapshots cannot be combined with ordered host effects.

Effects lower inside the general value profile, so variants, `Result`,
`Option`, `String` and flat collections cross them. The entry takes one hidden
word, the invocation context. A native string is a text lane in an injective
form; an I/O error is a word that names an interned failure; and a stream is a
handle into the invocation. Only a packaged build can count the words of a
stream (`countUtf8Words`), because only its runtime can index the table.

The entry calls the production provider's `before_step` hook before each
executed typed step and each stream pull, including the pull that sees EOF.
A refused charge stops execution before the step or pull and retains the
step's declaration and call spans. This meters provider source steps;
it does not expose an `ExecutionLimits` work/memory configuration.

The packaged LLVM/Cranelift path admits ordered stdout, stderr, file reads,
atomic replacement and command-line arguments. It makes no metering calls. This selects the verified `native-provider-v1`
component; the executable still needs explicit `--stdout`, `--stderr`,
`--fs-root=DIR`, `--read=NAME`, `--write=NAME` and `--args` bindings. Compiler metadata captures
production preflight diagnostics, the stream ceiling and each reachable
package's exact read and write keys. Typed sites bind the synchronous v1 imports to one
operation, its lexical file scope and its checked failure site. The launcher
compiles the production line-write, rooted-open, bounded-read, replacement and word-count sources.
Checked failures release live scopes inside out and leave earlier writes
committed.

Packaged scalar builds, with or without effects, check `requires` and `ensures`
clauses in source order. A false clause fails at its own site. A checked
failure inside a predicate keeps its operation and spans, becomes
`predicate_evaluation`, and lists the clause as related. A call compares its
parameters' declared lengths, checks `requires`, runs the body, compares the
result's declared lengths and then checks `ensures`. `--native-snapshots`
still refuses scalar contracts.

See the [standalone provider contract](../../runtime/native_cpu/launcher-v1.md#ordered-streams-file-reads-and-arguments)
for the supported signature and runtime profile, and for the effects that tasks
may use. `openFile`, stream transforms and other capabilities are refused before publishing
an executable or dump.

## Captured environments and bounded calls

When a statically resolved lambda application has a by-value native layout,
the scalar lowerer can give it a separate typed kernel. Its immutable
environment values precede ordinary arguments in the word layout; capture
initializers execute in the creating scope, once and in source order. A
closure may leave that lexical scope and be applied elsewhere in the
program. Call targets remain static; closures are not returned as runtime
data. By-value environments contain no owner obligations and disappear with
the call frame on success, a lexical `Err`, or checked failure. Buffer
captures are refused; no borrowed pointer becomes an escaping closure
environment. The usual storage verifier handles any local cleanup.

A function that calls itself is a member of a recursive group that the module
lists (`groups.rs`). The verifier refuses every other call cycle. The last
parameter of a member is its depth. A call from outside passes the constant 0, a
call from a member its own depth plus 1 behind a check of that depth, and the
launcher calls no member. A function of no group that a member reaches calls no
member either, or the count would start again. So the depth is bounded whatever the lowering does, and
calls end. Both backends make a call from outside through `nc_recursion_enter_v1`,
which moves to a stack for recursion. The storage verifier has no rule for this:
it checks every body against the contracts of what it calls.

## Flat integer sequences

`Linked::with_native_sequence` lowers admitted `Seq Int` arguments as borrowed
`(address, element count)` words. It lowers the linked body of `std.seq.get`,
checked indexing, and ordered map, fold and scan with static callbacks.
Callbacks may read outer primitive scalars and flat `Seq Int` values; other
captures, such as an `Option Int`, are refused. The callback runs only for the
current element; the first checked failure leaves the result words untouched.
Decode the integers in an index, slice or filter failure's lane words with
`Linked::native_sequence_failure`.

Int literals, including the static `Vec Int n` literals inside `std.seq`,
allocate an owned span with checked stores. `slice` checks a negative start,
then a negative end, then the range; `filter` compares the mask and source
lengths, counts the kept items, allocates exactly, then copies. A `Seq Bool`
mask is a private span of zero/one words and a `Seq (Int, Int)` holds two
words per item; a mask never crosses the entry boundary, and pairs need the
table profile below.

A `Seq (Seq Int)` is never stored. The step that builds one emits its
concatenation instead, and `concatSeq` (and so `append`, `scanWithSeed`)
reads that value. Building it where the source builds the parts keeps every
failure in source order, whatever runs in between and whether or not a branch
reads it. This is admitted only when every reader is `concatSeq` and the
parts come from a literal of `Seq Int` values, an ordered map whose callback
selects among borrowed sequences without allocating, or an ordered map whose
callback builds a literal of at most 16 Ints (`interleave`'s pairs). Parts of
fixed size are stored in one pass. Otherwise the lowering measures every part
in order with checked addition, allocates once, then copies; the callback
runs in both passes, so any failure surfaces in the first pass at the same
item as the interpreter. `mapIndexed` lowers through its `scan`-generated
indices and a capturing map. Any other nested value is refused.

Records, tuples and `Option`s may hold flat sequences. A lazy selection or
match that yields spans joins one independent owner per span lane: each arm
transfers its own owner or copies a loan. The join also carries the owners
that were live before it, and owners acquired by one arm, one part of an
`and`/`or` or one match guard end there. An entry returns one independent
owner per span lane, so a loan and a repeated owner are copied; a refused
copy releases everything and leaves the result untouched. Owners may not
cross a recursive boundary or a lexical `?`, and named variants with span
payloads are refused.

An independent sequence result transfers to the caller, which releases it
with `nc_seq_i64_release_v1`. Other sequence owners are cleaned up by verified
SSA on both return and failure. Admit only the exact versioned runtime
signatures from `native_ssa::sequence::admitted`. The standalone flat
launcher accepts these entries using the same checked storage contracts and
requires the `flat-collections` runtime-package feature, and
`flat-structured` for several result values or slice and filter diagnostics.

## Ordered integer tables

`Linked::with_native_tables` admits `Map Int Int` and `Set Int` as the indexed
blocks described below. A `Seq (Int, Int)` stays a word span of interleaved
pairs, so its word count must be even.
Admitted table inputs already have unique keys in insertion order; constructor
inputs (`Seq (Int, Int)` and `Seq Int`) may contain duplicates. `mapEntries`
and `setItems` copy that order into a word span, and `serializeSorted`
explicitly orders by key. Map and set equality compare keys and map values
regardless of insertion order. `frequencies` on `Seq Int` counts in
first-appearance order and publishes an independent `Map Int Int`.

Results transfer independent blocks (rows release), word spans (sequence
release) or UTF-8 spans (text release). As with the sequence adapter, callers
link only the exact runtime declarations and supply already-admitted inputs.

The packaged entry admits JSON arguments with production insertion order
and duplicate-key handling. Its result can be a flat collection, scalar or
String from the table profile, an `Option` or tuple of those, or a flat named
record. Unsupported layouts and execution limits are rejected before invocation.

## Tables, and sequences with String and Rune fields

Every `Map` and `Set` of Int, Rune or String fields, and every `Seq` with at
least one Rune or String field, is one `buffer<rows>` value: a block address
and a row count, or two zeros when empty. The block holds a six-word header
(schema, arena address, bytes used and allocated, bytes replaced, rows
allocated) and the rows, then for a table its hash index. An Int or Rune cell is one word; a String cell is an offset
and a length into the arena. The block and its arena are one owner, released
by `nc_rows_release_v1`, and rows hold no pointers. Sequences of Int alone
keep their word spans, so mixed programs use both.

The index is a power of two of word slots, at least twice the row count, each
zero or a row number plus one, probed linearly. It shares the block's single
allocation and owner, so the verifier needs no new rule for it, and the rows
keep insertion order. Lookup, `containsKey` and each key of a table comparison
take constant expected time. An insert, update or remove copies the block,
unless it takes the old owner (see below). Keys come from
callers, who may choose them to collide, so both hashes have a random key that
is chosen once per process. A table starts with a fast one, and a row must then
lie within 128 slots of its place. One that cannot moves the table to SipHash,
which rebuilds the index once and in place. Results are the same with either.

The collection owns copies of its bytes. Storing an element copies it in;
reading one borrows a text view of the collection. Retaining elements instead
would need reference counts and a proof that they balance, which the storage
verifier does not have. Copying lets it check these collections with the
rules it already has for a single owner: a view cannot be published, cannot
outlive its rows, and cannot be read across a write to them.

Generated code never loads or stores a row. Every access is an exact runtime
helper, registered in `native_ssa::rows`. Loops, joins and publication treat
rows and text owners like spans: an arm transfers its own owner or copies a
loan, and an owner that a loop body acquires ends with the iteration. String
fold state is an owner that each iteration replaces. String literals are
static data and are copied when published or stored.

Admitted operations are literals, length, indexing, ordered `map`, `fold` and
`scan` (any state that a sequence can hold), slices, filters, `words`, `toRunes`, `fromRunes`,
`frequencies` (also of a String), the table operations above, String
comparison, and `serializeSorted`. Keys compare by exact scalar values, with
no Unicode normalization; tables keep first positions and last values, and
sort by UTF-8 bytes. A packaged build that uses any of these collections needs
the `flat-text` runtime-package feature.

Elements that are collections themselves, such as `Seq (Seq String)` or
`Map Int (Seq Int)`, and other field types, such as `Seq (String, Bool)`,
need the general value profile below. A borrowed flat span
must be copied before publication; an already independent owner can instead
transfer. The storage verifier rejects both returning a loan and dropping a
live owner on a checked exit. The test accounting measures only payload bytes
owned by the word ABI, excluding borrowed inputs and temporary Rust storage.

## General variants, Result and Option

A packaged build tries the scalar, text and flat profiles first. An entry
that they refuse is lowered once more in the general value profile: the
tables profile, with variants (also opaque ones), `Result`, `Option`, records
and tuples nested in any way, as values, inputs, results and loop states. If
both refuse, the general profile's message is reported.

A tagged value is a case index and then the typed lanes of every alternative.
A lane that owns storage holds an empty handle in the inactive alternatives,
so releasing every lane releases exactly the live payload. One rule covers
each place where paths meet: branches, match arms and guards, an early `?`,
`getOr`, `mapErr`, a loop's back edge and its exit. A path moves an owner that
it acquired in that scope and copies anything it only borrowed. The storage
verifier checks the generated releases as before.

This profile adds the Transition loops (`foldWhile`, `iterate`, `loopFuel`
and `for`), `reduceSegments`, `scanSegments` and `badSegmentOffset` of
`std.segmented`, `tryFold`, folds with a composite state, structural equality of
tagged values and collections, `mapErr`, `toU8` and refined conversions, string
interpolation of every value that the launcher can print, `trim`, `split`, `sliceBytes`,
`distinct` of Int, Rune and String, `sort`, `sortBy`, `sum` and `product` of
any number type, and elementwise `+ - × ÷` on sequences and rank-one arrays of
one number type. Two arrays need the same fixed length, or one that `lengths.rs`
traces to the same place, such as a name in the signature of the entry. There the
program compares the lengths once before the loop, and a difference is reported
as an internal error of the compiler. An Int sequence does not mix with an F64 one. A loop
over segments checks all offsets first. Then it runs one inner loop for each
segment, which starts from the seed. Local closures are
inlined, so they may capture borrowed storage. A rank-one Int array is an
Int span, and an array of another element has the storage of the `Seq` of that
element. Fixed extents are checked at run time where the interpreter checks
them.

`extents.rs` decides every extent that a declared type fixes: the types prove
it, the program compares it, or the build is refused. An extent that no
decision covers is an internal error. The entry's result is compared at every
return, inside products, tagged values, sequences and map values, and against
an extent that an input names. `mapInsert` compares the value it stores. A
fixed extent inside a nested value is still refused in an ascription, a
constructor, a record update and loop state. The launcher compares the inputs
that share a named extent before the entry starts. `send` compares a message with
the item type of its channel before anything else, so `receive` needs no check.

An interpolation that starts with a String, such as `f"{all}{line}"`, appends
the other parts to that text in place if no later step reads it, so building a
text in a loop copies each byte a bounded number of times. Text owners have the
allocation of byte owners. This needs a package with `text-extend`.

Scalars, `String` and `IOError` have helpers of their own. Any other value is
copied into a block with one row, and the runtime writes its text from the
layout that a result of its kind would have. This needs `value-text`. A value
that holds a `Path` is refused.

Row origins (`std.table`, and `withRows`, `project`, `mask`, `select`, `join`,
`leftJoin`, `zipAligned` and `values` of `std.origin`) carry no witness at run time. One
pass before lowering (`erase.rs`) gives a branded value the type of its content:
a scope runs its callback in place, `select` is `filter`, and `zipAligned` is a
loop that pairs items and still compares the lengths. This rests on the type
checker, which refuses a mix of two origins and a value that leaves its scope;
`run` compares the witnesses too. A program whose only ordered operations are
these needs no `--native-effects`. The origins of parameters and tenants are
refused.

`join` and `leftJoin` call `nc_rows_match_v1`, which needs `rows-match`. It
indexes the right rows by key, counts the result, allocates it once and copies
both sides. A refused allocation is the ResourceLimit of the interpreter, and
not the HostAbort of other operations. Keys are those of tables.

The codecs of `std.schema` (`codecs.rs`) call `nc_schema_read_v1` and
`nc_schema_print_v1`, which need `schema-codecs`. A reader returns a block whose
only row is the whole Result, and the program reads its lanes from there, so no
helper needs a number of results that depends on the record. A printer gets a
copy of the record in a block. The layout of the record is a constant of the
program, from its type without the bounds of an Int; the revision is a value, so
"invalid codec revision" stays a failure at run time. `schema.compare` compares
the layouts while the program is compiled. A Result with more than 256 lanes,
such as one of a record with 255 Int fields, is refused by the name of the
codec.

Sorting is stable. It computes the order of the keys as an Int span, then
picks items by it, so one pair of helpers serves every item layout.

A `bytes.Builder` keeps all its bytes in one `Bytes` owner. An append moves
that owner and grows it in place if no later step reads the old builder, and
copies it otherwise. The allocation of raw bytes is larger than their length;
`runtime/native_cpu/bytes_layout.rs` computes it from the length alone, so the
owner stays an address and a length. Free one only with
`nc_bytes_release_v1`, never as text.

Equality compares each lane of the operands' common kind. The kind picks the
comparison: maps and sets by key in any order, sequences element by element.
A block cannot tell which applies, because `mapEntries` and `setItems` return
the table's own block, index included.

`Bytes` are `buffer<byte>`, an owned lane with the rules of `buffer<utf8>`,
with or without effects. `Utf8Error` is one word, the offset of the first
invalid byte. Text and bytes have the same storage, so `encodeUtf8`,
`decodeUtf8` and every slice return a view of their source and copy nothing.
A view is copied where it leaves the scope of its source, by the rule above.
The chunk decoder of `std.bytes` returns two owners instead, because its text
may join a character carried from the last chunk. Offsets into a String count
characters and offsets into Bytes count bytes. A byte builder
holds one owner with the bytes of every chunk so far, and an append extends it
in place when nothing reads the old builder again, and needs a package with
`bytes-extend`. Two builders are equal if their capacities and their bytes
are, however the bytes were appended. A package must
advertise `flat-bytes` for these
operations, for Bytes arguments, and for Bytes results without effects.
`decodeUtf8Lossy` returns an owned copy and needs `utf8-lossy`. Joining strings
and reading or writing `std.json` need `text-tokens`. `find` needs `bytes-find`, and `sha256Hex`
needs `sha256`. The F64 functions of `std.math` need `f64-functions`. `upper`, `normalize`, graphemes
and the properties of letters need `unicode-text`. `std.regex` needs `regular-expressions` and gets the launcher
`native-regex-v1`. `formatTimestamp` needs `timestamp-text`. A random key is stored as Bytes with one encoding for each key,
but stays a type of its own. Keys, `derive` and draws of Int need `random-keys`. A collection can hold
Bytes, and tasks can pass them, with `bytes-rows`: its rows store them as they
store a String, but never read them as text. Joining those Bytes needs
`bytes-join`. A `Seq U8` holds one row for each byte, so converting it to
Bytes or back copies, and needs `bytes-pack`.

`serializeSorted` of any other table than one of Int, Rune and String calls
`nc_rows_json_v1` with a layout that is a constant of the program, as text of a
value does (`codecs.rs`). It needs `sorted-values`. That layout keeps an array
of rank one apart from a `Seq`, since its JSON has a shape. A value that holds an
IOError or a RandomError, in a program with effects, is refused by the name of the operation.

A type can contain itself directly, in a box, or below a Seq, Map or Set. Then
the lanes of its boxes and collections are shared: each has a block of its own
that counts its owners. `Layouts::finish` marks them from the type alone, before
the launcher knows any value. All other types keep their collections in the arena
of the block around them. Programs with shared lanes need `rows-boxed`.

An error set has the cases of its members side by side. A member that contains
itself directly has one alternative there, which holds its box. So `?` moves the
box into the set without opening it, and a pattern on one of its constructors
tests the alternative and then the box. Its text is that of the box: the launcher
prints a case without a name as its field. Such programs need `boxed-members`.

Values of recursive types are compared and used as keys like any other. Their
depth costs no stack: below 16 collections and boxes the runtime keeps a list in
the heap, and memory for it can be refused. If the row layouts of a type nest
deeper than that, which includes every recursive type, `Layouts::deep` says so.
`=` then calls `nc_rows_same_deep_v1` or `nc_rows_equal_deep_v1`, and a lookup
`nc_rows_seek_key_LANES_v1`, whose last result is the refusal. The other helpers
for keys report it like every refused allocation. These programs need
`rows-deep`. The packaged runtime must advertise `flat-values`.

### Composite keys

A key of one word or String goes to its helper as `(text, word)`. Every other
key goes there as its lanes, and is hashed and compared lane by lane. This needs
`composite-keys`. How many lanes of a row are the key is part of its layout: a
set of `(A, B)` and a map from A to B have the same lanes, but not the same
descriptor. A helper that builds a table therefore takes the layout of its
result, never that of its entries.

A declaration has one signature, so the name of a helper that takes a key spells
its lanes: `nc_rows_find_key_tw_v1` takes a text and a word. The letters are `w`
for a word (Int, Rune, Bool or tag), `t` for text, `b` for Bytes, `s` for a span
of words and `r` for rows. The runtime has one function for each of `find`,
`place` and `remove`, which reads as many words as the key of the passed layout
has. The words of a wrong key would be read without an error, so nothing takes
the name on trust:
- the name and the descriptor come from one function (`Item::row`);
- `rows::admitted` computes the signature from the name, and refuses the
  declaration unless every call passes a constant layout with exactly that key;
- the storage verifier compares the loans with those that the name implies.

A table can also be built from entries with another layout, lane by lane. A key
of one word or String then still has the hash of its cell, because lookups use
that one.

### Lanes of cases that are not selected

`padding` fills a scalar lane of a case that is not selected. It is zero, but
`merges.rs` may put any value in its place unless a call, store, return or
equality can read it, because those take all lanes of a value. The number of a
case inside such a lane is a constant zero instead, which `widen` relies on. An
operation that reads unselected lanes must be added to `Values::observed`.

### Elements that own storage

A sequence or map may have elements of any admitted type. A row is the
element's lanes in order: a word for a scalar or tag, and an offset and a
length for a String or a collection, whose rows lie in the same arena. The
whole value is still one block with one owner, however deep it is. A nested
collection that is read is an ordinary two-word handle that borrows from the
block, and storing one copies its rows in.

The schema of such a block is the address of a descriptor in the module's
static data, which gives the kind of each lane and the descriptor of each
nested collection. The language allows a variant to contain itself only below
a `Seq` or `Map`, and its descriptor then refers back to itself.
Helpers copy and compare rows by descriptor. Generated code picks the
comparison from the type, as above.

### Updates in place

`seq.append`, `concatSeq` of a literal, `mapInsert`, `mapRemove`, `setInsert`
and `setRemove` take the old owner when nothing reads it, or a view of it,
afterwards. The helper extends that block and returns it. Rows and arena
double when they are full, so building a collection one item at a time copies
linearly many bytes. Replaced bytes are dropped once they fill half the
arena. A read that may still follow makes the update copy instead.

`uses.rs` finds the last read of each lane in the plan. Reads in another arm
of the same branch do not count. An owner from outside a loop, a guard or a
short-circuit is not taken inside it, and an argument is never taken. A join
likewise moves an owner from before the branch into its result, and leaves an
empty owner in its place.

The storage verifier does not trust that analysis. A taken owner is dead, so a
read that the analysis missed is a verification error and the build is
refused. Programs that need nested rows or an update in place require a
package with `flat-nested`.

### Values that move out of a map

`mapGet` returns a view into its map, so changing the found value would copy
it out and `mapInsert` would copy it back. Instead `nc_rows_swap_v1` exchanges
it with an empty owner, the update extends it in place, and a second exchange
stores the result. A value of at least 512 bytes then has its own allocation,
which its map releases; a smaller one is copied into the arena as before. A copy
of the map always copies the content, so two maps never share storage.

`lower/moves.rs` allows this only if every later read of the map is a
`mapInsert` or `storeOptionalEntry` under the same key, at most one of them
runs, and none is in a loop or guard that the move is outside of. Two keys
are the same if they are one slot, equal constants, or the same field of the
same value. Other fields of the row that are still needed move too, and a
String is copied, since it has no room to grow. Anything else copies as before.

The exchange takes the map. The one with the hole has no name in the program,
so a read that the analysis missed refuses the build. The verifier does not
check that the keys are the same. These programs require `flat-moves`.

## Ordered array reference path

`Program::native_array` lowers the ranked plan or integer vector graph
into verified whole-buffer kernels, one call per operation. `NativeArray` binds
input metadata from the production flat or shaped binder. Bindings can
reuse the same verified module at different sizes. `BoundArray::run` checks
each operation's shape after its predecessors succeed, then calls the
kernel. This keeps later broadcast failures behind earlier arithmetic
failures without evaluating or allocating the later stage. The buffer
loader admits payloads in the plan's input order.

Steps with equal kernels share one function, which has the name and origin of
the first of them (`native_ssa/shared.rs`). Kernels are equal if everything
their lowering reads is equal: the operation, element, argument roles, ranks
and constants, with slots numbered by first use. Of the step, lowering gets
only this key, a name and an origin, so a value it needs cannot be missing from
the key. Extents are arguments.
Each step keeps its own operands and diagnostics. It lists the function's
failure sites, and the launcher looks a site up in the step that it ran.
Every build checks that a step's own roles imply the signature and storage
contract of its function, and that it lists the sites which that function
returns and none that another one returns. Reverse passes do not share yet.

For each invocation, flatten operand scalars/buffers, then the optional
private staging buffer, then the bound scalar metadata, in the private
ABI's signature order. A buffer word pair starts at logical element zero,
including for an admitted nonzero source offset. Pass a disjoint initialized
stage; a failed invocation never publishes it. `positive` returns the valid
prefix count, and its consumers see only that prefix. Public ABI negotiation,
pointer byte/address checks, storage and final publication stay in the
launcher. A public boundary without dynamic result support must refuse
variable-sized outputs there. An entry may publish records and tuples of
whole slots in stock rendering order; the fusion planner treats each field
as observed after the last stage, so a published value is never internal to
a fused region. A result that aliases an input still needs
an independent copy before owned publication.

Matrix products use two input buffers, one private output buffer, then
`[batches, rows, depth, columns]` as I64 arguments. The stage binder checks
contraction and batch extents before preparing output. The kernel checks
all three buffer lengths, then visits each row-major cell and accumulates
its depth terms in order. The cell lane is independent of the depth index.
Integer multiply and accumulation have distinct sites and diagnostics;
floating multiply and accumulation have distinct sites and share the
interpreter's non-finite matrix product diagnostic. Zero depth writes the
additive identity without reading either operand. The complete matrix
stage precedes any following reduction. Authored axis swaps materialize a
canonical buffer; raw noncanonical views still refuse at ABI admission.

F64 `exp` over a dense operand writes a private output in row-major
logical order and reports the first non-finite lane; the rank-zero form
uses lane 0. As with arithmetic stages, a failure publishes nothing and
stops any later stage. Fusion treats `exp` as a region barrier. `sqrt` works
the same way at either width.

`einsum`, `layerNorm`, `softmax`, `causalSoftmax`, `crossEntropy`, F64
`attention`, and reverse passes use
one kernel form: read-only operands, private zeroed buffers, then `i64`
extents. The kernel derives its strides from the extents and checks every
buffer length against them. `checked.sqrt` is the correctly rounded square
root at either width, `checked.hypot` calls the C library function that `f64::hypot`
binds, and `sign.bit` separates the two signed zeros; F64 `layerNorm`
needs all three. F32 `layerNorm` follows the interpreter's own binary32
formula and needs only the root. Fusion treats each of these stages as a region barrier.

Integer vectors use the same kernel form for everything except `positive`,
`sum`, `length`, `take` and integer arithmetic. Each kernel is at least as fast
as stock Rust, up to a constant factor:

- `windowSum` slides when `max|x| × width` fits `i64`. Otherwise it still slides
  over each window whose own absolute values add up to an `i64`, and adds only
  the others cell by cell, which finds the first failure.
- `∑i,j` normally takes linear time, also when it fails, if the least and greatest
  value show that no operation of a term overflows. Power sums give the result
  if no partial sum can overflow, and otherwise the sum of each row. Only a row
  whose partial sums may overflow is added pair by pair. The least and greatest
  partial sums of each power bound them, so large terms that cancel in each row
  are no problem. If there are many such rows, or a term may overflow, it can
  still go over all pairs.
- `frequencies` indexes a table directly when the keys span fewer integers
  than it has buckets, and hashes with linear probing otherwise. It changes
  the multiplier and restarts if probing exceeds a budget linear in the input.
- `sort` and `keysByCount` use a stable radix sort with 11-bit digits of the
  distance from the least key. It takes one pass for each digit of the widest
  distance, and none when the input is already ascending or descending. It
  needs one spare buffer of the input's length and 2,048 counts. When `take k`
  is the only reader, directly or through `reverse`, a heap of `k` cells
  replaces it if `k` is at most a thirty-second of the length. A longer
  prefix sorts everything in a second spare buffer and copies its part.

F64 cells are `f64`, an integer operand is converted first, and sums start
at -0 as the reference does. Fusion treats each of these stages as a region
barrier. Top-level contract clauses are not lowered to SSA: they are
entry-boundary checks in the packaged launcher, evaluated by the same
`contract_rules` source as the interpreter and stock Rust. A promised slot
is always published, so fusion keeps it materialized and buffer reuse never
overwrites it. The in-process kernel runner refuses contracted entries
rather than running them unchecked.

For dense ranks two through eight, [axis reductions](../../notes/language/native-cpu-axis-reduction.md)
iterate output cells in row-major order and report the failing input's
logical index. A zero-length reduction axis contributes the additive identity.
The [view and gradient profile](../../notes/language/native-cpu-views.md)
describes retained roots, materialization and reuse restrictions. It also
covers the checked integer vector `take` prefix view, which emits no kernel.

### Maps

`map` and `mapRows` keep the plan's interval: an `Each` stage, the ordinary
stages of the body, and a `Stack` stage. The launcher runs the whole body for
one item before the next, so the first failing item, step and lane are the
interpreter's, and every kernel, view and guard that works outside a map works
inside one. A map inside a map is an interval inside an interval. With no
items nothing in the interval runs, and the result's axes come from the plan.
Private buffers of a finished item are used again by the next one.

`native_ssa/map.rs` also lifts a body over a leading axis of items when each
of its operations has such a form: arithmetic, `abs`, `exp`, `sqrt`, sums, slices,
axis swaps, reshapes, equal-batch matrix products and nested maps. After the
first item the launcher runs the lifted body on blocks of about 16,384 cells.
It reruns a block with a failure one item at a time, so a lifted stage never
reports anything. Other bodies, such as `softmax` of a row, always run one
item at a time. The in-process kernel runner refuses maps.

## Opt-in pointwise fusion

`tessera build --backend cranelift|llvm --native-fusion` adds a fused
implementation of eligible straight-line pointwise stages, optionally ending
in `sum`. The default build still emits only the ordered path. A fused region
uses equal-shaped dense operands and scalar broadcasts. If the runtime shapes
differ, the ordered schedule handles their broadcasts and failures. A guard,
input admission, retained call, alias, filter or layout change ends a region. An
intermediate read outside the region stays materialized.

The fused implementation evaluates one logical lane at a time with typed
SSA values, preserving each operation's width and the left-to-right sum
starting at positive zero. The success path traverses the arrays once. Upon
an arithmetic failure it replays pointwise prefixes in source-stage order,
scanning logical lanes from zero for each prefix. This recovers the original
site and first lane. If all pointwise prefixes succeed, the saved reduction
lane is the first failing accumulator update. The stages of a region have
failure sites of their own in the fused kernel, because two of them may share
an ordered one. Replay uses no intermediate
array buffers. A dense result has just its private output buffer; an eligible
reduction needs no dense staging. Failure publishes no result.

For the build/run comparison hook see the
[launcher guide](../../runtime/native_cpu/launcher-v1.md#compare-ordered-and-fused-builds).

## Examples

Loop and exit join, with block arguments on both the entry edge and backedge
(`wrap.add` is deliberately modular, unlike Tessera's checked `+`):

```text
bb0(%0: i64):
  %1: i64 = const 0
  %2: i64 = const 1
  jump bb1(%1)
bb1(%3: i64):
  %4: bool = cmp.lt %3, %0
  branch %4, bb2(), bb3(%3)
bb2():
  %5: i64 = wrap.add %3, %2
  jump bb1(%5)
bb3(%6: i64):
  return (%6)
```

Replacing `bb1(%5)` with `bb1()` is invalid (missing argument). Returning
`%5` directly from `bb3` is invalid: the zero-iteration path never defines it.

Checked arithmetic and a lazy failure edge (`site0` records the authored
operation, including the helper span when inlined):

```text
bb0(%0: i64, %1: i64):
  %2: i64, %3: bool = checked.mul %0, %1
  branch %3, bb1(), bb2(%2)
bb1():
  fail site0
bb2(%4: i64):
  return (%4)
```

Branching on `%2` is invalid (`i64` is not `bool`). Naming a missing failure
site, or using `fail` in a function not declared fallible, is invalid.

A function that writes an element declares `write-memory`. A caller of a
host callback whose signature declares `host` and `write-memory` must declare
both, even for a call in only one branch:

```text
%4: bool = store %0[%1], %2
branch %4, bb1(), bb2()
…
bb2():
  call fn1(%0)
  return ()
```

Passing an `f64` to `store` with a `buffer<i64>` is invalid. A signature
with only `read-memory` does not permit either the store or the callback.
