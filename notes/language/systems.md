# System interfaces and testing

Design for `bn-3hi0`, `bn-1tsj`, `bn-20yq` and `bn-3kqi`. Use the
[execution rules](execution.md) for evaluation and failure and the
[observation protocol](../observability/README.md) for recording. All
interfaces without implementation notes are proposed.

## Three kinds of randomness

**Pure keys.** A key identifies a generator version, root seed and ordered
path of typed labels. `derive(key,label)` returns a child; `split(key,n)`
enumerates integer children `0..n-1`. Distinguish text `"1"` from integer
`1` and nested labels from concatenated strings. A draw additionally binds
distribution version, parameters, logical row-major element index and
per-element retry number. Choose a published counter-based generator such
as Philox4x32-10 for numerical sampling after pinning reference vectors,
label encoding, counter bounds and distribution transforms. Never wrap a
counter into another stream. A key is reusable: identical requests repeat
the same output. Warn on likely accidental reuse; never advance hidden state.

```tessera
windowKey(root, step, row) ← derive(derive(derive(root, "batch"), step), row)
```

Step 17 row 2 gets the same offset whether sampled alone, after validation
or by a different worker. A rejected bounded-integer draw retries only that
element. Require unbiased integer selection, with an error for an empty
range. Persist generator and distribution versions, labels and next
absolute step. Reject unknown versions on resume. Freeze integer vectors
and test reordered batches, CPU/device agreement, zero extents and retry
boundaries. Floating transforms need a declared rounding policy; do not
promise identical transcendental results across libraries. A different
generator will not reproduce the Python driver's sequence from the seed
alone. Import explicit batches for comparison.

**System seeds.** `systemSeed()` requires `random.system` and returns
`Result Key RandomError`. A virtual provider supplies a deterministic
ordinary seed. Keep simulation scheduling, injected faults and application
draws on separate labeled streams. Increasing diagnostic sampling must
leave all three untouched.

**Secure operations.** `std.crypto` delegates to maintained libraries and
OS entropy. Prefer opaque keys and high-level operations; expose
`secureBytes(n)` as `Result (Secret Bytes) EntropyError` with a separate
`crypto.entropy` effect. No user-supplied numerical generator, fallback
seed or partially initialized result. On provider failure return an error.
The toolchain's `Cargo.toml` and `Cargo.lock` pin the deployed providers.
Only the production OS-backed provider can create runtime handles; fixed
RFC vector keys exist only in Rust unit tests. Exact replay requiring
production secret material is unavailable.

Secrets cannot be formatted, compared by ordinary equality, hashed into
logs, inspected or serialized by generic codecs. Propagate restrictions
through derived values. Delegate secret storage, disposal and permitted
public outputs to reviewed bindings. Do not promise erasure for arbitrary
managed copies. Acceptance: deny entropy, try a numerical key at the secure
boundary and attempt to interpolate a secret. Expect a typed failure,
a type error and a disclosure diagnostic respectively. Validate provider
bindings with their published functional test vectors.

