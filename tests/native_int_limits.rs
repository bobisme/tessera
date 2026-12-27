//! Every operation that gives an Int, at the ends of 64 bits and just beyond:
//! a build gives the same value as `run`, or stops with the same failure.
//!
//! `run` has larger Ints, so `Packaged::compare` also accepts that a build stops
//! with the error that names its limit.
//! Another value stays a failure of this test, so an operation that would
//! return one instead of stopping is found here.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each};
use std::{collections::BTreeSet, fs, path::Path};
use tessera::catalogue::PRIMITIVES;

/// The ends of 64 bits, and what lies beside them and beside 0. `BEYOND` does
/// not fit, so a build refuses it as input.
const NUMBERS: [&str; 9] = [
    "-9223372036854775808",
    "-9223372036854775807",
    "-3037000500",
    "-1",
    "0",
    "2",
    "4611686018427387904",
    "9223372036854775806",
    "9223372036854775807",
];
const BEYOND: [&str; 2] = ["-9223372036854775809", "9223372036854775808"];

const LISTS: [&str; 9] = [
    "[]",
    "[9223372036854775807]",
    "[-9223372036854775808]",
    "[9223372036854775807,1,-1]",
    "[-9223372036854775808,-1,1]",
    "[9223372036854775806,1]",
    "[4611686018427387904,2,0]",
    "[-9223372036854775808,-1]",
    "[-9223372036854775808,9223372036854775807]",
];

/// Each program chooses one operation by number, so that a few builds do. An
/// operation has the names of the primitives and library functions that it is
/// the test of.
struct Operation(&'static [&'static str], &'static str);

const PAIRS: &[Operation] = &[
    Operation(&["add"], "a + b"),
    Operation(&["subtract"], "a - b"),
    Operation(&["multiply"], "a × b"),
    Operation(&["quotient"], "quotient(a, b)"),
    Operation(&["negate"], "-a"),
    // The error is a value here. A build must not give it where `run` gives
    // the quotient, which fits no word for the smallest number and -1.
    Operation(
        &["quotientResult"],
        "match quotientResult(a, b)\n      Ok(n) → n\n      Err(why) → length(why)",
    ),
    Operation(&["if"], "if a > b then a - 1 else b + 1"),
    Operation(&["iterate"], "iterate(x ↦ x + b, 2, a)"),
    Operation(&["toInt", "toI64"], "toInt(toI64(a)) + b"),
    Operation(&["remainder"], "math.remainder(a, b)"),
    Operation(&["modulo"], "math.modulo(a, b)"),
    Operation(&["gcd"], "math.gcd(a, b)"),
    Operation(&["abs", "magnitude"], "math.abs(a) - b"),
    Operation(
        &["sign", "signOf", "clamp"],
        "math.sign(a) + math.clamp(b, a, a)",
    ),
    Operation(&["square"], "math.square(a)"),
    Operation(&["powerInt"], "math.powerInt(a, if b > 3 then 3 else b)"),
    Operation(&["powerInt"], "math.powerInt(math.remainder(a, 4), b)"),
    Operation(&["daysInMonth"], "date.daysInMonth(a, 2)"),
    Operation(
        &["toDays", "weekday", "dayOfYear"],
        "date.toDays(⟨year: a ∥ month: 2 ∥ day: 1⟩)",
    ),
    Operation(
        &["asNanoseconds", "nanoseconds", "seconds", "milliseconds"],
        "time.asNanoseconds(time.seconds(a)) + time.asNanoseconds(time.nanoseconds(b))",
    ),
    Operation(
        &["unixNanoseconds"],
        "time.unixNanoseconds(time.fromUnixNanoseconds(a)) + b",
    ),
    Operation(&["max", "min"], "math.max(a, b) - math.min(a, b)"),
];

