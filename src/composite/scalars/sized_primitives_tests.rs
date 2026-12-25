//! What each primitive does with an I64 or a U8 where it takes an Int. The type
//! check alone tells an I64 from an Int, so a primitive without a row fails this test.
use super::{program, twin};
use crate::catalogue::PRIMITIVES;
use std::collections::{BTreeMap, BTreeSet};

enum With {
    /// The program checks, and still does with I64 for every Int.
    Takes(&'static str),
    /// The program checks, and is refused with this message once every Int is
    /// an I64.
    Refuses(&'static str, &'static str),
    /// It takes no whole number, or any value at all without looking inside.
    NoInt,
}
use With::{NoInt, Refuses, Takes};

const NO_ARRAYS: &str = "this array operation does not take U8 yet";
const WRITE_TO_INT: &str = "got I64; write toInt(";

#[rustfmt::skip]
const TABLE: &[(&str, With)] = &[
    // Arithmetic and comparison.
    ("add", Takes("main(a: Int, b: Int) → Int ← a + b + 1")),
    ("subtract", Takes("main(a: Int, b: Int) → Int ← a - b - 1")),
    ("multiply", Takes("main(a: Int, b: Int) → Int ← a × b × 2")),
    ("divide", Takes("main(a: Int, b: Int) → F64 ← a ÷ b")),
    ("negate", Takes("main(a: Int) → Int ← -a")),
    ("equality", Takes("main(a: Int, b: Int) → Bool ← a = b or a ≠ 1")),
    ("order", Takes("main(a: Int, b: Int) → Bool ← a < b or 1 ≤ a")),
    ("quotient", Takes("main(a: Int, b: Int) → Int ← quotient(a, b)")),
    ("quotientResult", Takes("main(a: Int, b: Int) → Result Int String ← quotientResult(a, b)")),
    ("intAnd", Refuses("use std.bits (bitAnd)\nmain(a: Int, b: Int) → Int ← bitAnd(a, b)", WRITE_TO_INT)),
    ("if", Takes("main(a: Int, b: Int) → Int ← if a > 1 then b else 0")),
    ("where", Takes("main(a: Int, b: Int) → Int ← where(a > 1, b, 0)")),
    ("abs", Takes("main(xs: Vec Int n) → Vec Int n ← xs → abs")),
    ("sign", Takes("main(xs: Vec Int n) → Vec Int n ← xs → sign")),
    // Conversions.
    ("toInt", Takes("main(a: Int) → Int[0..9] ← toInt[0..9](a)")),
    ("toI64", Takes("main(a: Int) → I64 ← toI64(a)")),
    ("toU8", Takes("main(a: Int) → U8 ← toU8(a)")),
    ("toF64", Takes("main(a: Int) → F64 ← toF64(a)")),
    ("toF32", Takes("main(a: Int) → F32 ← toF32(a)")),
    ("unicodeRune", Refuses("use std.text (fromCodePoint)\nmain(a: Int) → Option Rune ← fromCodePoint(a)", WRITE_TO_INT)),
    // Whole sequences and arrays.
    ("sum", Takes("main(xs: Seq Int) → Int ← sum(xs)")),
    ("product", Takes("main(xs: Seq Int) → Int ← product(xs)")),
    ("parSum", Takes("main(xs: Seq Int) → Int ← parSum(xs)")),
    ("length", Takes("main(xs: Seq Int, a: Int) → Int ← a + length(xs)")),
    ("vectorOnly", Takes("use std.stats (mean)\nmain(xs: Seq Int) → F64 ← mean(xs)")),
    ("floatItems", Takes("use std.stats (variance)\nmain(xs: Seq Int) → F64 ← variance(xs)")),
    ("index", Takes("main(xs: Seq Int, i: Int) → Int ← xs[i]")),
    ("slice", Takes("main(xs: Seq Int, i: Int) → Seq Int ← slice(0, i, xs)")),
    ("stack", Takes("main(xs: Vec Int 2) → Int ← sum(stack(map(x ↦ x + 1, xs)))")),
    ("map", Takes("main(xs: Seq Int) → Seq Int ← map(x ↦ x + 1, xs)")),
    ("parMap", Takes("main(xs: Seq Int) → Seq Int ← parMap(x ↦ x + 1, xs)")),
    ("mapRows", Takes("main(xs) : Matrix Int m n → Vec Int m ← mapRows(row ↦ sum(row), xs)")),
    ("filter", Takes("main(xs: Seq Int) → Seq Int ← filter(x ↦ x > 1, xs)")),
    ("fold", Takes("main(xs: Seq Int) → Int ← fold((a, x) ↦ a + x, 0, xs)")),
    ("scan", Takes("main(xs: Seq Int) → Seq Int ← scan((a, x) ↦ a + x, 0, xs)")),
    ("iterate", Takes("main(a: Int, n: Int) → Int ← iterate(x ↦ x + 1, n, a)")),
    ("foldWhile", Takes("main(xs: Seq Int) → Int ← foldWhile((a, x) ↦ if a > 9 then Stop(a) else Continue(a + x), 0, xs)")),
    ("loopFuel", Takes("main(a: Int) → Result Int Int ← loopFuel(x ↦ if x > 9 then Stop(x) else Continue(x + 1), a, a)")),
    ("loopDecreasing", Takes("main(a: Int) → Int ← loopDecreasing(x ↦ if x ≤ 0 then Stop(x) else Continue(x - 1), a)")),
    ("tryFold", Takes("main(xs: Seq Int) → Result Int String ← tryFold((a, x) ↦ if x > 9 then Err(\"big\") else Ok(a + x), 0, xs)")),
    ("equalEach", Takes("main(xs: Vec Int n, ys: Vec Int n) → Vec Bool n ← equalEach(xs, ys)")),
    ("distinct", Takes("main(xs: Seq Int) → Seq Int ← distinct(xs)")),
    ("reverse", Takes("main(xs: Seq Int) → Seq Int ← reverse(xs)")),
    ("sort", Takes("main(xs: Seq Int) → Seq Int ← sort(xs)")),
    ("sortBy", Takes("main(xs: Seq Int) → Seq Int ← sortBy(x ↦ -x, xs)")),
    ("frequencies", Takes("main(xs: Seq Int) → Seq Int ← map(((k, n)) ↦ k, mapEntries(frequencies(xs)))")),
    ("for", Takes("check(x: Int) → Unit ← ()\nmain(xs: Seq Int) → Unit ←\n  for x in xs\n    check(x + 1)")),
    // Integer pipelines over one vector.
    ("keysByCount", Takes("main(xs) : Vec Int n → Vec Int _ ← xs → frequencies → keysByCount(desc)")),
    ("take", Takes("main(xs) : Vec Int n → Vec Int 2 ← xs → take 2")),
    // Only programs without types have this one.
    ("selectRank", NoInt),
    ("positive", Takes("main(xs) : Vec Int n → Vec Int _ ← xs → positive")),
    ("lagDiff", Takes("main(xs) : Vec Int n → Vec Int _ ← xs → lagDiff 1")),
    ("windowSum", Takes("main(xs) : Vec Int n → Vec Int _ ← xs → windowSum 2")),
    ("rowSum", Takes("main(xs) : Vec Int n → Vec Int _ ← xs → rowSum 2")),
    ("scanSum", Takes("main(xs) : Vec Int n → Vec Int n ← xs → scanSum")),
    ("indexed_sum", Takes("main(xs) : Vec Int n → Int ← ∑i xs[i]")),
    // Ranked arrays.
    ("transpose", Takes("main(xs) : Matrix Int m n → Matrix Int n m ← xs → transpose")),
    ("swapAxes", Takes("main(xs) : Matrix Int m n → Matrix Int n m ← xs → swapAxes 0 1")),
    ("sliceAxis", Takes("main(xs) : Matrix Int 3 n → Matrix Int 1 n ← xs → sliceAxis 0 1 2")),
    ("compact", Takes("main(xs) : Matrix Int m n → Matrix Int n m ← xs → transpose → compact")),
    ("flatten", Takes("main(xs) : Matrix Int 2 3 → Vec Int 6 ← xs → flatten")),
    ("reshape", Takes("main(xs) : Matrix Int 2 3 → Matrix Int 3 2 ← xs → reshape [3,2]")),
    ("sumAxis", Takes("main(xs) : Matrix Int m n → Vec Int n ← xs → sumAxis 0")),
    ("matmul", Takes("main(a, b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b")),
    ("einsum", Takes("main(a, b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← einsum[ik,kj→ij](a, b)")),
    ("sqrt", NoInt),
    ("exp", NoInt),
    ("softmax", NoInt),
    ("layerNorm", NoInt),
    ("causalSoftmax", NoInt),
    ("attention", NoInt),
    ("embedding", NoInt),
    ("crossEntropy", NoInt),
    ("grad", NoInt),
    // Maps and sets.
    ("mapFromEntries", Takes("main(a: Int) → Map Int Int ← mapFromEntries([(a, 1), (2, a)])")),
    ("mapInsert", Takes("main(m: Map Int Int) → Map Int Int ← mapInsert(1, 2, m)")),
    ("mapRemove", Takes("main(m: Map Int Int) → Map Int Int ← mapRemove(1, m)")),
    ("mapGet", Takes("main(m: Map Int Int) → Int ← mapGet(1, m)")),
    ("mapEntries", Takes("main(m: Map Int Int) → Seq (Int, Int) ← mapEntries(m)")),
    ("setFromItems", Takes("main(xs: Seq Int) → Set Int ← setFromItems(xs)")),
    ("setInsert", Takes("main(s: Set Int) → Set Int ← setInsert(1, s)")),
    ("setRemove", Takes("main(s: Set Int) → Set Int ← setRemove(1, s)")),
    ("setItems", Takes("main(s: Set Int) → Seq Int ← setItems(s)")),
    ("containsKey", Takes("main(s: Set Int) → Bool ← containsKey(1, s)")),
    ("serializeSorted", Takes("main(s: Set Int) → String ← serializeSorted(s)")),
    // Option, Result and products.
    ("Some", Takes("main(a: Int) → Option Int ← if a > 1 then Some(a) else Some(1)")),
    ("None", Takes("main(a: Int) → Option Int ← if a > 1 then Some(a) else None()")),
    ("Ok", Takes("main(a: Int) → Result Int String ← if a > 1 then Ok(a) else Ok(1)")),
    ("Err", Takes("main(a: Int) → Result Int Int ← if a > 1 then Err(a) else Err(1)")),
    ("getOr", Takes("main(a: Int) → Int ← getOr(Some(a), 1)")),
    ("mapErr", Takes("main(a: Int) → Result Int Int ← mapErr(e ↦ e + 1, if a > 1 then Err(a) else Ok(a))")),
    ("pair", Takes("main(a: Int) → ⟨first: Int ∥ second: Int⟩ ← pair(a, 1)")),
    ("isOk", NoInt),
    ("fromRunes", NoInt),
    ("unicodeJoinLiteral", NoInt),
    ("withFile", NoInt),
    ("cancel", NoInt),
    ("closeSend", NoInt),
    ("closeReceive", NoInt),
    ("discard", NoInt),
    // Text and bytes. Offsets and counts are Ints.
    ("runeIds", NoInt),
    ("byteFind", NoInt),
    ("bytePushChunk", NoInt),
    ("byteDecodeChunk", NoInt),
    ("byteJoinChunks", NoInt),
    ("bytePack", NoInt),
    ("byteUnpack", NoInt),
    ("unicodeNormalize", NoInt),
    ("unicodeScalarOffsets", NoInt),
    ("unicodeGraphemeOffsets", NoInt),
    ("unicodeSliceBytes", Refuses("use std.text as text\nmain(s: String, a: Int) → Bool ← isOk(text.sliceBytes(s, 0, a))", WRITE_TO_INT)),
    ("regexSpans", NoInt),
    ("unicodeWordFrequencies", NoInt),
    // The JSON readers take limits, which are Ints.
    ("jsonLook", NoInt),
    ("jsonToken", NoInt),
    ("jsonQuote", NoInt),
    ("jsonByteLength", NoInt),
    ("jsonPush", NoInt),
    ("jsonRemember", NoInt),
    ("jsonFinish", NoInt),
    ("jsonEntry", NoInt),
    // Random numbers are Ints. A seed or an index can become unbounded later.
    ("randomKey", Refuses("use std.random (key, saveKey)\nmain(a: Int) → String ← saveKey(key(a))", "randomKey expects Int")),
    ("randomDerive", Refuses("use std.random (key, derive, saveKey)\nmain(a: Int) → String ← saveKey(derive(key(1), a))", "an Int or String label")),
    ("randomSplit", Refuses("use std.random (key, split)\nmain(a: Int) → Seq String ← map(_ ↦ \"k\", split(key(1), a))", "an Int count")),
    ("randomInt", Refuses("use std.random (key, uniformIntAt)\nmain(a: Int) → Bool ← uniformIntAt(key(1), 0, 9, a) > 3", "Int index and Int bounds")),
    ("randomUnitF64", Refuses("use std.random (key, uniformF64At)\nmain(a: Int) → F64 ← uniformF64At(key(1), a)", "an Int index")),
    ("randomSaveKey", NoInt),
    ("randomRestoreKey", NoInt),
    ("randomSeedKey", NoInt),
    // Time and the outside world count in Ints.
    ("nanoseconds", Refuses("use std.time (nanoseconds)\nmain(a: Int) → Duration ← nanoseconds(a)", WRITE_TO_INT)),
    ("milliseconds", Refuses("use std.time (milliseconds)\nmain(a: Int) → Duration ← milliseconds(a)", WRITE_TO_INT)),
    ("seconds", Refuses("use std.time (seconds)\nmain(a: Int) → Duration ← seconds(a)", WRITE_TO_INT)),
    ("fromUnixNanoseconds", Refuses("use std.time (fromUnixNanoseconds)\nmain(a: Int) → Timestamp ← fromUnixNanoseconds(a)", WRITE_TO_INT)),
    ("asNanoseconds", NoInt),
    ("unixNanoseconds", NoInt),
    ("readUpTo", Refuses("use std.fs (withFile, readUpTo)\nmain(a: Int) → Result Bytes IOError ← withFile(\"x\", ReadOnly, file ↦ readUpTo(a, file))", "I64")),
    ("streamFile", Refuses("use std.fs (streamFile)\nmain(a: Int) → Result (Seq Bytes) IOError ← takeUpTo(1, streamFile(a, \"x\"))", "I64")),
    ("readFile", Refuses("use std.task (openFile, readFile)\nmain(a: Int) → Result Bytes IOError ←\n  file ← openFile(\"x\")?\n  readFile(file, a)", "I64")),
    ("std.net.read", Refuses("use std.net as net\nmain(a: Int) → Result Bytes IOError ←\n  c ← net.connect(\"x\")?\n  net.read(c, a)", "I64")),
    ("std.net.resolve", Refuses("use std.net as net\nmain(a: Int) → Result (Seq String) IOError ← net.resolve(\"x\", a)", "I64")),
    ("std.http.get", Refuses("use std.http as http\nmain(a: Int) → Result Bytes IOError ← Ok((http.get(\"x\", a)?).body)", "I64")),
    ("std.http.receive", NoInt),
    ("std.http.respond", NoInt),
    // Streams, tasks and channels carry any value. Their limits are Ints.
    ("streamFrom", Takes("main(xs: Seq Int) → Result (Seq Int) Never ← takeUpTo(3, streamFrom(xs))")),
    ("mapStream", Takes("main(xs: Seq Int) → Result (Seq Int) Never ← takeUpTo(3, mapStream(x ↦ Ok(x + 1), streamFrom(xs)))")),
    ("unfoldStream", Takes("main(a: Int) → Result (Seq Int) Never ← takeUpTo(3, unfoldStream(x ↦ Ok(Some((x, x + 1))), a))")),
    ("takeUpTo", Refuses("main(xs: Seq Bool, a: Int) → Result (Seq Bool) Never ← takeUpTo(a, streamFrom(xs))", "I64")),
    ("cancelStream", NoInt),
    ("scope", Takes("use std.task (scope)\nmain(a: Int) → Int ← scope(_ ↦ a + 1)")),
    ("both", Takes("use std.task (both)\nmain(a: Int) → (Int, Int) ← both(_ ↦ a + 1, _ ↦ a, [])")),
    ("mapConcurrent", Refuses("use std.task (mapConcurrent)\nmain(xs: Seq Bool, a: Int) → Seq Bool ← mapConcurrent(a, x ↦ x, xs, [])", "mapConcurrent expects an Int limit and a sequence or vector; write toInt(a)")),
    ("mapConcurrentUntil", NoInt),
    ("channel", Refuses("use std.task (scope, channel, closeSend)\nmain(a: Int) → Unit ← scope(_ ↦ closeSend(channel(a, 1).sender))", "I64")),
    ("fileChannel", NoInt),
    ("spawn", NoInt),
    ("join", NoInt),
    ("joinUntil", NoInt),
    ("bothUntil", NoInt),
    ("send", NoInt),
    ("receive", NoInt),
    ("receiveUntil", NoInt),
    ("drainUntil", NoInt),
];

/// The primitives that treat a U8 unlike an I64, with the message.
#[rustfmt::skip]
const ONLY_I64: &[(&str, &str)] = &[
    ("negate", "a U8 has none; write toInt(a)"),
    ("sortBy", "a U8 has none; write toInt(x)"),
    // A length may not fit.
    ("length", "add cannot mix U8 and Int; write toInt(a) + "),
    ("vectorOnly", "divide cannot mix U8 and Int"),
    ("floatItems", "divide cannot mix U8 and Int"),
    // Only the array evaluators have these (bn-b3m90).
    ("abs", NO_ARRAYS),
    ("sign", NO_ARRAYS),
    ("mapRows", NO_ARRAYS),
    ("keysByCount", NO_ARRAYS),
    ("take", NO_ARRAYS),
    ("positive", NO_ARRAYS),
    ("lagDiff", NO_ARRAYS),
    ("windowSum", NO_ARRAYS),
    ("rowSum", NO_ARRAYS),
    ("scanSum", NO_ARRAYS),
    ("indexed_sum", NO_ARRAYS),
    ("transpose", NO_ARRAYS),
    ("swapAxes", NO_ARRAYS),
    ("sliceAxis", NO_ARRAYS),
    ("compact", NO_ARRAYS),
    ("flatten", NO_ARRAYS),
    ("reshape", NO_ARRAYS),
    ("sumAxis", NO_ARRAYS),
    ("matmul", NO_ARRAYS),
    ("einsum", NO_ARRAYS),
];

/// Primitives whose signature names no type that an Int can have.
fn takes_no_number(signature: &str) -> bool {
    let input = signature.split_once('→').map_or("", |(input, _)| input);
    ![
        "Int",
        "Nat",
        "numeric",
        "T",
        "Seq",
        "Rows",
        "Parameters",
        "Array",
        "Axis",
    ]
    .iter()
    .any(|word| {
        crate::source::scan(input)
            .tokens
            .iter()
            .any(|t| &input[t.span.clone()] == *word)
    })
}

#[test]
fn every_primitive_states_what_it_does_with_an_i64() {
    let table: BTreeMap<_, _> = TABLE.iter().map(|(name, with)| (*name, with)).collect();
    assert_eq!(table.len(), TABLE.len(), "a primitive has two rows");
    let names: BTreeSet<_> = PRIMITIVES.iter().map(|p| p.name).collect();
    let missing: BTreeSet<_> = PRIMITIVES
        .iter()
        .filter(|p| !takes_no_number(p.signature) && !table.contains_key(p.name))
        .map(|p| p.name)
        // They pass on rows of any type without looking inside.
        .filter(|name| !name.starts_with("origin."))
        .collect();
    assert!(
        missing.is_empty(),
        "say what these do with an I64: {missing:?}"
    );
    let unknown: Vec<_> = table.keys().filter(|name| !names.contains(*name)).collect();
    assert!(unknown.is_empty(), "no such primitives: {unknown:?}");
}

#[test]
fn primitives_treat_an_i64_as_their_row_says() {
    let mut wrong = vec![];
    for (name, with) in TABLE {
        let (Takes(source) | Refuses(source, _)) = with else {
            continue;
        };
        if let Err(error) = program(source) {
            wrong.push(format!("{name} with Int: {error}"));
            continue;
        }
        match (with, program(&twin(source, "I64"))) {
            (Takes(_), Err(error)) => wrong.push(format!("{name} refuses I64: {error}")),
            (Refuses(..), Ok(())) => wrong.push(format!("{name} takes I64")),
            (Refuses(_, message), Err(error)) if !error.contains(message) => {
                wrong.push(format!("{name} refuses I64 with another message: {error}"));
            }
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn primitives_treat_a_u8_like_an_i64_or_say_why_not() {
    let mut wrong = vec![];
    let only: BTreeMap<_, _> = ONLY_I64.iter().copied().collect();
    for (name, with) in TABLE {
        let (Takes(source) | Refuses(source, _)) = with else {
            continue;
        };
        let message = match with {
            Refuses(_, message) => Some(message.replace("I64", "U8")),
            _ => only.get(name).map(|message| (*message).to_owned()),
        };
        match (message, program(&twin(source, "U8"))) {
            (None, Err(error)) => wrong.push(format!("{name} refuses U8: {error}")),
            (Some(_), Ok(())) => wrong.push(format!("{name} takes U8")),
            (Some(message), Err(error)) if !error.contains(&message) => {
                wrong.push(format!("{name} refuses U8 with another message: {error}"));
            }
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