The [scalar type system](../../TYPES.md#secret-types) enforces these disclosure
restrictions before dispatch. A product or nominal variant containing a
Secret type is classified as a whole. Selecting an independent public field
can still supply a public result; a derived size of a classified sequence
retains its classification. JSON admission, result display, inspection and
coverage do not provide alternative ways to access classified values.

### Secure provider v1

Edition 1 ships `std.crypto` in the ordered CPU interpreter:

| Import | Signature |
|---|---|
| `secureBytes(n)` | `Int → Result (Secret Bytes) EntropyError` |
| `entropyStatus(request)` | `Result (Secret Bytes) EntropyError → Result Unit EntropyError` |
| `generateSigningKey()` | `() → Result SigningKey EntropyError` |
| `publicKey(key)` | `Result SigningKey EntropyError → Result Bytes EntropyError` |
| `signMessage(key, message)` | `(Result SigningKey EntropyError, Bytes) → Result Bytes EntropyError` |
| `verify(key, message, signature)` | `(Bytes, Bytes, Bytes) → Bool` |

`secureBytes` and `generateSigningKey` require `crypto.entropy`. With
`tessera run PATH INPUT --crypto-entropy`, the launcher binds the OS
provider; package `[grants]` tables must also give `crypto_entropy = true`.
Rust launchers can bind `crypto::OsEntropyProvider` or call
`StreamProvider::with_os_entropy()` and grant `EffectGrants::crypto_entropy()`
at the operator, package and delegated levels. Without a binding, preflight
reports `missing_provider`. Without all grants, the request returns
`Err(Denied)` before allocation or OS dispatch. `secureBytes` accepts
lengths from zero through 1,048,576 inclusive and returns `InvalidLength`
outside those bounds. Allocation or OS failure returns `Unavailable`; a
failed fill discards its buffer without returning any bytes.

The toolchain pins `getrandom` 0.4.4 for OS entropy, `ed25519-dalek` 2.2.0
with zeroization for Ed25519, and `zeroize` 1.9.0 for owned entropy buffers
and the temporary seed. The interpreter shares ownership of handles and
disposes of the provider value on the final release. This does not promise
erasure of all compiler, process or operating system copies. Neither
handle can be imported, exported, compared or serialized. `entropyStatus`
reports only a request's outcome. `publicKey` and `signMessage` accept the
same opaque generation result and propagate its error or return public
32-byte keys and 64-byte signatures, respectively. `verify` uses the
provider's strict verifier and returns `false` for malformed inputs or
verification failure. Provider conformance is tested with
[RFC 8032, §7.1](https://www.rfc-editor.org/rfc/rfc8032#section-7.1).

The numerical seed capability cannot authorize secure entropy, and
simulation does not bind a secure provider. Inspect, coverage and replay
recording refuse execution that can hold either secret type. Effect traces
do not record secure entropy calls.

### System seeds and simulation streams v1

Use `tessera random system-seed` to request an OS seed and print its numerical
key as JSON. The command explicitly binds the OS provider for that single
request. Save the resulting key to replay the draws. If the OS request fails,
the command exits with an error and produces no key.

Rust launchers can bind `modules::OsSeedProvider` or a virtual provider to
`EffectBindings`, then call `system_seed()`. Provider support for
`Capability::RandomSystem` is independent of authority; each of the operator,
package and delegated grants needs `EffectGrants::random_system()`. The
manifest grant spelling is `random_system = true`. `system_seed()` returns
`Result<Result<Key, RandomError>, ExecutionFailure>`: missing support is
`missing_provider`, denial is `RandomError::Denied` without dispatch, and OS
failure is `RandomError::Unavailable`. No other seed source is consulted.
In Tessera, import `std.random.systemSeed` and call `systemSeed()` to get
`Result Key RandomError`. `isOk` tests the result, and `std.random.seedKey`
extracts the key on success (a failed result is a checked precondition
failure for `seedKey`). In the CLI, `run` and `inspect` bind the OS provider
and grant `random.system` only with `--random-system`. Package restrictions
still apply. A top-level returned `Err` makes the CLI exit unsuccessfully;
an error inside a record or tuple remains a value.
For `simulation::World`, opt into `ProviderVersion::RandomSystemV1` in the
world config and permit `EffectGrants::random_system()` at each grant layer.
`World::run` then dispatches to the same virtual stream as `World::system_seed`;
a successful dispatch consumes one event. Missing support and denied requests
never consult the OS or advance the virtual seed sequence.

A simulated run can use `SimulationStreams::new(&root)` and assign the
`application`, `scheduler`, `faults` and `diagnostics` keys to their respective
consumers. These append the text label `"simulation/1"` followed by the
corresponding role name to the supplied root. Each consumer owns its draw
indices. `streams.seed_provider()` creates a deterministic provider starting
at index zero. To combine it with virtual files and output, pass it to
`VirtualProvider::with_seed_provider`. A default `VirtualProvider` has no
seed source.

The virtual provider uses the application key's Philox stream prefix below
followed by `system-seed/1` and a zero byte. Each successful request uses the
next `u64` index and retry zero, returning the full output word as the root
seed of a new numerical key. A denial does not advance the index. After
`u64::MAX`, further calls return `RandomError::Exhausted`. Recreating the
provider from the same run key restarts the sequence. Neither OS-seeded nor
virtual numerical keys and providers are a secure entropy API.

### Numerical sampling v1

`tessera random` and the Rust `tessera::random` module implement pure integer
and unit-float draws on the CPU. The CLI reads and writes JSON. Create a key with
`tessera random key 123`; derive a child with
`tessera random derive key.json '{"text":"batch"}'`. `random split key.json 3`
returns the array of children labeled `{"int":0}`, `{"int":1}`, `{"int":2}`.
Derive, split, and draw accept `-` for standard input. A seed is a `u64`,
an integer label is an `i64`, and text preserves its exact UTF-8 bytes.

Pass a JSON array of requests to `tessera random draw requests.json`:

```json
[
  {
    "key": {"generator":"philox4x32-10/1","seed":123,"path":[{"text":"batch"},{"int":1}]},
    "distribution": {"version":"uniform-i64/1","lower":-10,"upper":20},
    "shape": [2,3]
  }
]
```

The output is `[[16,7,-6,-7,2,-7]]`, one flat row-major array per request.
Add `"coordinate":[1,2]` to request only the last element, still returned
inside an array. `[]` is a scalar shape; any zero extent makes the array
empty. A draw rejects invalid coordinates, shapes whose nonempty element
count exceeds `u64`, and `lower >= upper`. The batch accepts at most one
million output elements and 8 MiB of input JSON. Within a batch, a request
that repeats any index with the same key and distribution version and
parameters warns on stderr. Repeated draws still return the same values.
Save the request to replay; unknown generator and distribution versions are
rejected. Keep 64-bit JSON integer tokens exact.

Version `philox4x32-10/1` uses the 10-round Philox4x32 generator, checked
against the [Random123 known-answer vectors][random123-vectors]. Stream
selection feeds the following bytes to unkeyed BLAKE3, in order:

* The ASCII domain `tessera.random/philox4x32-10/1` followed by a zero byte.
* The seed and label count as little-endian `u64`.
* Each label in order: byte `0` plus little-endian `i64` for an integer;
  byte `1` plus little-endian `u64` byte length and the UTF-8 bytes for text.
* ASCII `uniform-i64/1` followed by a zero byte, then `lower`, `upper` as
  little-endian `i64`, or ASCII `uniform-f64/1` followed by a zero byte.

Read the first 12 digest bytes as three little-endian `u32` words. The
first two words form the Philox key. The four counter words in order are
the low and high halves of the `u64` logical index, retry number, and the
third digest word. Combine output words 0 and 1 as the low and high halves
of a `u64`. With `width = upper − lower`, reject candidates below
`2^64 mod width`; otherwise return `lower + candidate mod width`. Retries
use numbers 0 through 255 and fail if all candidates are rejected. Neither
index nor retry carries into any other field. Distinct stream inputs can
collide in the finite 96-bit stream identifier.

Use `{"version":"uniform-f64/1"}` for a unit draw. Read retry zero, discard
the 11 low bits, and multiply the resulting integer by `2^-53` in IEEE
binary64. Both the integer conversion and the scaling are exact in
round-to-nearest, ties-to-even; no intermediate rounded 64-bit integer
conversion is used. The possible values are `0`, `2^-53`, …, `1 − 2^-53`,
each with the same number of preimages. This policy involves no
transcendental functions. A draw batch can mix the two distribution versions.

Shape and coordinate select indices; they do not change the stream. Use a
stable label or an absolute index for each logical event so reordering or
partitioning work leaves samples unchanged. The Rust API prepares a draw
once and reads any `u64` index without allocating an array. This numerical
interface currently runs on the CPU. The separate edition-1 `std.random`
module exposes the same distributions in `tessera run` and in native builds:

| API | Behavior |
|---|---|
| `key(seed)` | Create a `Key` from a nonnegative `Int`. |
| `derive(key, label)` | Append a `String` or signed `Int` label. |
| `split(key, count)` | Return `Seq Key` with labels `0` through `count − 1`. Accepts `0..=1000000`. |
| `uniformInt(key, lower, upper)` | Draw an `Int` in `[lower, upper)` at index zero. |
| `uniformIntAt(key, lower, upper, index)` | Draw from the same integer distribution at a nonnegative logical `Int` index. |
| `uniformF64(key)` | Draw an `F64` in `[0, 1)` at index zero. |
| `uniformF64At(key, index)` | Draw from the same unit distribution at a nonnegative logical `Int` index. |
| `saveKey(key)`, `restoreKey(json)` | Encode a `Key` to versioned JSON text or restore it. Unknown generator versions fail. |

For example:

```tessera
use std.random as random

main(seed, row)
  : Int × Int → Int
  effects
  ←
    batch ← random.derive(random.key(seed), "batch")
    child ← random.derive(batch, row)
    random.uniformInt(child, -10, 20)
```

All operations in the table are pure. Invalid bounds, indices and saved
keys fail with a checked precondition error. The saved format is the same
as the numerical CLI and preserves the full unsigned 64-bit seed, including
keys returned by `systemSeed()`. `restoreKey` refuses JSON that repeats a
field. A JSON argument to a `Key` parameter is the key object itself, and there
the last of a repeated field counts. Repeating a `.tes` draw returns the same
result, and nothing warns when a key is used twice. Use the numerical CLI or
Rust API for full-width indices, or the CLI for shaped draws. Native builds do
all of this with the generator that `run` uses.

`Key` and `RandomError` refer to numerical sampling only. `random.system`
does not grant [secure entropy](#secure-provider-v1).

#### Reproducible window offsets

A `windows/1` sampler binds a root key, corpus length, and full window
length. Version 1 fixes the offset transform to `uniform-i64/1` over
`[0, corpus_len − window_len + 1)`. It rejects zero window length, windows
longer than the corpus, and a start count above `i64::MAX`. For a row and
absolute step, append `"batch"`, the step, and the row to the root path
using the typed labels above. Draw at element index zero. Step and row
are nonnegative `i64` labels, independent of the worker and request order.
The sampler returns starts; the caller supplies the corpus and can slice
the indicated full windows. The existing Shakespeare driver uses
65-token windows for 64 next-token predictions per row.

Pass `{sampler, positions:[{step,row},...]}` as JSON to
`tessera random windows REQUEST.json` to address rows independently. The
result contains the offsets in request order. To sample contiguous steps
and advance a checkpoint, pass this to `tessera random window-next REQUEST.json`
(both commands also accept `-`):

```json
{
  "cursor": {
    "sampler": {
      "version": "windows/1",
      "key": {"generator":"philox4x32-10/1","seed":123,"path":[{"text":"fixture"}]},
      "corpus_len": 100,
      "window_len": 65
    },
    "next_step": 17
  },
  "steps": 2,
  "rows": [0,1,2,3]
}
```

The result includes `rows`, `offsets: [[22,30,13,26],[12,13,18,22]]`, and
the cursor with `next_step: 19`. Save the returned `cursor` after
consuming the offsets and use it in the next request. The key retains
the generator version and labels; the window sampler version fixes the
distribution version and its parameters. Unknown versions fail to decode.
Sampling the final `i64::MAX` step advances the cursor to the exhausted
sentinel `i64::MAX + 1`; it can be restored, but cannot advance further.
Zero steps leave the cursor unchanged, and zero rows give an empty offset
array per step. CLI requests are limited to 8 MiB of input and one
million steps or offsets.

To compare against the Python training driver, save the full `window-next`
response to a file and pass `--batch-offsets FILE` to `examples/batched.py`.
Use the driver's corpus length, a window length of 65, and rows
`[0,1,2,3]`. The offsets must cover the run's absolute steps, including
after a model restore. Supply the file again when resuming an explicit-batch
run. The driver's usual Python generator stays available for runs without
explicit offsets. `python3 tests/random_parity.py target/debug/tessera`
checks the shifted Python inputs using the saved offsets on a synthetic
corpus, without a model or GPU.

[random123-vectors]: https://github.com/DEShawResearch/random123/blob/main/tests/kat_vectors

## Standard library

Keep the implicit prelude small: fundamental types, `Some`, `None`, `Ok`,
`Err`, arithmetic, comparisons and established pure array primitives
including `sum`, `length`, `sort`, `take` and `map`. Publish the exact list
per edition. Keep host access, random seeds, statistics, codecs and domain
libraries explicit. A local declaration can shadow a prelude name with a
warning; explicit conflicting imports require aliases. `std` is reserved,
versioned with the toolchain and visible in the build dictionary.

Edition `1` publishes its exact named prelude through `tessera prelude`
or `tessera prelude --json`. Operators and grammar words are syntax rather
than named imports. The edition reserves names such as `map` and `Some`
before all frontends can execute them; the prelude list is not a target
support catalogue. CLI warnings go to stderr; editors receive a warning
at the shadowing declaration. A conflicting explicit import (including
one introduced by `(*)`) must use a non-conflicting alias or be qualified.

The toolchain embeds the standard library as Tessera source. Edition `1`
ships `std.array` (`sum`, `length`), `std.math` (`square`, `sqrt`),
`std.stats` (`mean`, `variance`, `stddev`), `std.random`, `std.linalg`,
`std.nn`, and the text, bytes and collections modules below:

```tessera
use std.array (sum as total)
use std.array as array

main(xs) ← ⟨total: total xs ∥ count: array.length xs⟩
```

These imports do not require a manifest, a lockfile or a fetch. An
ordinary package cannot claim the `std` root or dependency alias. Standard
modules use the same public-interface rules as other packages; re-exports
keep their defining origins. `tessera modules PATH --json` includes the
loaded toolchain package's edition and version. `tessera exports PATH
--json` identifies re-exported definitions by the same
`tessera-std:/<toolchain-version>/<edition>/<source-path>` origin.

The language server returns that URI from go to definition. An editor
with a read-only content provider for the `tessera-std` scheme can load
it with the request `tessera/stdSource`, parameters `{"uri":"…"}` and
a source-string result.

The array, math and statistics wrappers require no host capabilities.
Their irreducible operations are:

| Primitive | Inputs and result on CPU | Failure and target behavior |
|---|---|---|
| `sum` | Vector or rank-aware array → scalar of the element type, folded in logical order | Empty sum is zero; integer overflow or a nonfinite sum fails. GPU support depends on the whole graph. |
| `length` | Vector → `Int` in the integer-vector frontend, or a scalar of the element type in the rank-aware frontend | Empty length is zero. The rank-aware size limit keeps the conversion exact even in `F32`. Rank-aware lowering is CPU-only. |
| `sqrt` | Floating-point scalar or array → same shape and precision | Negative inputs fail. GPU support depends on the whole graph. |
| Arithmetic | Numeric scalars and arrays; scalar broadcast for statistics | Checked `Int`, finite `F64` or `F32`. Integer-vector division returns `F64`; rank-aware floating-point division preserves precision. Division by zero fails. |

These primitives are deterministic given their inputs and require no
simulation provider. The
standard statistics apply them directly: the mean divides by length,
population variance reuses that mean and divides the sum of squared
deviations by length, and standard deviation takes the square root.
An empty vector fails in the mean, and an overflowing or nonfinite
intermediate is an error. See [the CPU example](../../examples/std-stats.tes)
for the floating-point entry signature.

### Linear algebra and neural networks

`std.linalg` and `std.nn` expose typed, pure matrix wrappers. Dimensions
are inferred at each call; repeated dimensions must agree. Each function preserves its declared precision, including the
reverse pass for a caller's `grad`.

| Export | Matrix shapes and calculation | Checked failures |
|---|---|---|
| `std.linalg.project`, `projectF32` | Weights `[i,o]` and rows `[n,i]` → `[n,o]`; ordered `rows @ weights` in F64 or F32. Use `rows → project(weights)` in a pipeline. | The inner extents must match. A nonfinite product result fails; zero inner extent yields zeros. |
| `std.nn.layerNormRows`, `layerNormRowsF32` | Rows `[n,d]` → `[n,d]`; center each row and divide by `sqrt(population variance + 1e-5)` in F64 or F32. No gain or bias. | Width must be positive. F64 rescales to keep squares finite; F32 checks for nonfinite statistics. |
| `std.nn.scaledAttention` | F64 queries `[q,d]`, keys `[k,d]`, values `[k,v]` → `[q,v]`. Apply stable row softmax to `QKᵀ / √d`, then weight `V`. No mask or dropout. | Depth and key count must be positive. A nonfinite score or result fails, and the logical `[q,k]` score matrix is subject to the array size limit. |
| `std.nn.causalAttentionF32` | F32 scores `[t,t]` and values `[t,v]` → `[t,v]`. Normalize over positions up to and including each query, then weight the values. The caller computes and scales the scores (for example, `QKᵀ × 0.25` at depth 16). | The score matrix must be square and match the sequence extent of the values. Scores must be finite even outside the mask, and a nonfinite weighted result fails. |

These wrappers use the existing `@`, `layerNorm`,
`attention` and `causalSoftmax` primitives.
Inputs must be finite and ordinary array size checks apply. Use the
[underlying primitives](../../ARRAYS.md#transformer-attention) directly
for other ranks or normalization axes. CPU execution is covered by
regressions; optional GPU builds use the target's existing whole-graph
support and numerical policy.

The [imported attention example](../../examples/std-attention.tes) evaluates
an F64 attention loss and gradients with respect to inputs and weights:

```sh
echo '1 2 -1 3 0 4  0.5 1 2 -2 1 0.5' | tessera run examples/std-attention.tes -
tessera plan examples/std-attention.tes
```

### Text, bytes and collections

| Module | Exports |
|---|---|
| `std.text` | `lower`, `words`, `graphemes`, `toRunes`, `fromRunes` |
| `std.bytes` | `encodeUtf8`, `decodeUtf8`, `decodeUtf8Lossy`, `toU8`, `isOk`, `utf8ErrorOffset`, `utf8Or` |
| `std.collections` | `frequencies`, `distinct`, `mapFromEntries`, `mapEntries`, `mapInsert`, `mapRemove`, `mapGet`, `setFromItems`, `setItems`, `setInsert`, `setRemove`, `containsKey`, `serializeSorted` |

`words : String → Seq String` splits at Unicode 18.0.0 `White_Space`
scalars, omitting empty tokens. Punctuation remains part of a word.
`lower : String → String` applies Unicode 18.0.0 full default lowercase
mapping to the whole string. It can expand a scalar (`İ` to `i` plus
U+0307) and use surrounding context (Greek final sigma). The mapping is
locale-independent. `graphemes : String → Seq String` segments Unicode
18.0.0 extended grapheme clusters. None of these operations normalizes;
canonical equivalents remain distinct keys. Rune and byte conversions
are explicit; only `decodeUtf8Lossy` replaces malformed UTF-8.

These pure operations run in the CPU interpreter with typed entries and
JSON arguments. The host primitives need no simulation provider; the
native test runner and generated native/GPU kernels do not execute these
text and collection values. Existing prelude names still work and need an
alias when selectively imported from `std`. Use a qualified namespace to
keep their standard names. See [text and bytes](../../TYPES.md#text-and-bytes)
and [maps, sets and frequencies](../../TYPES.md#maps-sets-and-text-frequencies)
for the operation contracts.

```sh
echo '["A a b!"]' | tessera run examples/std-word-count.tes
# ⟨result: Map [("a", 2), ("b!", 1)]⟩
tessera plan examples/std-word-count.tes --primitives
```

### Library and host responsibilities

| Modules | Tessera responsibility | Host boundary |
|---|---|---|
| `array`, `math`, `stats`, `linalg`, `nn` | Compose pure functions, document shapes, failures and precision | Checked kernels, device dispatch and specialized math |
| `text`, `bytes`, `collections`, `json` | Unicode operations, containers and codecs | Pinned tables and vetted accelerated primitives |
| `path`, `fs`, `io`, `cli`, `env`, `time` | Typed wrappers, buffering and recovery | Scoped capabilities for actual operations |
| `random`, `crypto` | Reproducible numerical keys and typed provider interfaces | System seed, secure entropy and maintained libraries |
| `test`, `sim`, `observe` | Assertions, generators, models and typed queries | Test runner, event store and simulator |
| `net`, `http` | Scoped TCP and bounded HTTP/1.x | [Explicit transports and grants](../../GUIDE.md#bind-scoped-tcp-and-http) |
| `task` | Structured concurrency interfaces | Future scheduler integration |

The next host-interface slice is one file-to-text program. Expose each
runtime primitive with a typed signature, effects, supported targets and a
simulation status. No hidden host calls inside apparently pure wrappers.
Unsupported targets must identify the missing primitive before execution.

### Concrete interfaces

* `Path` preserves platform-native names. Conversion to display text can
  be lossy; never use a display string as an access token. Joining a child
  rejects rooted replacements. Lexical normalization cannot authorize an
  open. `std.cli.args()` returns native arguments excluding the executable
  name; `std.cli.decode` handles invalid text. `std.env.get` distinguishes
  absent from denied. `std.io.print` and `std.io.printError` append a
  newline to their independently granted stdout and stderr streams and
  return a result, including `BrokenPipe` for closed readers. See
  [native paths and process inputs](../../GUIDE.md#native-paths-process-inputs-and-standard-streams).
* Edition 1 offers bounded file and stdin reads in `std.fs` and `std.io`.
  Use explicit byte limits for untrusted input; `std.fs.readText(path)`
  and `std.fs.tryReadText(path)` default to 8 MiB. Text is strict UTF-8
  with no newline translation. The decoder carries partial code points
  between chunks and reports the original zero-based byte offset of
  malformed or truncated input. Both providers distinguish EOF, short
  progress, interruption and no progress. See
  [bounded reads](../../GUIDE.md#bounded-reads) for signatures, effects,
  error behavior and provider support.
* `Instant` is monotonic within one clock domain; `Timestamp` is wall
  time. `Duration` uses checked signed integer nanoseconds. Reject negative
  sleeps and cross-domain subtraction. `1s = 1000ms`. A wall clock
  correction cannot expire a monotonic deadline. Formatting dates requires
  explicit zone and versioned rules. Edition 1 implements this in
  [`std.time`](../../stdlib/1/time.tes) with independent monotonic, wall
  and timer grants. The virtual provider advances time synchronously;
  the system provider waits on the interpreter thread. Formatting uses
  versioned Gregorian rules for UTC and fixed offsets. See
  [clocks, durations and deadlines](../../GUIDE.md#clocks-durations-and-deadlines).
* The [pure word counter](../../examples/std-word-count.tes) can consume
  already-decoded text. A file-based caller must supply the filesystem and
  output capabilities separately.
* Decode JSON into `Null | Boolean(Bool) | Number(DecimalToken) |
  Text(String) | List(Seq Json) | Object(Map String Json)`. Retain valid
  number spelling for exact round trips until explicit numeric conversion.
  Reject duplicate decoded keys, isolated surrogates, invalid UTF-8,
  nonstandard numbers and trailing data. Bound bytes, depth, token length
  and nodes. Report byte offset and permitted field path. Encoding preserves
  insertion order, escapes control characters and requires public data.
  Test `{"a":1,"\u0061":2}` as a duplicate. Canonical serialization is
  a separately specified format, never an incidental map traversal.
  Edition 1 implements this in [`std.json`](../../stdlib/1/json.tes)
  with Tessera loops over explicit frames. The CPU primitives read and
  escape one token at a time: `String` indexes Unicode scalars, and
  converting an entire input to UTF-8 would copy unread text. Private
  append-only buffers keep large frames and the encoded output from
  repeatedly copying immutable collection prefixes. The writer reads
  one map entry at a time, so it need not materialize `mapEntries` before
  checking the next member's limits. Tessera's counted `iterate` has no
  early exit, so the codec runs it in doubling batches and leaves a
  completed state untouched. See [bounded JSON](../../GUIDE.md#bounded-json).

## Deterministic simulation

Native `sim "name"` declarations run through `tessera sim PATH` or
`tessera test --sim PATH`. See the [scenario syntax and command examples](../../GUIDE.md#run-native-simulation-scenarios).
Each trial starts a fresh world. The harness's setup, named call results,
assertions and schedule are separate from the application; application
calls use the same ordered interpreter and grant checks as runtime entry
execution. A returned `Err` is data for a harness assertion; a checked
execution failure stops the trial.

The Rust `simulation::World` runs the same typed scalar application through
explicit, versioned text file, argument, environment and standard stream
models. Missing models fail preflight even for untaken branches. No application operation falls back
to host state, and the simulation compiler never selects a native backend.
Program loading and linking happen before the simulated run.

Each world owns a monotonic nanosecond tick, a separate wall-clock epoch,
timers, virtual file contents and streams, explicitly provided arguments
and environment, and deterministic resource budgets. The language can
read the supplied process inputs when their models and grants are present.
Choices use the versioned numerical key with
separate scheduler, fault, application and diagnostics labels and
explicit indices. A world can opt into `RandomSystemV1` for Rust calls to
`world.system_seed`; each granted, dispatched request spends an event and
uses the world's virtual seed provider. A denied request spends no event
and consumes no seed. Diagnostic choices spend neither fuel nor events.
Inspecting state and enabling instruction output do not use choices or
advance time.

Fuel charges one unit per evaluated scalar source instruction, including
pure work. Metered execution visits the selected instructions even when
the plan has a precomputed value for them, so folding and instruction
output cannot change when fuel runs out.
Events charge per dispatched effect, timer insertion, timer delivery,
wall correction, choice request, restart or power loss, acknowledgment and explicit harness
check. When the harness or task scheduler jumps to the next timer, all
timers at that tick are admitted together in `(tick, source, local ordinal)`
order. Exceeding a limit
returns `Stop::Inconclusive`, leaving the rejected transition unapplied;
ordinary execution errors return `Stop::Failed`. These limits do not
measure wall-clock time or bound the cost of a single instruction.

### Fault scripts and invariants in the Rust world

Arm faults explicitly after setup. `World::arm_faults` replaces the previous
script and resets occurrence counts. A rule matches the typed operation,
exact virtual key (both keys for rename), task identity, and one-based ordinal
among admitted requests with those same fields. The synchronous interpreter
starts at `TaskId::ROOT` and uses a new task identity after every restart.
Bare and `try*` calls use the same modeled operation.
Only requests admitted past preflight, grants and budgets count. Skipped
calls, harness reads, and diagnostics do not count. Each rule fires once;
invalid or duplicate rules leave the existing script intact.

Read and rename can fail with `NotFound` or `Unavailable`; open and file writes can fail
with `Unavailable` or `DiskFull`; stdout and stderr can fail with `Unavailable` or
`BrokenPipe`. A scripted failure skips the provider entirely,
so a failed write commits zero bytes and a failed rename changes no keys.
`Denied` continues to come from grants. System seed requests are recorded
but cannot be faulted by the I/O script.

`World::transitions` retains completed effect and process boundaries, bounded in count
by the event budget. Each record contains the event number, tick, task,
operation and its virtual keys, modeled outcome and any activated fault
ordinal. It contains no file contents, printed text or numerical seeds.
Registered invariants see committed state and the recorded outcome after
every dispatched effect, including failed model requests. The first
violation returns `Stop::Failed` with a named postcondition failure and
halts further execution in that world without rolling back committed effects.
Harness events (for example timer admission or restart) do not invoke effect
invariants. `World::expect` records an explicit harness postcondition at a
chosen boundary and halts the world on violation.

### Virtual task scheduling

`World::run` executes linked `std.task` scopes with the scalar interpreter's
same tickets, bounded FIFO channels, grant ceilings, and owned-file cleanup.
At `join`, a blocked owner channel operation, `yield`, or scope exit, the
owner dispatches one runnable child of that scope. The virtual scheduler
chooses among the sorted child spawn paths. A child returns control only
when it waits or finishes, as in `tessera run` and native builds. These are
also the only points where it can be
[cancelled](expansion.md#cancellation-points). A nested helper or ordered
callback can park at a timer, yield or blocked channel operation. The task
saves its continuation
and the live slots needed to finish it. Scope owners drive their own
children; scoped file callbacks and stream pulls do not park their
callback stacks. All scalar regions remain subject to world fuel.

Use `World::task_choices()` to capture dispatches and `World::new_replay`
to replay them against a fresh environment. Choice records include the
index, current tick, sorted runnable paths and chosen path. A replay
rejects a different runnable set before dispatching it. Scope deadlock is
a checked failure. A budget stop is inconclusive; scope cleanup still
releases owned and queued files. `ReadFilesV1` explicitly enables read
cursors over the virtual byte snapshot at open. Each read is metered, and
cleanup releases cursors without charging an event. `World::task_id(path)`
maps a dispatched path to its run-local effect identity; IDs are assigned
on first dispatch.

`World::new_prefix` follows the choices it is given in the same strict way,
then always runs the first runnable path. An empty prefix is allowed. The
run records every choice, so `World::new_replay` can repeat it. To try
another schedule, keep a recording up to some choice and change its
`chosen` to another path in `runnable`. The rule after the prefix is not
fair: a task that yields in a loop while it waits for a later path runs
until the budget stops it, and the run is inconclusive.
`Scheduler::replay_prefix` does the same for Rust drivers.

Select `ProviderVersion::VirtualMonotonicV1` (`virtual-monotonic/1`) and
grant monotonic reads and timers separately to use `std.time` with
`std.task`. A child sleep in a resumable region parks that child. The scope admits due
timers before dispatch and jumps to the next pending tick only when it
cannot dispatch a child. A timed join or receive caps that idle jump at
its deadline; readiness observed at the same tick wins and records `tied`.
Cancellation removes the loser's pending timer. The monotonic domain is
independent of wall corrections.

### Interrupted runs

`World::interrupt` disturbs a run once, at a numbered event. `Delay` moves the
clock just before the event, and `Fail` makes the effect that is the event
fail with `Unavailable`. The run is the same as without it up to that event.
Neither cancels a task. The program's own deadlines and failures do that, so
no outcome is reported that a real run cannot have.

A finished run lists its possible interruptions in `World::interruptions`. A
delay is worth trying only while a task can still wait for the tick it passes.
The world therefore records each timer from when it is set until it is due or
cancelled, and each deadline until it is last compared or its group closes. A
program without timers or deadlines gets no delays, even if it compares clock
readings itself. Effects of the harness are not made to fail.

`tessera sim --interrupt` repeats each passing trial with each of them. See the
[guide](../../GUIDE.md#run-native-simulation-scenarios). Tests with thousands of
random schedules did not find a lost effect that ten delays found, because a
schedule changes the order of tasks but not how long they take.

Exact scalar replay artifacts refuse task scopes. Dispatch replay in
`World` and the causal Rust scheduler transcript below use their own
separate contracts.

`simulation::scheduler::Scheduler` drives Rust task bodies through `turn`.
The driver evaluates one bounded instruction per callback and reports
the next operation, yield, spawn, sleep, wait, notification or completion.
Pure instructions can continue within a turn up to the configured quantum;
each evaluated instruction charges world fuel. The driver holds task
payloads and modeled state. `schedule_delivery` enqueues a notification
for a wait key without accessing host input. `turn` reports admitted
batches separately from task dispatches.

`send_message` queues `network/1` attempts on the same clock. A future
network attempt can advance the clock when all tasks are blocked, and a
due attempt is admitted before a runnable task can run. Mixed batches
order by numeric source ID; timers precede network copies from the same
source. Queueing and admission cost one event per copy; each link or loss
request also costs one event. The entire batch must fit the event budget
and horizon before anything wakes.
Delivered packets wake current waiters on the packet's key; lost and
partitioned copies do not. Drivers receive the batch as `Turn::Admitted`.

The scheduler records each dispatch's index, tick, sorted spawn paths and
selected path, including singleton choices. `Scheduler::replay` uses these
records to select tasks and rejects the first mismatched dispatch or unused
choices at completion or deadlock. External-input blockage can resume
after the driver schedules a delivery, including during replay.
Use `Scheduler::record` and `Scheduler::replay_events` for checks that also
cover timer requests and ordered timer/network admission batches. See
[Rust scheduler replay](../observability/replay.md#rust-scheduler-replay).

### Virtual files and process restart

Select `ProviderVersion::FilesV1` for `files/1`. Initialize exact virtual
keys with `Config::files` or `Config::file_bytes`. The interpreter's
ordinary file effects and the harness's `World::open_truncate`,
`write_handle` and `close_handle` use the same namespace. Opening requires
all three file-write grants and creates or truncates the file immediately.
An open writer follows the file across rename and starts at offset zero.
Successful writes update durable contents and advance the writer; a scripted
failure does neither. Closing invalidates every copy of the handle. A
foreign, closed or stale handle returns `Closed` before dispatch.

Select `ProviderVersion::ProcessV1` for `process/1`. The harness supplies
`Config::stdin` bytes. Reads require a separate stdin grant and use the
same bounded decoder as real files. Restart preserves the input cursor,
including the extra byte consumed when checking for overflow. Denied
reads consume neither input nor scripted faults. `World::restart` closes
writers and drops pending timers. The next `World::run` starts the entry
from scratch under the new task epoch. The world retains durable files,
clock time, declared arguments and environment, captured output, virtual seed
history, and harness state (including budgets and fault scripts). Observe
stdout and stderr separately; `World::print_stderr` requires independent
stderr grants. `World::acknowledge` retains a delivered result in the harness
with its original task epoch. See the [F17 fixture](../observability/replay.md#fixture-f17)
for the seven recorded boundaries from the initial read through the failed
preservation check after restart.

### Virtual persistence and power loss

Select `ProviderVersion::FilesV2` to model buffered, visible and durable
bytes and separate visible and durable directory mappings. If both file
versions are listed, `FilesV2` supplies the namespace. The initial files
are durable. Ordinary text writes and `open_truncate` update visible
state. `World::write_prefix` accepts up to a supplied limit into visible
data. `buffer_write` stages the accepted prefix on the handle;
`flush_handle` publishes it. `sync_file` persists visible bytes and
`sync_directory` persists name mappings independently. Closing or
restarting discards unflushed buffers. `World::power_loss` also restores
the durable bytes and mappings. Both recovery modes advance the task
epoch, invalidate previous handles and preserve harness acknowledgments.

Set `Config::atomic_rename` to `PersistsOnDirectorySync` or
`PersistsOnRename` to enable `std.fs.rename` and `std.fs.replaceFileAtomic`.
Both assume a single virtual directory, atomic rename and no implicit
writeback except the configured early rename persistence. Replacement
requires the exact destination grant from all three grant sets and
reserves internal staging names. Use `World::arm_replacement_faults` to
select a request by destination, task and one-based occurrence, script
short, interrupted or failed writes, fail directory sync, or inject
restart or power loss at a `CrashPoint`. A crash aborts the entry as
`Stop::Crashed`; the transition log records the interruption under the
old task and recovery under the new one. Replacement dispatch and
recovery each charge one event. A return after directory sync may be
acknowledged explicitly; visibility alone does not acknowledge a result.
An injected directory sync error after rename reports
`CommitDurabilityUnknown`, leaving the installed file visible until any
later recovery.

### One transition

This general transition design uses the [task semantics](expansion.md#concurrency).

1. At the current tick, admit due timers and deliveries in stable order
   `(tick, source ID, local ordinal)`. Record optional modeled tie choices.
2. If tasks are runnable, sort by stable spawn path. Choose by scheduler
   stream, or require the recorded runnable set and choice on replay.
   Advance one task to its next modeled operation, yield or completion.
   Bound pure work by deterministic fuel, independent of host timing.
3. Match the next capability request against the model. Apply a fault
   selected by operation, resource, task and occurrence. Commit the modeled
   state transition, wake dependents and check registered invariants.
   Record choices using the [event contract](../observability/events.md).
4. With no runnable work, jump to the earliest pending virtual deadline.
   With no future event, distinguish completion, blocked external input
   and deadlock. Exhausted fuel, event count or virtual horizon means
   `inconclusive`, unless a bounded progress claim explicitly failed.

At tick 0, A schedules 60 s and B schedules 59 s. When both block, jump
to 59 s, let B read the still-live cache, then jump to 60 s. Expiry uses
`now ≥ deadline`. An equally timed read sees the expired entry regardless
of wake order. Replaying with B missing must diverge at the first different
runnable set. Host logging cannot perturb the virtual clock.

### Models and faults

| Model | Choices and check |
|---|---|
| `files/1` | Immediate durable truncation, failed write commits zero bytes. Reproduce [F17](../observability/replay.md) before shrinking. |
| `files/2` | Separate buffered, visible and durable data plus directory mappings. Short writes commit a prefix. File sync persists content, directory sync persists namespace. Process restart loses handles; power loss restores durable state. Advertise atomic rename support explicitly. |
| `network/1` | Messages have immutable IDs and send-before-delivery edges. Model latency, duplication, drop and partition at delivery. A healed partition permits future delivery; a dropped message needs protocol retry. |
| `process/1` | Restart from entry with a new task epoch; retain only declared external state. The harness remembers acknowledgments. |

The standalone Rust `simulation::network::Network` implements `network/1`
without host networking. A send takes an explicit list of relative delays,
one per copy. All copies share a message ID (source and send ordinal) and
payload; a protocol retry makes a new send. `step` attempts at most one
delivery, in order of due tick, source, send ordinal and copy index, up to
the harness's inclusive virtual deadline. If nothing is due, it advances
to that deadline. Each attempt reports its send and outcome. A cut link
blocks deliveries in both directions. A partition or a scripted loss
consumes the affected copy; healing leaves only still-pending attempts.
The harness supplies the faults and the drain deadline and checks progress
within that bound.

Test replacement after every modeled operation. Before rename the previous
acknowledged version must survive. Between rename and directory sync allow
the old or new complete version according to modeled persistence; never
infer acknowledgment from visibility. After acknowledgment require the new
version on power loss. State the filesystem assumptions with every result.

For replicas partition node C, deliver a write to A and B, drop C's copy,
heal, retry and drain. Check monotone versions at each transition and
convergence only under a declared delivery/fairness bound. A permanently
partitioned run cannot establish liveness. Shrink the client history,
then optional faults and task choices, deleting dependent deliveries with
their sends. Re-execute each candidate and preserve the same violated
obligation and observation boundary. Repeat to a local minimum. Keep the
original replay and a synthetic regression fixture separately. Never
claim globally minimal or exhaustive coverage from seeded trials.

## Native tests

Run unit, table and property tests with `tessera test [PATH] [--json]`; add `--list`
to discover cases without compiling their bodies. The runner compiles the
suite before execution and reports each case in discovery order. It exits
nonzero if a case fails to compile or run. JSON execution output includes
case IDs, statuses, counts and structured unexpected failures. Unsupported
generator types are reported separately from passing or inconclusive properties.

Discover top-level tests in the selected package's source and `tests/`
modules in canonical module order. Include private helpers for colocated
tests; external tests use public APIs. Exclude dependency tests by default
and erase test-only code from normal builds. Compile each suite once and
give each case fresh state, budgets and no ambient host access. A test
can eventually opt into a named simulated world. Pure tests use the scalar
and vector graph, or the ordered scalar interpreter for text, variants and
typed helpers, in both cases without host providers. Explicitly granted integration
tests are discovered separately under `tests/integration/` and run with
`tessera test --integration PATH --grants FILE.toml`. The grant file must
contain `[grants]` with exact read, write and environment allowlists and
optional `stdout`, `stderr` and `args` permissions. Top-level `args`,
`[env]`, and `[files]` can seed virtual arguments, environment values and
file contents. Each case gets a fresh
in-memory provider, with no OS access. Launcher grants and reachable package
restrictions are enforced by the ordered scalar interpreter. This suite
supports scalar named tests and table rows, including typed helpers and
variants; integration properties,
OS providers and named simulation worlds are unavailable. Rank-aware
entry signatures and other frontends are not available here.
Identity includes module, declaration and row label or ordinal, scoped to a
source revision.

External modules import the selected package via `use package`, which exposes
the library's exports and re-exports. A row may start with a quoted label
followed by `:`. Unlabeled rows use their one-based position in the table.

```tessera
use std.test (expectFailure, assertNear)

mean(xs)
  spec
    requires length xs ≥ 1
  ← sum xs ÷ length xs

test "empty average violates the contract"
  expectFailure(Precondition, mean, () ↦ mean([]))

test "one third"
  assertNear(1 ÷ 3, 0.333, 0.001, 0)

test mean
  [1]       ⇒ 1
  [1,2,3]   ⇒ 2

property "sorted prefix has the requested length"
  for xs : Vec Int n, k : Int
    requires 0 ≤ k ≤ length xs
    assert length (smallest(xs,k)) = k
```

Use explicit assertions in named suites and `⇒` for exact examples.
Arguments on the left of a table row follow call syntax: `(1,2) ⇒ 3`
is two arguments, `((1,2),) ⇒ 3` one tuple. Lower rows to independent
tests with type-checked expected values. Named tests can use local bindings
and `assert` on a Boolean, equality or an ordered scalar comparison. An
unexpected checked failure fails the case. `expectFailure` examines only
its thunk; match `Arithmetic`, `Bounds`, `Precondition`, `Postcondition` or
`PredicateEvaluation`, with an optional resolved declaration before the
thunk. A diagnostic, exhausted test budget or successful return cannot
satisfy it. Earlier declarations may omit the `expectFailure` import.

Table rows and exact assertions compare numbers without a tolerance.
Use `assertNear(actual, expected, absolute, relative)` for numeric
scalars or equal-length vectors. An element passes if the absolute error is
at most `absolute` or the error relative to the larger operand magnitude is
at most `relative`. Both tolerances must be finite nonnegative literals.
The runner reports the largest failing absolute error's zero-based index
(first on ties).

### Generation and evidence

The native runner supports `for xs : Vec Int n, k : Int`, with user-chosen
names for the vector, its length, and the integer. It draws a bounded `n`
first, then `xs`, then `k`. The generator starts with fixed boundary draws
covering 0, 1, repeats, both integer limits and maximum vector length.
It then samples with versioned Philox keys and `uniform-i64/1`, keyed by
the seed, draw, field and element index. For a leading requirement shaped
like `0 ≤ k ≤ n`, `0 ≤ k ≤ length xs` or `0 ≤ k ≤ length(xs)`, it
constructs `k` in `[0,n]`, including both endpoints. Other executable
requirements use bounded rejection. Write `requires` before the bindings
and assertions. Chained comparisons evaluate left to right, stopping at the
first false comparison.

`tessera test --seed N` selects a `u64` seed (default `0`, also used by editor
lenses). `dependent-int-vector/1` tries for 100 valid trials, with a maximum
length of 16 and a rejection limit of 256. A false requirement rejects the
draw without running the property body. A checked failure while evaluating
a requirement makes the run inconclusive, as does exhaustion of a work or
rejection budget. A run with zero valid trials cannot pass. The report counts
draws, valid trials and rejected draws; a draw that could not be evaluated
counts only as a draw. A property failure or inconclusive run makes
`tessera test` exit unsuccessfully. Explicitly test invalid inputs in a unit
or table test.

Other generator types, and bodies that need text or typed helpers, use
`typed-values/1` and the ordered scalar interpreter (`generate.rs` and
`value_property.rs`). Any number of inputs may be drawn from public, non-opaque
value types. The first draw is the simplest input and sizes grow from there.
Strings and integers mix edge cases with constants found in the linked program.
The limits are 100 valid trials, 2,000 rejections and 5,000 reduction checks.
Reduction keeps the failure class, operation and source location. The report
prints the reduced input, since it is synthetic and Secret types cannot be drawn.

Use these commands to record and replay a native property counterexample:

```sh
tessera case property PATH --public --seed 123 > original.json
tessera case shrink PATH original.json --public > minimized.json
tessera case replay PATH minimized.json --public
```

`PATH` can select a standalone file or a package. The first command records
the first reproducible property failure in suite order. Shrinking tries
deleting vector chunks and adjusting `k`, then shrinking `k` and elements
toward zero. It makes at most 512 candidate evaluations, retaining only
admitted inputs with the same failing assertion or checked operation.
This does not guarantee a globally smallest case. Replay checks the original
seed and draw, then reproduces both the original and any minimized input.

The `native_property` case schema (version 2) records the property ID, edition and source
snapshot, generator version and seed, bounds, typed `n`, `xs` and `k`, and
failure identity. The snapshot covers loaded suite and dependency sources.
Checked failure identity includes its class and lowered graph sites; raw
diagnostics and absolute paths are omitted. `--public` authorizes the
source snapshot, loaded dependencies, generated inputs and metadata for
recording or replay. Normal test reports and editor lenses do not expose
generated inputs or value-bearing diagnostics. Only record public sources;
keep 64-bit seed and integer JSON tokens exact.

The standalone integer-vector graph runner also generates, shrinks and
replays checked failures using public case schema version 1:

```sh
tessera case generate program.tes --public --draw 1 > original.json
tessera case shrink program.tes original.json --public > minimized.json
tessera case replay program.tes minimized.json --public
```

Without `--draw`, generation searches for the first admitted failure. Version
1 enumerates lengths 0 through 4 with elements `0, 1, -1, 2, Int.min,
Int.max`, in that order. The zero-based draw index counts all generated
inputs before checking entry preconditions; this enumerator takes no seed.
Shrinking tries single-element deletions and keeps only admitted inputs
with the same checked failure. Its result is local to that deletion
strategy. It keeps the original input and draw, and replay checks both inputs
in a fresh invocation. `replay` exits successfully only when the expected
failure reproduces.

`--public` explicitly authorizes the source snapshot, generated inputs and
case metadata for recording or replay. Only use it on public sources; numeric
values alone do not establish whether data is public. Generation takes no
user input values. The JSON contains typed integer vectors, a path-independent
digest of the exact source bytes and edition, an entry selector, generator
version and bounds, failure identity and original or minimized provenance.
Replay compares the checked failure class and the available declaration and
call positions in the lowered graph. Version 1 records arithmetic, bounds
and output-contract failures with a declaration site.
Keep 64-bit integer tokens exact when processing the JSON. Unknown fields,
nonpublic classifications, unsupported versions and source or entry drift
are rejected. The file does not embed source text, paths or raw diagnostics.
Standalone graph cases do not support package sources or imports. A graph
case can name a versioned simulation model, but neither runner supports
simulation replay.

#### Tests from executable specs

`tessera test --spec [PATH] [--only NAME] [--json]` selects one local scoped
spec in the selected module (a package path selects its entry module).
It links the implementation and checks the existing predicates with the
unoptimized CPU integer-vector graph. Reachable holes, unsupported clauses
or signatures, and unestablished helper contracts stop setup. The run uses the same `exhaustive_int_vector`
generator, version 1, and length bound as standalone graph cases. It takes
neither `--list` nor `--seed`.

JSON names the module, definition, generator, length bound and outcome.
`draws` partition into `invalid_inputs` (false entry requirement),
`successful_returns` (body and entry guarantees succeeded), and the sum of
`checked_failures` by class. The latter includes arithmetic and bounds
failures, helper contract failures, and the first checked failure in entry
guarantee order. `vacuous_inputs` is a subset of checked failures: admission
succeeded but the body failed before producing a value for the entry
guarantees. Invalid inputs need no checks of the body or guarantees.

For each entry guarantee the report records its source line, pass, violation,
and predicate evaluation failure counts, and its first failing zero-based
generator draw. It evaluates later entry guarantees independently after
an earlier guarantee fails. Reports omit generated values and value-bearing
failure messages. There is no new replay file schema for spec suites.

A false guarantee or a failed helper precondition fails the suite. If there
is no witnessed contract violation, unresolved predicate evaluation or a lack
of successful returns or guarantees is inconclusive. Arithmetic and bounds
failures are compatible with successful-return guarantees. The results
describe only the bounded draws and do not affect proof status.

### Bounded local round-trip campaigns

[`tessera test --roundtrip`](../../GUIDE.md#check-local-data-round-trips) runs
fixed conformance examples followed by seeded synthetic byte sequences and
Unicode scalar lists. Byte checks model the UTF-8 grammar and first invalid
sequence offset independently of the runtime decoder. Scalar checks derive
expected bytes from the scalar values and compare text and rune round trips.
Fixed JSON examples exercise argument syntax and typed admission through the
shipped scalar entry point. These examples do not exercise the general bounded
JSON value decoder proposed above.

The versioned campaign counts semantic features checked successfully, including
UTF-8 widths and error forms, generated text shapes, and the fixed JSON
examples. It retains inputs that add a feature. Guided draws edit retained
inputs from a least-hit compatible
feature; other draws generate new inputs. A mismatch is reduced by bounded
byte or scalar deletions where applicable. Both inputs must reproduce the same
check, expected feature and observed failure class before deduplication. The
budget does not guarantee a globally minimal case. Fixed JSON examples are
atomic. Semantic feature counts describe this campaign only.

The private file records exact original inputs, versioned generation recipes and
reduced inputs, and is validated before replay or promotion. Promotion requires
a human review assertion and exports only the selected synthetic input; the
public fixture asserts agreement with the current oracle. Campaigns do not
accept user samples or arbitrary programs. No case values are printed in reports.

### Further test strategies

* When the bounded JSON decoder is available, check it with generated bytes.
  Malformed data should return
  a structured error. For successes check `decode(encode(v)) = Ok(v)`.
  Keep new coverage and distinct failures, shrink by byte deletion and
  structure-aware edits, recheck and deduplicate. Promote approved public
  corpus cases into deterministic tests. Round-trip success alone cannot
  establish conformance; include independent accepted/rejected examples.
* Differentially compare value, shape, first failure and prior effects on
  matched targets. Keep approximate tolerances and unsupported backends
  separate. For `day1` input `1 1 2`, require the first `take` failure
  and no later product. A successful product alone misses this case.
* Mutate one typed operation at a time in an isolated build. `square(2)`
  misses multiplication changed to addition; `square(3)` distinguishes
  9 from 6. Classify killed, surviving, proven equivalent, invalid and
  timed-out mutants separately. Never silently deem a survivor equivalent.

[`tessera test --mutate`](../../GUIDE.md#check-whether-tests-catch-a-mutation)
implements this for binary arithmetic in the pure native unit/table graph.
It requires a passing baseline and inventories source operators from the
typed graphs. Each mutant rebuilds affected cases with one changed operator,
including every inlined occurrence at that source site; original receipts
are not used. Compilation rejection and deterministic execution-budget
exhaustion remain separate from test failures. A small local proof rule for
integer addition and subtraction of scalar zero applies to the compiled
typed occurrences only.

CI reads exact counters from the [coverage inventory](../observability/events.md),
including changed-code denominators. For a configured 90% branch threshold,
8/10 fails, 9/10 passes, 0/0 is inapplicable and missing required evidence
blocks the gate. Report raw exclusions. Keep proof verdicts, bounds, tested
targets, runtime assumptions and unsatisfied obligations as independent
fields. A required proof cannot be replaced by any number of generated
cases. Begin with unit/table discovery and deterministic seeds before
adding guided search or mutation runners.

The current [`tessera test --ci`](../../GUIDE.md#ci-evidence-and-proof-gates)
reports the native test target, bounds, conditions and proof evidence
independently. The optional entry-point proof gate requires fresh or
snapshot-matching Lean evidence, including after edits to loaded dependencies.
Coverage gates and additional test targets remain outside this command.