const FROM_LISTS: &[Operation] = &[
    Operation(&["sum"], "sum(xs)"),
    Operation(&["product"], "product(xs)"),
    Operation(&["fold"], "fold((a, x) ↦ a - x, 0, xs)"),
    Operation(&["scan"], "sum(scan((a, x) ↦ a + x, 1, xs))"),
    Operation(&["map"], "length(map(x ↦ x × 2, xs))"),
    Operation(&["length"], "length(xs) - 9223372036854775807"),
    Operation(&["sort", "index"], "(xs → sort)[0] - 1"),
    Operation(&["reverse", "slice"], "sum(slice(0, 1, reverse(xs)))"),
    Operation(
        &["frequencies"],
        "sum(map(((k, n)) ↦ k + n, mapEntries(frequencies(xs))))",
    ),
    Operation(&["distinct"], "sum(distinct(xs))"),
    Operation(&["elementwise"], "length(xs + xs)"),
    Operation(&["scanAfter"], "sum(seq.scanAfter((a, x) ↦ a + x, 1, xs))"),
    Operation(
        &["reduce"],
        "sum(segmented.reduce((a, x) ↦ a + x, 0, segmented.fromNested([xs, xs])))",
    ),
    Operation(
        &["foldWhile"],
        "foldWhile((a, x) ↦ if x = 0 then Stop(a) else Continue(a + x), 0, xs)",
    ),
    Operation(&["retryDelay"], "getOr(seq.max(xs), 0) + 1"),
];

/// The same steps on I64. Their failure stays the same when `run` has larger
/// Ints, so a place that takes an I64 for an Int is found here.
const SIZED_PAIRS: &[Operation] = &[
    Operation(&[], "a + b"),
    Operation(&[], "a - b"),
    Operation(&[], "a × b"),
    Operation(&[], "quotient(a, b)"),
    Operation(&[], "-a"),
    Operation(
        &[],
        "match quotientResult(a, b)\n      Ok(n) → n\n      Err(why) → toI64(length(why))",
    ),
    Operation(&[], "iterate(x ↦ x + b, 2, a)"),
];
const SIZED_LISTS: &[Operation] = &[
    Operation(&[], "sum(xs)"),
    Operation(&[], "product(xs)"),
    Operation(&[], "fold((a, x) ↦ a - x, 0, xs)"),
    Operation(&[], "sum(scan((a, x) ↦ a + x, 1, xs))"),
    Operation(&[], "sum(map(x ↦ -x, xs))"),
    Operation(&[], "sum(xs + xs)"),
    Operation(&[], "sum(seq.scanAfter((a, x) ↦ a + x, 1, xs))"),
    Operation(
        &[],
        "sum(segmented.reduce((a, x) ↦ a + x, 0, segmented.fromNested([xs, xs])))",
    ),
    Operation(
        &[],
        "sum(segmented.values(segmented.scanAfter((a, x) ↦ a × x, 2, segmented.fromNested([xs, xs]))))",
    ),
    Operation(
        &[],
        "foldWhile((a, x) ↦ if x = 0 then Stop(a) else Continue(a + x), 0, xs)",
    ),
];

/// Numbers that a program reads from text. `parseInt` returns an error for a
/// number beyond 64 bits.
const FROM_TEXT: &[Operation] = &[
    Operation(
        &["parseInt"],
        "match text.parseInt(s)\n      Ok(n) → n\n      Err(error) → -7 - error.offset",
    ),
    Operation(
        &["parseIntBase"],
        "match text.parseIntBase(s, 10)\n      Ok(n) → n\n      Err(error) → -7 - error.offset",
    ),
];

const TEXTS: [&str; 8] = [
    "9223372036854775807",
    "9223372036854775808",
    "-9223372036854775808",
    "-9223372036854775809",
    "+9223372036854775807",
    "18446744073709551616",
    "-0",
    "x",
];

const FROM_REALS: &[Operation] = &[
    Operation(&["toInt of an F64"], "toInt(x)"),
    Operation(&["floor"], "math.floor(x)"),
    Operation(&["ceiling"], "math.ceiling(x)"),
    Operation(&["truncate"], "math.truncate(x)"),
    Operation(&["round"], "math.round(x)"),
];

/// 2^63 is an F64, and so is the last one below it.
const REALS: [&str; 8] = [
    "9223372036854775808.0",
    "9223372036854774784.0",
    "-9223372036854775808.0",
    "-9223372036854777856.0",
    "1e300",
    "0.5",
    "-0.0",
    "4503599627370497.5",
];

