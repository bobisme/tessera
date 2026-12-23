# Shared native SSA trial

This isolated Linux x86-64 experiment accepts a subset of Tessera. The
`native-ir-trial` feature gives the module access to private typed plans.
The production CLI has no new switches. The trial uses the production
parser, including helper expansion, and specializes dimensions at build time.

Run from the repository root with Rust, GCC, clang and json-c development
files installed. The two compilers are built once:

```sh
cargo build --release --locked --bin tessera
cargo build --release --locked --manifest-path performance/native-ir/Cargo.toml
trial=performance/native-ir/target/release/native-ir
"$trial" both performance/native-ir/fixtures/fused.tes target/score n=3
echo '1 2 3' | target/score.clif
echo '1 2 3' | target/score.llvm
```

Both print `⟨result: 2⟩`. Inspect `target/score.ssa`, `target/score.clif.txt`
and `target/score.ll`. Use a fresh destination. `ir` writes just the SSA;
`clif` and `llvm` write one executable at the given path. No application
build invokes Rust or Cargo. Both use GCC to link a prebuilt C driver;
LLVM also runs clang. Executables target the build CPU, use system libraries
and need neither Tessera nor CUDA. Text executables also need libjson-c.

## Which examples build

`survey.py` builds every program under `examples/` with stock Rust and the
two packaged production backends, and groups the refusals by reason. It uses
the CLI, not the trial compiler. `--native-only` skips the Rust builds, which
take most of the time.

```sh
cargo build --features native-cranelift --bin tessera --example native-runtime-distribution
python3 -B performance/native-ir/survey.py
```

## Lowering and ABI

`src/ir.rs` builds typed basic blocks with explicit edge arguments. Loops
carry index, accumulator and failure status. `src/arrays.rs` fuses equal-shape
rank-one or rank-two Int/F64 arithmetic with optional sum, including scalar
constants and right-side scalar arguments. It also emits three nested loops
for matrix products of direct inputs with optional sum. `src/scalars.rs`
lowers integer arithmetic, comparisons, lazy branches and String length.
The vector graph path handles positive filtering followed by sum or length.
Unsupported operations return a build error. The builder checks edge types
and selected operand invariants; there is no standalone SSA verifier.

`kernel(input, output, rune_count)` uses three machine words. Inputs are
concatenated in signature order, row major. The launcher accepts whitespace
separated numbers or a JSON array with one string. It validates the count
before entering the kernel. Output is private until success. The callback
counts Unicode scalars in a length-delimited UTF-8 buffer, including NUL.

Each checked operation produces a value and an overflow or nonfinite flag.
The status is `INT64_MAX` on success. Otherwise it encodes the graph step
in the high word and the logical lane in the low word. Bit 31 distinguishes
matrix accumulation from multiplication. The first failure within a matrix
product wins. Across fused steps, an earlier step failing on a later lane
takes precedence over an already observed reduction failure. Pure arithmetic
can continue after failure; extending this to effects would need explicit
guards. Both emitters rely on overflow immediately following its operation.

This is a value and arithmetic failure experiment. It has a smaller input
grammar and diagnostic format than the production runtime. Floating-point
decimal spelling, source mapping through helpers, filtered indices, malformed
JSON and complete failure metadata are outside the equivalence claim.
Matrix lowering has no packing, tiling or range-based fast path.

## Memory of large inputs

[memory.py](memory.py) measures the time and the peak resident memory of
programs that hold a 100 MB file, on every engine: JSON decoding, byte and text
reads, and many different failures. Its docstring lists the settings. `TRACE=1`
preloads [allocations.c](allocations.c), which writes a line for every large
allocation, and shows how many copies are alive (`bn-1cgcd`).

## Reproduce

```sh
python3 -B performance/native-ir/check.py
PATH="$(dirname "$(rustup which rustc)"):$PATH" python3 -B performance/native-ir/bench.py > target/native-results.tsv
python3 performance/native-ir/medians.py < target/native-results.tsv
```

See [protocol](protocol.md). Override `TRIAL_CPU` if CPU 6 is unavailable.
The checker compares parsed values and arithmetic error kinds, including
logical indices where supplied by the interpreter. It builds a new expression
in a temporary file as well as the checked-in programs. The benchmark checks
successful outputs against Python, includes a warmup and records five samples
per program and backend. `--bench` repeats the kernel after parsing and
allocation. The stock column measures the normal executable only.
`build_kib` and `run_kib` are wait4 peak RSS, not summed process-tree memory.
Times are nanoseconds. Phase totals omit startup, temporary file management
and teardown. The frontend estimate subtracts SSA construction from time
through source remapping. Emission includes object writing and backend IR
formatting. Binary sizes are unstripped bytes.
