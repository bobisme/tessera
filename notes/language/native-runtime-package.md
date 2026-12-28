# Precompiled native CPU runtime distribution

`runtime/native_cpu/package_core_v1.c` implements a small, reusable subset of
the [ratified v1 CPU ABI](native-cpu-call-abi.md), not the complete runtime.
It provides negotiation and canonical dense-array metadata admission. It
supports `NC_BASE | NC_ARRAY` only; text, scalar admission, owner/blob services,
callbacks, storage, Unicode services and CUDA are not included or advertised.
Sol's separate owner implementation is not modified here.

## Build once for a compiler distribution

```sh
cargo build --locked --no-default-features \
  --example native-runtime-distribution --example native-runtime-package
mkdir /path/to/fresh-runtime-package
target/debug/examples/native-runtime-distribution \
  /path/to/fresh-runtime-package runtime/native_cpu/package_core_v1.c \
  > /path/to/requirement.json
target/debug/examples/native-runtime-package verify \
  /path/to/fresh-runtime-package /path/to/requirement.json
```

The distribution builder accepts an optional third argument naming the C
compiler (default `cc`). It validates the compiler target, builds
`cpu-core-v1.o` with fixed freestanding, position-independent flags, compiles
the [native launchers](../../runtime/native_cpu/launcher-v1.md) into
`launcher-v1.o`, `provider-launcher-v1.o`, `network-launcher-v1.o` and
`regex-launcher-v1.o`, links an
[image](#launcher-images) of each, and creates `runtime-manifest.json`. It refuses an existing object or manifest.
The builder prints a JSON consumer requirement. The manifest includes:

- target `x86_64-unknown-linux-gnu`, ABI `tessera-native-cpu-v1.0`, and exact
  package features, including `ordered-values-v18`, `task-stacks-v1`
  and `task-effects-v1`;
- `TESSERA_BUILD_ID` from the compiler build metadata plus a digest over that
  ID, the distribution tools, their versions, runtime and launcher sources,
  compiler target and fixed flags;
- components `cpu-core-v1`, `native-launcher-v1`, `native-provider-v1`,
  `native-network-v1` and `native-regex-v1`, their sizes and SHA-256 digests,
  and their `x86_64-linux-gnu-sysv` system requirement. The printed requirement selects
  the default components. The compiler selects the provider launcher for
  `--native-effects` and for `--native-tasks`, and the network launcher for a
  program that uses sockets. That one takes 7.1 MB of the package: an object of
  4.4 MB and an image of 2.6 MB.

The package also has `tessera-native-NOTICES.txt`, which `tessera notices` prints
too: the notices of what the launchers contain. See [Notices](#notices).

If a [LLVM helper](native-backend-guide.md#build-the-llvm-helper) has been
built, the package also has the feature `llvm-helper-v1`, the program
`tessera-llvm`, and `tessera-llvm-NOTICES.txt` with the licenses of the code
inside it. The manifest lists the program under `tools` with its size and
digest, and the requirement pins the same digest. A tool is not a component:
nothing links it, and `verify` does not read it. Only an LLVM build does, once,
just before it runs the program.

### Notices

`tests/native_notices.rs` makes `runtime/native_cpu/NOTICES.txt` from the license
files of the crates that Cargo links into each launcher. It works offline, and the
test fails if the file is out of date, if a crate has no license text, or if it
offers no license on the short list `ALLOWED`. After a change of the crates, write
the file again:

```sh
TESSERA_WRITE_NOTICES=1 cargo nextest run --test native_notices
```

Read a license before you add it to the list. It applies to every program that
someone builds. The test also compares the toolchain's own libraries with the file.
`runtime/native_cpu/notices_fixed.txt` has the texts that were collected by hand:
the standard library, four crates inside it that the toolchain's page about
licenses leaves out, and the startup files of the C toolchain. The test cannot see
a license that is only named in a source file. For a new crate, search its sources
for `copyright` and for code that came from elsewhere.

### Launcher forms

Every launcher has three forms: one for scalar entries, one for arrays, and one for
texts, records, collections and everything with a provider. The feature
`launcher-parts-v1` means that a program names the one it needs, and every
build requires it.

The provider and network launchers have a fourth form, for programs with
something to finish or release when a signal comes. It is the third one, but it
installs the handlers of `src/modules/stop.rs` first. Only this form refers to
that code, through the table in `runtime/native_cpu/launcher_stop.rs`. In any
other program, a signal ends the process at once, as before. The feature is
`launcher-signals-v1`. Programs with `task.bracket` need it, and
`task-brackets-v1`. So do programs with `task.serve`, and `serve-loops-v1`. If
they also make file streams, they need `task-streams-v1`, as do programs with
tasks. For `withFile` that is `task-files-v1`. Programs that read standard input
need `host-stdin-v1`, and those that read the environment `host-env-v1`. Those
that call `writeText` or `tryWriteText` need `host-writes-v1`, and
for `rename` or `tryRename` that is `host-rename-v1`. For `systemSeed` it is
`system-seed-v1`, and for `path.join` or `path.display` it is `path-text-v1`.

The launcher without a provider has a fourth form too, for `tessera bench`
(`runtime/native_cpu/launcher_bench.rs`). Such a program has two functions. The
first runs the lines above the last one and returns the values that the last line
uses. The second is the last line and borrows them. The form calls the first once
and times the second in a loop. It never prints a value, so its metadata only
says which words own memory (`encode_bench` in `launcher_wire.rs`). After a failure
it prints the failure record, and `tessera bench`, which compiled the program, finds
the message. A program from a saved baseline only shows the record. `tessera bench`
uses the launchers inside `tessera`, so there is no feature for this form.

New launcher code can change programs that do not use it. With several codegen
units, any new function moves others between the units, and LLVM inlines those
differently: two empty helpers made programs 435 bytes larger on average. So each
launcher is compiled as one unit, with the crates that it uses (`ONE_UNIT` in
`build_launcher.rs`). A function with a new caller can still change, so new code
should share little with the forms.

- The compiler writes the constant `tessera_launcher_parts_v1` next to the
  metadata: the signed 32-bit distance from the constant to the form.
  `Form::of` in `runtime/native_cpu/launcher_wire.rs` finds the form from the
  metadata, for the compiler and for the launcher.
- Nothing else in a launcher refers to a form. So `--linker mold` and `system`
  leave the others out, which makes a program 350 to 570 KB smaller.
  `--linker builtin` leaves them out as [pieces](#pieces-of-an-image).
- Each form begins with a tag of eight bytes. The launcher compares it with the
  form that the metadata needs before it runs any of it. A distance of 0,
  another form or another function gives the error "the program does not name
  the launcher form that its metadata needs".

A new form or a call from shared launcher code into a form needs a row in
`programs_carry_only_the_form_that_they_name` (`tests/native_finish.rs`).

### Warnings

A program can have warnings of the compiler, such as an unused `Result`. As
`run` does, it prints them to stderr after each run that succeeds, after its
own output and before its result. The compiler writes them, one on each line,
before the metadata of any form (`join_warnings` in `launcher_wire.rs`).
`launcher-warnings-v1` means that a launcher reads them; only a program with
warnings needs it, and any other has the same metadata as before.

### Launcher images

The feature `launcher-images-v3` means that the package has `launcher-v1.image`,
`provider-launcher-v1.image`, `network-launcher-v1.image` and
`regex-launcher-v1.image`, for
[`--linker builtin`](native-backend-guide.md#choose-the-linker). An image is a
position-independent executable that lacks only the program. The distribution
links it once with `cc` and its default linker
(`runtime/native_cpu/build_images.rs`), so it already has the C startup files,
the runtime and the interface to the C library. The compiler adds the program's
code and constants and connects the two (`src/native_link_finish.rs`).

- The manifest lists images under `tools`, as `native-launcher-v1-image` and so
  on. The requirement pins their digests. A build reads the one that it uses,
  checks its size and digest, and uses exactly those bytes.
- The distribution refuses an image that needs a glibc newer than 2.34, that
  is not bound and protected at start (`-z now`, RELRO, PIE), or that a small
  program cannot be connected to.
- The compiler accepts only what its own emitters write: code and read-only
  constants, known relocation types and strong symbols. Writable or thread-local
  data, constructors, weak or indirect functions, and a symbol that the image
  also defines are errors. So a finished program has no writable memory of its
  own, and nothing has to be protected after start.
- Nothing loaded may change its address. So a program without some of the
  runtime has gaps, as the next section says.
- An image contains glibc's and GCC's startup files. Their licenses allow this
  in any program (`bn-5jqo4`).

### Images inside `tessera`

The crate `runtime/native_images` makes the same images when `tessera` is
compiled, and `tessera` contains them (feature `native-images`, on by default).
`LAUNCHERS` in `runtime/native_cpu/build_launcher.rs` lists the launchers, for
the crate and for packages. A new one needs only an entry there.

- **Images and compiler fit each other.** The crate reads from rustc which
  sources the launchers were made from, and Cargo makes them again if one
  changes. It passes on a digest of each source. The build script of `tessera`
  compares them, so if a source changed in between, the compilation stops with
  "changed after the native launchers were made; build again".
- **A damaged image is refused.** Each build compares the SHA-256 of the image
  that it uses with the one compiled in. This finds accidents, not attacks.
- Debug builds share the launchers in `target/test-launcher` with the tests, so
  a change is compiled once for both.

### Pieces of an image

An image has every function of the runtime, but a program gets only those that
it needs. A pure program is about 330 KB; the image is 1,360 KB.

- `GROUPS` in `runtime/native_cpu/build_pieces.rs` lists the functions that
  programs call, in groups that are used together. **A new function needs a
  place there.** Without one, the distribution fails and names it.
- The distribution finds out which groups can reach each section of the
  launcher object. Code and constants with the same groups become one *piece*,
  a section such as `tessera.code.00000005`; the number has a bit for each group.
  What `main`, the loader or the C library can reach is in no piece.
- Short texts and numbers, which a linker merges, are in one section for the whole
  launcher. They are first divided by the groups that reach each of them
  (`build_constants.rs`). A check then compares the bytes behind every reference
  before and after. Objects for other linkers keep them as they were.
- It then checks every relocation of loaded sections with one rule: whoever has
  a section also has what it refers to. Unwinding tables are the exception:
  they name every function, but an unwinder looks up only those that run. A build
  leaves the tables out as one more gap, unless it has `--symbols`.
- `--linker builtin` leaves out the pieces whose groups the program does not use, in
  whole pages, and their names and symbols. Addresses stay as they are, so nothing
  is relocated, and no page inside a gap is mapped. A gap need not begin at a page:
  what follows keeps its place within a page and can share one with what lies
  before the gap. That page is then mapped at two addresses.
- Up to a page of each gap stays in the file, and all of a piece that is too small
  for one. A build overwrites it, with `int3` for code and 0xa5 for constants. What a
  program has therefore does not depend on where the pieces lie (`bn-wof8u`).
- Released launchers, which are those of `native-runtime-distribution` and of a
  `tessera` that is not a debug build, are compiled without a wrapper such as `kache`,
  also if Cargo's configuration names one. A cache can give code that was compiled
  elsewhere, and changes the paths in it. Tests and debug builds use the wrapper.
- A launcher has no path of the machine that built it, so nobody sees whose machine
  it was, and the same sources and compiler give the same image in every folder.
  Panics name `/cargo/registry/...`, `/rustc/COMMIT/library/...` and `../../src/...`.
- Constants with addresses in them (`.data.rel.ro`, pieces `tessera.relro.*`) are
  filled in by the loader, which then protects the whole region with one call. That
  call fails if a page is not mapped, so a gap there is memory with zeros, and only
  the file is smaller (`p_memsz` is larger than `p_filesz`). The relocations of
  such a piece go, and the end of their table becomes a gap like the others.
- Each build checks that no constant that stays has the address of something
  that goes. This finds a wrong division without the groups. What code refers to is
  covered by the rule above only.
- With `TESSERA_TEST_FILLED_PIECES` and `TESSERA_TEST_LINKER=builtin`, programs of the
  tests keep what they do not need, filled with 0xa5. A wrong use then shows, where
  zeros could pass for an empty text. `tests/native_recompiled.py` does this for a
  few tests.
- Each gap needs a program header. An image reserves 16 with notes; if a
  program has more gaps, the smallest ones stay in the file.

A group costs something in programs that do not use it: names and unwinding
tables of its functions, section headers, and pages that two pieces now share.
The codecs of `std.schema` added 8.0 KB on average to 821 programs without them
(median 9.5, most 17.5) with `builtin`. With mold, five programs changed by less
than 0.5 KB. These figures are from before the order below. `bn-2nk61` is about
the unwinding tables.

Pages are shared least if pieces that the same programs need are neighbours.
`typical_programs.txt` lists which groups the programs of this repository use
together, and how many do. The distribution starts with the piece that most of them
need, and always goes on with the one that differs in the fewest. The result depends
only on that list and the pieces, so it is the same everywhere. **A new group needs a
line in that file;** its head says which. `runtime/native_cpu/typical.py` counts all
programs again.

Few wide groups cost programs what they do not use, and many narrow ones cost part
of a page for each piece. On 920 programs, 75 groups in place of 53 took 31 KB off
the average one, and 90 took less (`bn-e6utl`).

To make something optional that `main` calls, name it in the program as the
launcher forms are, and give it a group.

### Backtraces

The panic hook of Rust's standard library can print a backtrace. The code for that
takes about 260 KB in every image and cannot be switched off with a stable compiler.
All of it hangs on one private function, `DisplayBacktrace::fmt`. The distribution
points the references to that function at `tessera_no_backtrace_v1` in
`launcher_v1.rs`, and the linker drops the rest
(`runtime/native_cpu/build_backtraces.rs`).

The function is found by its full path without hashes. It must be there exactly
once, in a section of its own, and be used only by relocations that are known.
**Otherwise a package is not made,** and the message says what is different.
Compiling `tessera` goes on, warns once, and its programs are larger. After an
update of the compiler, look at `PRINTER` in that file, and check that the signature
of our function is still that of `Display::fmt`.

The consumer must supply an independently trusted expected identity and its
available system requirements. A requirement copied blindly from an
untrusted manifest is not a compatibility or authenticity check. All
manifest-listed objects are checked, including those not requested. The
validator checks the ELF magic, 64-bit class, little-endian encoding,
relocatable type and x86-64 machine field, as well as file size and digest.
This checks the ELF header, not every section, relocation or CPU instruction.
The builder requires `nm` and rejects a core object with undefined symbols; a final executable still
needs the platform libraries, and a compiler and linker unless it is made from
an image.

Package features are an exact build identity, not the ABI request bitmask.
Optional storage, Unicode and platform components must be distributed as
separately described components with their own feature/dependency policy;
they are absent from this initial core package. `component_requirements`
maps each component to required system capabilities; `verify` fails if the
consumer requirement does not list a capability. `component_dependencies`
maps components to other packaged components; a consumer must explicitly
select every dependency of every selected component. It does not probe the
host or recursively resolve external library dependencies.

The producer, manifest and installation directory are trusted and must stay
immutable during validation and linking. Hashes detect accidental object
corruption against that trusted manifest, not malicious manifest replacement.
The current API does not provide signed packages, atomic publication or
protection against concurrent replacement between validation and use.

## C interfaces exported by `cpu-core-v1.o`

```c
uint32_t nc_negotiate_v1(const void *request, uint64_t accessible);
uint32_t nc_validate_dense_v1(const void *request, uint64_t accessible,
                              const void *array, uint32_t expected_kind,
                              uint64_t *count_out);
```

`request` and `array` use the `NcRequest` and `NcArray` records in the
ratified ABI. `expected_kind` is `NC_I64`, `NC_F32`, `NC_F64` or `NC_BOOL`.
Both functions return zero on success or a v1 transport detail code.
`nc_validate_dense_v1` negotiates first, requires the array feature, checks
kind, rank, element limit, canonical strides, unused lanes, backing extent,
address arithmetic, alignment and output overlap. It writes `count_out` only
on success. It validates metadata, **not** the values of array elements,
pointer provenance, accessibility or initialization. As with the ABI, the
caller must provide real, stable, correctly aligned storage and synchronize
access. A generated entry must still perform its own required admission,
destination-overlap, payload-value and publication checks.

The dense helper is a runtime service signature introduced here; it is not a
new generated-entry calling convention. Its declaration should be integrated
with the shared ABI header by the header owner. The object does not implement
owned results or `nc_blob_*_v1`.

## Tests and remaining integration

```sh
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features --test native_runtime_package
CUDA_VISIBLE_DEVICES= cargo test --locked --no-default-features --test native_runtime_package \
  precompiled_v1_runtime_links_and_runs_in_clean_cpu_namespace -- --ignored
```

The release gate requires Linux x86-64 GNU, GCC, bubblewrap and unprivileged
namespaces. It builds the real distribution object, validates it, and compiles,
links and runs an independent C consumer inside a fresh filesystem and private
network namespace. Runtime source and host home are absent; the host
Rust/Cargo launcher is masked. The consumer exercises v1 negotiation, dense
offsets, empty and rank-zero shapes, invalid strides and overlap. Production
Rust remains unchanged and available as a behavioral reference.

`bn-31il` owns application linker selection/integration and `bn-1xnl` owns
launcher integration. The future compiler distribution should carry its own
trusted expected requirement rather than accept a user-selected identity;
`src/native_inventory.rs` should eventually report the selected objects and
final ELF shared-library dependencies. These integrations are not needed to
build or validate this standalone runtime distribution.