/// Whole programs on arrays, one operation each.
const ARRAYS: &[(&str, &str, &str)] = &[
    ("sum", "main(xs) ← sum(xs)", ""),
    ("product", "main(xs) ← xs → product", ""),
    ("abs", "main(xs) ← xs → abs", ""),
    ("sign", "main(xs) ← xs → sign", ""),
    ("scanSum", "main(xs) ← xs → scanSum", ""),
    ("lagDiff", "main(xs) ← xs → lagDiff 1", ""),
    ("windowSum", "main(xs) ← xs → windowSum 2", ""),
    ("rowSum", "main(xs) ← xs → rowSum 2", ""),
    ("positive", "main(xs) ← xs → positive → sum", ""),
    ("reverse", "main(xs) ← xs → reverse", ""),
    ("sort", "main(xs) ← xs → sort", ""),
    (
        "keysByCount",
        "main(xs) ← xs → frequencies → keysByCount(desc)",
        "",
    ),
    ("take", "main(xs) ← xs → take 1", ""),
    ("elementwise", "main(xs) ← xs × xs - xs", ""),
    ("indexed_sum", "main(xs) ← ∑i,j (xs[i] - xs[j])²", ""),
    (
        "sum of a matrix",
        "main(a) : Matrix Int m n → Int ← sum(a)",
        "m=2,n=2",
    ),
    (
        "sumAxis",
        "main(a) : Matrix Int m n → Vec Int n ← a → sumAxis 0",
        "m=2,n=2",
    ),
    (
        "matmul",
        "main(a) : Matrix Int m m → Matrix Int m m ← a @ a",
        "m=2",
    ),
];

const ROWS: [&str; 7] = [
    "9223372036854775807",
    "-9223372036854775808",
    "9223372036854775807 1 -1",
    "-9223372036854775808 9223372036854775807",
    "4611686018427387904 2 0",
    "3037000500 -3037000500",
    "9223372036854775808 1",
];
const SQUARES: [&str; 5] = [
    "9223372036854775807 0 1 0",
    "-9223372036854775808 0 0 -1",
    "3037000500 3037000500 3037000500 3037000500",
    "1 2 3 4",
    "9223372036854775808 0 0 0",
];

const USES: &str = "use std.date as date
use std.math as math
use std.segmented as segmented
use std.seq as seq
use std.text as text
use std.time as time

";

fn choice(parameters: &str, types: &str, operations: &[Operation]) -> String {
    let number = if types.contains("I64") { "I64" } else { "Int" };
    let mut source =
        format!("main(which, {parameters}) : Int × {types} → {number} ←\n  match which\n");
    for (at, operation) in operations.iter().enumerate() {
        source += &format!("    {at} → {}\n", operation.1);
    }
    let used = |line: &&str| {
        line.split_once(" as ")
            .is_none_or(|(_, name)| source.contains(&format!("{name}.")))
    };
    let uses: Vec<_> = USES.lines().filter(used).collect();
    format!("{}\n{source}    _ → 0\n", uses.join("\n"))
}

/// Compare the operations on every input, and return how often a number needed
/// more than 64 bits: a build stopped at its limit, or an I64 stopped `run`.
fn compare(name: &str, source: &str, inputs: &[String]) -> usize {
    let packaged = Packaged::new();
    let mut program = packaged.program(name, source);
    program.at_limit = true;
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let (runs, limited) = packaged.compare_counted(&program, &inputs);
    if cfg!(tessera_second_run) {
        // The same program with the evaluator never stops there. One with std.time
        // has no second run yet.
        program.second_run = true;
        program.stock = false;
        let (built, binary) = packaged.build(&program, "cranelift");
        std::fs::remove_file(binary).unwrap();
        let said = String::from_utf8(built.stdout).unwrap();
        let time = said.contains("a program with effects, tasks or std.time");
        assert_eq!(time, source.contains("use std.time"), "{name}: {said}");
        if !time {
            let (_, limited) = packaged.compare_counted(&program, &inputs);
            assert_eq!(limited, 0, "{name}");
        }
    }
    let stopped = |run: &&std::process::Output| {
        !run.status.success() && diagnostic(run).to_string().contains("overflow")
    };
    limited + runs.iter().filter(stopped).count()
}

/// The part `part` of `PAIRS`, so that no test takes long.
fn pairs(part: usize) {
    let chunk = PAIRS.chunks(PAIRS.len().div_ceil(PARTS)).nth(part).unwrap();
    let mut inputs = vec![];
    for which in 0..chunk.len() {
        for a in NUMBERS {
            inputs.extend(NUMBERS.map(|b| format!("{which} {a} {b}")));
        }
    }
    // A number beyond is refused as input, whatever is asked.
    inputs.extend(
        BEYOND
            .iter()
            .flat_map(|n| [format!("0 {n} 1"), format!("0 1 {n}")]),
    );
    let source = choice("a, b", "Int × Int", chunk);
    let stopped = compare(&format!("pairs{part}"), &source, &inputs);
    assert!(stopped > 10, "only {stopped} runs left 64 bits");
}

