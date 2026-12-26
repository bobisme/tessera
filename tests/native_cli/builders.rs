//! Byte builders, `distinct` and widened errors, compared with the interpreter.
//! An append extends its builder in place only when nothing reads the old one,
//! so these programs keep, compare and finish older builders.
use super::{TESSERA, bytes, flat, fs, quoted, success};
use std::{path::Path, process::Command};

const HEADER: &str = "use std.bytes as bytes\nuse std.seq as seq\n\n";

/// Each takes a capacity, chunks as text, bytes and an index.
const BUILDERS: &[(&str, &str)] = &[
    // Every snapshot of a loop, read after all later appends.
    (
        "snapshots",
        "type Seen ← ⟨first: bytes.Builder ∥ old: bytes.Builder ∥ new: bytes.Builder ∥ total: Int⟩
main(cap, parts, b, n) : Int × Seq String × Bytes × Int → Result (Bytes, Bytes, Bytes, Int) bytes.Error ←
  start ← bytes.builder(cap)?
  base ← bytes.append(start, b)?
  end ← tryFold(turn, ⟨first: base ∥ old: start ∥ new: base ∥ total: n⟩, parts)?
  Ok((bytes.finish(end.first), bytes.finish(end.old), bytes.finish(end.new), end.total))

turn(seen, part) : Seen × String → Result Seen bytes.Error ←
  next ← bytes.append(seen.new, encodeUtf8(part))?
  Ok(⟨seen ∥ old: seen.new ∥ new: next ∥ total: seen.total + length(bytes.finish(next))⟩)",
    ),
    // Two continuations of one builder, and one of each of those.
    (
        "branches",
        "main(cap, parts, b, n) : Int × Seq String × Bytes × Int → Result (Bytes, Bytes, Bytes, Bytes) bytes.Error ←
  base ← tryFold((s, part) ↦ bytes.append(s, encodeUtf8(part)), bytes.builder(cap)?, parts)?
  left ← bytes.append(base, b)?
  right ← bytes.append(base, encodeUtf8(\"é\"))?
  last ← bytes.append(if n > 1 then left else right, b)?
  Ok((bytes.finish(base), bytes.finish(left), bytes.finish(right), bytes.finish(last)))",
    ),
    // A chunk that is a view of the builder it extends.
    (
        "itself",
        "main(cap, parts, b, n) : Int × Seq String × Bytes × Int → Result Bytes bytes.Error ←
  s ← bytes.append(bytes.builder(cap)?, b)?
  t ← tryFold(twice, s, parts)?
  Ok(bytes.finish(t))

twice(s, part) : bytes.Builder × String → Result bytes.Builder bytes.Error ←
  all ← bytes.finish(s)
  t ← bytes.append(s, slice(quotient(length(all), 2), length(all), all))?
  size ← length(all)
  bytes.append(t, encodeUtf8(f\"{part}{size}\"))",
    ),
    // The state survives a refused append, and a chunk ends with its turn.
    (
        "refused",
        "main(cap, parts, b, n) : Int × Seq String × Bytes × Int → Result (Bytes, Int) bytes.Error ←
  s ← bytes.builder(cap)?
  t ← fold(attempt, ⟨held: s ∥ lost: 0⟩, parts)
  u ← attempt(t, utf8Or(\"?\", decodeUtf8(b)))
  Ok((bytes.finish(u.held), u.lost))

type Held ← ⟨held: bytes.Builder ∥ lost: Int⟩

attempt(s, part) : Held × String → Held ←
  chunk ← f\"{part}{part}\"
  match bytes.append(s.held, encodeUtf8(chunk))
    Ok(next) → ⟨s ∥ held: next⟩
    Err(_) → ⟨s ∥ lost: s.lost + length(chunk)⟩",
    ),
    // Builders in variants, Option and a loop without a Result.
    (
        "places",
        "type Place ← Empty | One(bytes.Builder) | Two(Int, bytes.Builder)
main(cap, parts, b, n) : Int × Seq String × Bytes × Int → Result (Bytes, Bytes, Int) bytes.Error ←
  spare ← bytes.builder(9)?
  end ← fold((place, part) ↦ move(spare, place, part), Empty(), parts)
  many ← iterate(more, n, One(held(spare, cap, b)))
  chosen ← if n = 0 then None() else Some(held(spare, cap, b))
  extra ← match chosen
    Some(s) → length(bytes.finish(s))
    None() → -1
  Ok((read(end), read(many), extra))

held(spare, cap, b) : bytes.Builder × Int × Bytes → bytes.Builder ←
  match bytes.builder(cap)
    Ok(s) → added(s, b)
    Err(_) → added(spare, b)

added(s, b) : bytes.Builder × Bytes → bytes.Builder ← match bytes.append(s, b)
  Ok(t) → t
  Err(_) → s

move(spare, place, part) : bytes.Builder × Place × String → Place ← match place
  Empty() → One(held(spare, 50, encodeUtf8(part)))
  One(s) → Two(length(part), added(s, encodeUtf8(part)))
  Two(size, s) → if size = 0 then One(s) else One(added(s, encodeUtf8(f\"{size}{part}\")))

more(place) : Place → Place ← match place
  One(s) → One(added(s, bytes.finish(s)))
  other → other

read(place) : Place → Bytes ← match place
  Empty() → encodeUtf8(\"empty\")
  One(s) → bytes.finish(s)
  Two(_, s) → bytes.finish(s)",
    ),
];

/// Results from errors that a wider set renumbers. The lanes of an error that
/// did not happen stay zero, so equal values compare equal.
const WIDENED: &str = "type A ← First(Int)
type B ← Second(Int, String)
type C ← Third(Option Int)
type E ← ErrorSet (A, B, C)

low(n) : Int → Result Int B ← if n < 0 then Err(Second(n, \"low\")) else Ok(n)
high(n) : Int → Result Int A ← if n > 9 then Err(First(n)) else Ok(n)
odd(n) : Int → Result Int C ← if n = 7 then Err(Third(Some(n))) else Ok(n)
one(n) : Int → Result Int E ← if n = 5 then Err(First(0)) else low(n)
two(n) : Int → Result Int E ← if n = 5 then Err(First(0)) else high(n)
three(n) : Int → Result Int E ← if n = 5 then Err(First(0)) else odd(n)
wide(n) : Int → Option (Result Int E) ← if n = 4 then None() else Some(three(n))

main(n) : Int → Result (Int, Bool, Bool, Bool, Option (Result Int E)) E ←
  value ← one(n)?
  Ok((value, one(n) = two(n), two(n) = three(n), wide(n) = Some(one(n)), wide(n)))
";

const DISTINCT: &str = "use std.seq as seq
main(xs, words, runes) : Seq Int × Seq String × String → (Seq Int, Seq String, Int, Seq String, Bool) ←
  few ← distinct(words)
  size ← length(few)
  more ← seq.append(few, [\"é\", f\"{size}\"])
  (distinct(xs), few, length(distinct(toRunes(runes))), distinct(more), few = words)
";

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let long = "日本".repeat(40);
    let chunks: [&[&str]; 6] = [
        &[],
        &[""],
        &["a", "", "é🙂"],
        &["x", "y", "z", "xyz", "", "12345678"],
        &["日本語", &long, "\0"],
        &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"],
    ];
    let mut inputs = Vec::new();
    for (at, parts) in chunks.iter().enumerate() {
        let parts = serde_json::to_string(parts).unwrap();
        for (cap, n) in [(100_000, 3), (1000, 0), (12, 1), (3, 2), (0, 2), (-1, 1)] {
            let raw = [&b""[..], b"\xff\0\x80", "é".as_bytes()][(at + n) % 3];
            inputs.push(format!("[{cap},{parts},{raw:?},{n}]"));
        }
    }
    // Megabytes in chunks that differ in size by one byte.
    let huge = "é".repeat(300_000);
    inputs.push(format!(
        "[5000000,[{},{}],[1],1]",
        quoted(&huge),
        quoted(&huge[2..])
    ));
    let mut programs: Vec<_> = BUILDERS
        .iter()
        .map(|(name, body)| {
            let source = format!("{HEADER}{body}\n");
            (format!("builder-{name}"), source, inputs.clone())
        })
        .collect();
    let numbers = (-2..12).map(|n| n.to_string()).collect();
    programs.push(("widened-errors".into(), WIDENED.into(), numbers));
    let mut sequences = Vec::new();
    for (ints, words, runes) in [
        ("[]", "[]", ""),
        ("[1]", "[\"\"]", "a"),
        ("[3,1,3,2,1,3]", "[\"é\",\"\",\"é\",\"b\",\"\"]", "é🙂é"),
        (
            "[9223372036854775807,-9223372036854775808,0,0,9223372036854775807]",
            "[\"a\",\"b\",\"c\"]",
            "\0\0",
        ),
    ] {
        sequences.push(format!("[{ints},{words},{}]", quoted(runes)));
    }
    let many: Vec<_> = (0..3000_i64).map(|at| at * 7919 % 1000).collect();
    let words: Vec<_> = many.iter().map(|at| format!("w{at}")).collect();
    let words = serde_json::to_string(&words).unwrap();
    sequences.push(format!("[{many:?},{words},{}]", quoted(&long)));
    programs.push(("distinct".into(), DISTINCT.into(), sequences));
    let cases: Vec<_> = programs
        .iter()
        .map(|(name, source, inputs)| ((name.as_str(), source.as_str(), &inputs[..]), false))
        .collect();
    flat::compare(root, backend, tools, build, &cases);

    let appended = "use std.bytes as bytes
main(s) : String → Result Bytes bytes.Error ←
  start ← bytes.builder(9)?
  next ← bytes.append(start, encodeUtf8(s))?
  Ok(bytes.finish(next))
";
    // A builder that never grows needs no new helper.
    let unused = "use std.bytes as bytes
main(s) : String → Result Bytes bytes.Error ←
  start ← bytes.builder(length(s))?
  Ok(bytes.finish(start))
";
    let missing = "does not advertise byte builders";
    let programs = [
        ("appended", appended, "", missing),
        ("empty", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "bytes-extend", &programs);

    let appended = "main(s) : String → String ← f\"{s}!\"\n";
    // A text that starts with something else and has a number in it is formatted
    // into pieces first.
    let unused = "main(s) : String → String ← f\"!{length(s)}\"\n";
    let programs = [
        (
            "appended",
            appended,
            "",
            "does not advertise appending to a String",
        ),
        ("prefixed", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "text-extend", &programs);

    let grown = "use std.seq as seq\nmain(s) : Seq String → Seq String ← seq.append(s, [\"!\"])\n";
    let unused = "main(s) : Seq String → Int ← length(s)\n";
    let programs = [
        (
            "grown",
            grown,
            "",
            "does not advertise writing rows in place",
        ),
        ("measured", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "rows-grow", &programs);

    let made = "main(s) : Seq Rune → String ← fromRunes(s)\n";
    let unused = "main(s) : Seq Rune → Int ← length(s)\n";
    let programs = [
        ("made", made, "", "does not advertise text made of runes"),
        ("counted", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "from-runes", &programs);

    let joined = "use std.seq as seq\nmain(s) : Seq Bytes → Bytes ← seq.concat(s)\n";
    let unused = "main(s) : Seq Bytes → Int ← length(s)\n";
    let programs = [
        ("joined", joined, "", "does not advertise joined Bytes"),
        ("counted", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "bytes-join", &programs);

    let missing = "does not advertise conversions between Bytes and a sequence";
    let packed = "use std.bytes (fromSeq)\nmain(s) : Seq U8 → Bytes ← fromSeq(s)\n";
    let unpacked = "use std.bytes (toSeq)\nmain(s) : Bytes → Seq U8 ← toSeq(s)\n";
    let unused = "main(s) : Bytes → Int ← length(s)\n";
    let programs = [
        ("packed", packed, "", missing),
        ("unpacked", unpacked, "", missing),
        ("measured", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "bytes-pack", &programs);

    let shown = "main(n, s) : Int × String → String ← f\"{(n, s)}\"\n";
    let unused = "main(n, s) : Int × String → String ← f\"{n}{s}\"\n";
    let programs = [
        (
            "shown",
            shown,
            "",
            "does not advertise the text of structured values",
        ),
        ("written", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "value-text", &programs);

    let sorted = "main(m) : Map Int (Seq Int) → String ← serializeSorted(m)\n";
    let unused = "main(m) : Map Int Int → String ← serializeSorted(m)\n";
    let missing = "does not advertise serializeSorted of composite keys and nested values";
    let programs = [("sorted", sorted, "", missing), ("small", unused, "", "")];
    bytes::older_package(root, backend, tools, "sorted-values", &programs);

    let uses = "use std.table as table\nmain(a) : Seq (Int, Int) → ";
    let joined = format!(
        "{uses}Int ← table.withRows(a, l ↦ table.innerJoin(l, l, m ↦ length(table.values(m))))\n"
    );
    let unused = format!("{uses}Int ← table.withRows(a, l ↦ length(table.values(l)))\n");
    let programs = [
        (
            "joined",
            joined.as_str(),
            "",
            "does not advertise joins of rows by key",
        ),
        ("scoped", unused.as_str(), "", ""),
    ];
    bytes::older_package(root, backend, tools, "rows-match", &programs);

    // Boxes at the entry, and only inside the program.
    let list = "pub type L ← End | Cons(Int, L)\n";
    let result = format!("{list}main(n) : Int → L ← Cons(n, End())\n");
    let inside = format!(
        "{list}main(n) : Int → Int ←\n  match Cons(n, End())\n    Cons(v, _) → v\n    End() → 0\n"
    );
    let below = "pub type J ← Null | Arr(Seq J)\nmain(n) : Int → J ← Arr([Null()])\n";
    let unused =
        "pub type J ← Null | Arr(Seq (Seq String))\nmain(n) : Int → J ← Arr([[], [f\"{n}\"]])\n";
    let refused = "does not advertise recursive types";
    let programs = [
        ("boxed", result.as_str(), "", refused),
        ("boxed-inside", inside.as_str(), "", refused),
        ("below-a-seq", below, "", refused),
        ("nested", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "rows-boxed", &programs);

    // A recursive error in an error set, and one on its own.
    let errors = "pub type E ← Bad(Int) | In(E)\npub type F ← Other(Int)\nf(n) : Int → Result Int E ← Err(In(Bad(n)))\ng(n) : Int → Result Int F ← Ok(n)\n";
    let set = format!("{errors}main(n) : Int → Result Int (ErrorSet (E, F)) ← Ok(g(n)? + f(n)?)\n");
    let alone = format!("{errors}main(n) : Int → Result Int E ← f(n)\n");
    let refused = "does not advertise recursive errors in error sets";
    let programs = [
        ("member", set.as_str(), "", refused),
        ("no-member", alone.as_str(), "", ""),
    ];
    bytes::older_package(root, backend, tools, "boxed-members", &programs);

    let list = "pub type L ← End | Cons(Int, L)\nmain(n) : Int → ";
    let equal = format!("{list}Bool ← Cons(n, End()) = End()\n");
    let key = format!("{list}Int ← length(setFromItems([Cons(n, End())]))\n");
    let unused = format!("{list}L ← Cons(n, End())\n");
    let refused = "does not advertise comparisons of recursive values";
    let programs = [
        ("deep-equal", equal.as_str(), "", refused),
        ("deep-key", key.as_str(), "", refused),
        ("deep-unused", unused.as_str(), "", ""),
    ];
    bytes::older_package(root, backend, tools, "rows-deep", &programs);

    let called = "f(a) : Vec Int n → Vec Int n ← a + 1\nmain(a, s) : Vec Int _ × String → (Vec Int _, String) ← ";
    let [used, unused] = ["(f(a), s)\n", "(a, s)\n"].map(|body| format!("{called}{body}"));
    let refused = "does not advertise calls of numeric array helpers";
    let programs = [
        ("helper", used.as_str(), "", refused),
        ("no-helper", unused.as_str(), "", ""),
    ];
    bytes::older_package(root, backend, tools, "element-counts", &programs);

    let floats = "f(a) : Vec F64 n → Vec F64 n ← a + 1\nmain(a, s) : Vec F64 _ × String → (Vec F64 _, String) ← (f(a), s)\n";
    let product = "f(a) : Matrix Int n n → Matrix Int n n ← a @ a\nmain(a, s) : Matrix Int _ _ × String → (Matrix Int _ _, String) ← (f(a), s)\n";
    let refused = "does not advertise floats and matrix products in array helpers";
    let programs = [
        ("floats", floats, "", refused),
        ("product", product, "", refused),
        ("whole", used.as_str(), "", ""),
    ];
    bytes::older_package(root, backend, tools, "array-cells", &programs);

    let uses = "use std.schema\npub type Row ← ⟨x: Int⟩\n  codec 1\nmain(s) : String → ";
    let bodies = [
        "Result Row String ← schema.ingest(Row(), s)\n",
        "Result String String ← schema.print(Row(), ⟨x: length(s)⟩)\n",
        // Layouts are compared while the program is compiled.
        "(Bool, String) ← (schema.compare(Row(), Row()).sameLayout, s)\n",
    ]
    .map(|body| format!("{uses}{body}"));
    let refused = "does not advertise the codecs of std.schema";
    let programs = [
        ("read", bodies[0].as_str(), "", refused),
        ("printed", bodies[1].as_str(), "", refused),
        ("compared", bodies[2].as_str(), "", ""),
    ];
    bytes::older_package(root, backend, tools, "schema-codecs", &programs);

    let missing = "does not advertise tables with other keys than Int, Rune or String";
    let joined = "use std.table as table\nmain(a) : Seq ((Bool, Int), Int) → Int ← \
                  table.withRows(a, l ↦ table.innerJoin(l, l, m ↦ length(table.values(m))))\n";
    let programs = [
        (
            "found",
            "main(a, b) : Int × Int → Bool ← containsKey((a, b), setFromItems([(b, a)]))\n",
            "",
            missing,
        ),
        (
            "grouped",
            "use std.collections (multimapFromEntries)\nmain(a) : Seq ((Int, Int), Int) → Int ← length(multimapFromEntries(a))\n",
            "",
            missing,
        ),
        ("joined", joined, "", missing),
        (
            "argument",
            "main(a) : Map (Int, Int) Int → Int ← length(a)\n",
            "",
            missing,
        ),
        (
            "plain",
            "use std.collections (multimapFromEntries)\nmain(a) : Seq (Int, Int) → Int ← length(mapFromEntries(a)) + length(multimapFromEntries(a))\n",
            "",
            "",
        ),
    ];
    bytes::older_package(root, backend, tools, "composite-keys", &programs);

    let uses = "use std.time as time\nmain(n, zone) : Int × String → ";
    let bodies = [
        "String ← time.formatTimestamp(time.fromUnixNanoseconds(n), zone, \"fixed-offset-v1\")\n",
        "(Timestamp, String) ← (time.fromUnixNanoseconds(n), zone)\n",
    ]
    .map(|body| format!("{uses}{body}"));
    let refused = "does not advertise the text of a Timestamp";
    let programs = [
        ("formatted", bodies[0].as_str(), "native-effects", refused),
        ("returned", bodies[1].as_str(), "native-effects", ""),
    ];
    bytes::older_package(root, backend, tools, "timestamp-text", &programs);
}

/// Appends extend their owner in place: a million of them fit in a time that
/// no quadratic copy would.
pub fn verify_growth(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let source = root.join("builder-growth.tes");
    let binary = root.join(format!("{backend}-builder-growth"));
    let body = "main(n) : Int → Result Int bytes.Error ←
  s ← iterate(push, n, bytes.builder(n × 64))?
  Ok(length(bytes.finish(s)))

push(s) : Result bytes.Builder bytes.Error → Result bytes.Builder bytes.Error ←
  held ← s?
  bytes.append(held, encodeUtf8(\"0123456789012345678901234567890123456789012345678901234567890123\"))
";
    fs::write(&source, format!("{HEADER}{body}")).unwrap();
    success(&build(backend, &source, &binary, tools).output().unwrap());
    // 64 MB held: twice that while the last growth moves it, and no more.
    let mut limited = Command::new("/bin/sh");
    limited
        .args(["-c", "ulimit -v 262144 && exec \"$0\""])
        .arg(&binary);
    let output = super::call(&mut limited, tools, "1000000");
    success(&output);
    assert_eq!(output.stdout, "⟨result: Ok(64000000)⟩\n".as_bytes());
    let reference = super::call(Command::new(TESSERA).arg("run").arg(&source), tools, "1000");
    assert_eq!(reference.stdout, "⟨result: Ok(64000)⟩\n".as_bytes());
}