macro_rules! pairs {
    ($($name:ident: $part:literal;)*) => {
        const PARTS: usize = [$($part),*].len();
        $(#[test]
        fn $name() {
            pairs($part);
        })*
    };
}
pairs! {
    arithmetic_on_two_numbers_0: 0;
    arithmetic_on_two_numbers_1: 1;
    arithmetic_on_two_numbers_2: 2;
    arithmetic_on_two_numbers_3: 3;
    arithmetic_on_two_numbers_4: 4;
    arithmetic_on_two_numbers_5: 5;
}

#[test]
fn sequences() {
    let lists = LISTS.iter().map(|list| list.to_string());
    let lists: Vec<_> = lists.chain([format!("[1,{}]", BEYOND[1])]).collect();
    let inputs: Vec<_> = (0..FROM_LISTS.len())
        .flat_map(|which| lists.iter().map(move |list| format!("[{which},{list}]")))
        .collect();
    let source = choice("xs", "Seq Int", FROM_LISTS);
    let stopped = compare("lists", &source, &inputs);
    assert!(stopped > 40, "only {stopped} runs left 64 bits");
}

#[test]
fn sized_numbers() {
    let mut inputs = vec![];
    for which in 0..SIZED_PAIRS.len() {
        for a in NUMBERS {
            inputs.extend(NUMBERS.map(|b| format!("{which} {a} {b}")));
        }
    }
    let source = choice("a, b", "I64 × I64", SIZED_PAIRS);
    let stopped = compare("sized_pairs", &source, &inputs);
    assert!(stopped > 50, "only {stopped} runs left 64 bits");
}

#[test]
fn sized_sequences() {
    let inputs: Vec<_> = (0..SIZED_LISTS.len())
        .flat_map(|which| LISTS.map(|list| format!("[{which},{list}]")))
        .collect();
    let source = choice("xs", "Seq I64", SIZED_LISTS);
    let stopped = compare("sized_lists", &source, &inputs);
    assert!(stopped > 30, "only {stopped} runs left 64 bits");
}

#[test]
fn numbers_in_text() {
    let inputs: Vec<_> = (0..FROM_TEXT.len())
        .flat_map(|which| TEXTS.iter().map(move |text| format!("[{which},{text:?}]")))
        .collect();
    compare("texts", &choice("s", "String", FROM_TEXT), &inputs);
}

#[test]
fn numbers_from_floats() {
    let inputs: Vec<_> = (0..FROM_REALS.len())
        .flat_map(|which| REALS.iter().map(move |x| format!("{which} {x}")))
        .collect();
    compare("floats", &choice("x", "F64", FROM_REALS), &inputs);
}

#[test]
fn numbers_in_json_and_records() {
    let source = "type Row ← ⟨n: Int ∥ more: Option Int⟩
main(row, table) : Row × Map String Int → (Int, Option Int, Map String Int) ←
  (row.n, row.more, table)
";
    let inputs: Vec<_> = NUMBERS
        .iter()
        .chain(&BEYOND)
        .flat_map(|n| {
            [
                format!(r#"[{{"n":{n},"more":null}},[]]"#),
                format!(r#"[{{"n":1,"more":{{"some":{n}}}}},[]]"#),
                format!(r#"[{{"n":1,"more":null}},[["key",{n}]]]"#),
            ]
        })
        .collect();
    compare("records", source, &inputs);
}

#[test]
fn arrays() {
    let packaged = Packaged::new();
    each(ARRAYS, |&(name, source, dims)| {
        let file = format!("array{}", name.replace(' ', "_"));
        let text = format!("{source}\n");
        let mut program = packaged.program(&file, &text);
        // Stock Rust words a number beyond 64 bits in a matrix differently
        // (bn-3idr).
        program.stock = dims.is_empty();
        program.at_limit = true;
        let square = !dims.is_empty();
        let inputs = if square { &SQUARES[..] } else { &ROWS[..] };
        let inputs: Vec<_> = inputs.iter().map(|&input| (dims, input)).collect();
        packaged.compare(&program, &inputs);
    });
}

/// What gives an Int that is only a count, a place or a number from outside,
/// so it stays far from the ends of 64 bits or fits one word by its source.
const SMALL: &[&str] = &[
    // Offsets, sizes and counts of things in memory.
    "byteFind",
    "byteDecodeChunk",
    "jsonQuote",
    "jsonByteLength",
    "runeIds",
    "unicodeScalarOffsets",
    "unicodeGraphemeOffsets",
    "regexSpans",
    "utf8ErrorOffset",
    "unicodeWordFrequencies",
    "std.bytes.size",
    "std.bytes.find",
    "std.bytes.position",
    "std.bytes.remaining",
    "std.machine.scanMachineBatch",
    "std.machine.scanMachineEdits",
    "std.segmented.offsets",
    "std.segmented.count",
    "std.text.scalarOffsets",
    "std.text.graphemeOffsets",
    "std.text.toUtf16",
    "std.text.codePoint",
    "std.text.countUtf8Words",
    // Its bounds are in the input, as one word each.
    "randomInt",
    "std.http.get",
    // The same as `parseInt` on the spelling of a token.
    "std.json.decimalInt",
    // They add a few numbers of a date, as `toDays` does.
    "std.date.toUnixSeconds",
    // It adds up the offsets of a range, whose ends are inputs.
    "std.seq.range",
    // Its limits are counts of attempts and milliseconds.
    "std.workflow.retryDelay",
];

/// Native builds refuse these, so there is nothing to compare.
const REFUSED: &[(&str, &str)] = &[
    // No source text gives it; quantiles in the library use other operations.
    ("selectRank", "bn-1rkna"),
    ("parSum", "bn-1rkna"),
    ("intAnd", "bn-2xq48"),
    ("std.bits.bitAnd", "bn-2xq48"),
    ("std.bits.bitOr", "bn-2xq48"),
    ("std.bits.bitXor", "bn-2xq48"),
    ("std.bits.bitNot", "bn-2xq48"),
    ("std.bits.shiftLeft", "bn-2xq48"),
    ("std.bits.shiftRight", "bn-2xq48"),
    ("std.bits.countOnes", "bn-2xq48"),
];

/// Public functions of the library whose stated result has an Int.
fn library() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib/1");
    let mut found = vec![];
    let mut folders = vec![root.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let module = path.strip_prefix(&root).unwrap().with_extension("");
            // `math/whole.tes` is what `std.math` offers.
            let module = module.components().next().unwrap();
            let module = module.as_os_str().to_str().unwrap().to_owned();
            for line in fs::read_to_string(&path).unwrap().lines() {
                let Some(rest) = line.strip_prefix("pub ") else {
                    continue;
                };
                let head = rest.split('←').next().unwrap();
                let Some((_, result)) = head.rsplit_once('→') else {
                    continue;
                };
                let mut words = result.split(|c: char| !c.is_alphanumeric());
                if !rest.starts_with("type ") && words.any(|word| word == "Int") {
                    let name = rest.split(['(', ':', ' ']).next().unwrap();
                    found.push(format!("std.{module}.{name}"));
                }
            }
        }
    }
    found
}

#[test]
fn every_operation_that_gives_an_int_is_listed() {
    let tables = [PAIRS, FROM_LISTS, FROM_TEXT, FROM_REALS];
    let mut known: BTreeSet<&str> = tables
        .into_iter()
        .flatten()
        .flat_map(|op| op.0)
        .copied()
        .collect();
    known.extend(ARRAYS.iter().map(|(name, ..)| *name));
    known.extend(SMALL);
    known.extend(REFUSED.iter().map(|(name, _)| *name));
    let mut missing = BTreeSet::new();
    for primitive in PRIMITIVES {
        let results = primitive.signature.split(';');
        let gives = results
            .filter_map(|one| one.rsplit_once('→'))
            .any(|(_, result)| result.contains("Int"));
        if gives && !known.contains(primitive.name) {
            missing.insert(primitive.name.to_owned());
        }
    }
    let functions = library();
    assert!(functions.len() > 30, "{functions:?}");
    for function in functions {
        let short = function.rsplit('.').next().unwrap();
        if !known.contains(function.as_str()) && !known.contains(short) {
            missing.insert(function);
        }
    }
    assert!(
        missing.is_empty(),
        "compare these at the ends of 64 bits, or say why not: {missing:?}"
    );
}
