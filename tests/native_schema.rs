//! The codecs of `std.schema` in packaged native programs (bn-8fa9d).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};
use serde_json::json;

const ROW: &str = "use std.schema
use std.task as task
use std.seq (append)
pub type Row ← ⟨x: Int ∥ y: (F64, Bool) ∥ s: String⟩
  codec 1
";

/// Compare with `run`, and count the runs that succeed.
fn succeeds(packaged: &Packaged, program: &Program<'_>, inputs: &[String]) -> usize {
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(program, &cases);
    runs.iter().filter(|run| run.status.success()).count()
}

/// Small deterministic draws; every case is replayable from its number.
struct Draws(u64);

impl Draws {
    fn below(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % below
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

enum Layout {
    Leaf(&'static str),
    Tuple(Vec<Layout>),
    Record(Vec<(&'static str, Layout)>),
}

impl Layout {
    fn draw(draws: &mut Draws, depth: usize) -> Self {
        match draws.below(if depth > 2 { 6 } else { 8 }) {
            6 => {
                let items = 0..2 + draws.below(2);
                Self::Tuple(items.map(|_| Self::draw(draws, depth + 1)).collect())
            }
            7 => Self::record(draws, 3, depth + 1),
            leaf => Self::Leaf(["Int", "I64", "F64", "Bool", "String", "Unit"][leaf]),
        }
    }

    fn record(draws: &mut Draws, most: usize, depth: usize) -> Self {
        let mut names = vec!["a", "b", "x1", "note", "αβ", "last"];
        let fields = 0..1 + draws.below(most);
        Self::Record(
            fields
                .map(|_| {
                    let name = names.swap_remove(draws.below(names.len()));
                    (name, Self::draw(draws, depth))
                })
                .collect(),
        )
    }

    fn spelling(&self) -> String {
        let all = |items: Vec<String>, between: &str| items.join(between);
        match self {
            Self::Leaf(name) => (*name).into(),
            Self::Tuple(items) => {
                let items = items.iter().map(Self::spelling).collect();
                format!("({})", all(items, ", "))
            }
            Self::Record(fields) => {
                let fields = fields.iter().map(|(n, f)| format!("{n}: {}", f.spelling()));
                format!("⟨{}⟩", all(fields.collect(), " ∥ "))
            }
        }
    }

    /// A document of this layout, unless a value is replaced by another one.
    fn document(&self, draws: &mut Draws, wire: bool, wrong: bool) -> String {
        if wrong && draws.below(4) == 0 {
            return draws
                .pick(&[
                    "null",
                    "true",
                    "1.5",
                    "9223372036854775808",
                    "\"x\"",
                    "[]",
                    "{}",
                    "[1,2,3,4]",
                    "1e999",
                    "01",
                    "\"\\ud800\"",
                    "{\"a\":1,\"a\":2}",
                ])
                .into();
        }
        let mut next = |layout: &Self| layout.document(draws, wire, wrong);
        match self {
            Self::Tuple(items) => {
                let items: Vec<_> = items.iter().map(next).collect();
                format!("[{}]", items.join(","))
            }
            Self::Record(fields) => {
                let mut fields: Vec<_> = fields
                    .iter()
                    .map(|(name, field)| match wire {
                        true => format!("[\"{name}\",{}]", next(field)),
                        false => format!("\"{name}\": {}", next(field)),
                    })
                    .collect();
                if wire {
                    return format!("[{}]", fields.join(","));
                }
                // The order of names does not matter in an object.
                fields.reverse();
                format!("{{{}}}", fields.join(", "))
            }
            Self::Leaf("Int" | "I64") => draws
                .pick(&["0", "-7", "9223372036854775807", "-9223372036854775808"])
                .into(),
            Self::Leaf("F64") => draws
                .pick(&[
                    "0",
                    "-0",
                    "1.5",
                    "1e308",
                    "5e-324",
                    "18446744073709551615",
                    "9007199254740993",
                ])
                .into(),
            Self::Leaf("Bool") => draws.pick(&["true", "false"]).into(),
            Self::Leaf("String") => draws
                .pick(&[
                    "\"\"",
                    "\"é\\n\"",
                    "\"q\\\"\\\\\"",
                    "\"\\ud83c\\udf89 z\"",
                    "\"\\u0000\\u001f\"",
                    "\"a text that is long enough for the heap\"",
                ])
                .into(),
            Self::Leaf(_) => "null".into(),
        }
    }
}

/// Every codec, on layouts and documents that are drawn, half of them damaged.
#[test]
fn drawn_layouts_and_documents_match() {
    let packaged = Packaged::new();
    each(&[1, 2, 3, 4, 5, 6, 7, 8], |&seed| {
        let mut draws = Draws(seed);
        let layout = Layout::record(&mut draws, 6, 0);
        let version = draws.pick(&[1, 7, 4294967295u64]);
        let source = format!(
            "use std.schema
pub type R ← {}
  codec {version}
through(text) : String → Result String String ←
  value ← schema.ingest(R(), text)?
  schema.print(R(), value)
main(logical, wire) : String × String → (Result R String, Result R String, Result String String, Result Int String) ←
  (schema.ingest(R(), logical), schema.parse(R(), wire), through(logical), schema.wireVersion(wire))
",
            layout.spelling()
        );
        let inputs: Vec<_> = (0..24)
            .map(|case| {
                let mut logical = layout.document(&mut draws, false, case % 4 == 1);
                let mut wire = layout.document(&mut draws, true, case % 4 == 2);
                wire = format!("[{version},{wire}]");
                if case % 4 == 3 {
                    let cut = |text: &str, at| text.chars().take(at).collect::<String>();
                    logical = cut(&logical, draws.below(logical.chars().count()));
                    wire = match draws.below(6) {
                        0 => wire.replacen(&format!("[{version},"), "[3,", 1),
                        1 => "[0,[]]".into(),
                        2 => "[4294967296,[]]".into(),
                        3 => "[1,{}]".into(),
                        4 => format!("{wire} null"),
                        _ => cut(&wire, draws.below(wire.chars().count())),
                    };
                }
                json!([logical, wire]).to_string()
            })
            .collect();
        let name = format!("drawn{seed}");
        let mut program = packaged.program(&name, &source);
        // `std_schema.rs` compares stock builds.
        program.stock = false;
        assert_eq!(succeeds(&packaged, &program, &inputs), inputs.len());
    });
}

/// `(name, source, inputs)`. Every run succeeds, also with a refused document.
type Case = (&'static str, &'static str, Vec<serde_json::Value>);

fn accepted(cases: &[Case], flags: &'static [&'static str]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let mut program = packaged.program(name, &format!("{ROW}{source}"));
        program.stock = false;
        program.flags = flags;
        let inputs: Vec<_> = inputs.iter().map(|input| input.to_string()).collect();
        let count = succeeds(&packaged, &program, &inputs);
        assert_eq!(count, inputs.len(), "{name}");
    });
}

fn row(x: i64, s: &str) -> String {
    json!({"x": x, "y": [1.5, true], "s": s}).to_string()
}

#[test]
fn revisions_layouts_and_empty_rows_match() {
    let documents = [
        "{".into(),
        row(3, "é"),
        r#"[1,[["x",1],["y",[1,false]],["s","t"]]]"#.into(),
    ];
    accepted(
        &[
            (
                "revision",
                "main(n, s) : Int × String → (Result Row String, Result Row String, Result String String) ←
  (schema.ingest((n, Row().1), s), schema.parse((n, Row().1), s), schema.print((n, Row().1), ⟨x: n ∥ y: (2.0, true) ∥ s: s⟩))
",
                [0, 1, -1, 4294967295, 4294967296i64]
                    .iter()
                    .flat_map(|n| documents.iter().map(move |s| json!([n, s])))
                    .collect(),
            ),
            (
                "same",
                "pub type Sized ← ⟨x: I64 ∥ y: (F64, Bool) ∥ s: String⟩
  codec 1
pub type Moved ← ⟨y: (F64, Bool) ∥ x: Int ∥ s: String⟩
  codec 1
pub type Nested ← ⟨x: Int ∥ y: (F64, Int) ∥ s: String⟩
  codec 1
pub type Shorter ← ⟨x: Int ∥ y: (F64, Bool)⟩
  codec 1
main(n) : Int → Seq Bool ← [schema.compare(Row(), Sized()).sameLayout, schema.compare(Row(), Moved()).sameLayout, schema.compare(Row(), Nested()).sameLayout, schema.compare(Shorter(), Row()).sameLayout, schema.compare((n, Row().1), Row()).directlyReadable]
",
                vec![json!([1]), json!([2])],
            ),
            (
                "empty",
                "pub type Units ← ⟨a: Unit ∥ b: (Unit, Unit)⟩
  codec 1
main(s) : String → (Result ⟨⟩ String, Result String String, Result Units String, Result String String) ←
  (schema.ingest((1, ⟨⟩), s), schema.print((1, ⟨⟩), ⟨⟩), schema.ingest(Units(), s), schema.print(Units(), ⟨a: () ∥ b: ((), ())⟩))
",
                vec![json!(["{}"]), json!(["[]"]), json!([r#"{"a":null,"b":[null,null]}"#])],
            ),
            (
                "bounds",
                "main(s, x) : String × F64 → (Result Int String, Result String String) ←
  (size(s), schema.print((1, ⟨a: 0.5⟩), ⟨a: x⟩))
size(s) : String → Result Int String ←
  row ← schema.ingest((1, ⟨x: 0 ∥ y: \"\"⟩), s)?
  Ok(quotient(row.x, 2) + length(row.y))
",
                vec![
                    json!([r#"{"x":5,"y":"abc"}"#, 1]),
                    json!([r#"{"x":9223372036854775807,"y":"a"}"#, 1e10]),
                    json!([r#"{"x":true,"y":"a"}"#, -1e10]),
                ],
            ),
        ],
        &[],
    );
}

/// Rows stay valid after the text that they came from is gone, in a loop, in a
/// repeated helper, and when an earlier row is kept.
#[test]
fn rows_outlive_their_documents() {
    let many = |n: i64| (0..n).map(|i| row(i, &format!("row {i} of a loop on the heap")));
    let texts = |n| json!([many(n).collect::<Vec<_>>()]);
    accepted(
        &[
            (
                "loops",
                "keep(state, text) : (Int, Seq Row) × String → Result (Int, Seq Row) String ←
  row ← schema.ingest(Row(), f\"{text} \")?
  Ok((state.0 + row.x, append(state.1, [row])))
nothing() : () → Seq Row ← []
main(texts) : Seq String → (Result (Int, Seq Row) String, Seq (Result String String)) ←
  (tryFold(keep, (0, nothing()), texts), map(t ↦ again(t), texts))
again(text) : String → Result String String ←
  row ← schema.ingest(Row(), text)?
  schema.print(Row(), ⟨row ∥ s: f\"{row.s}!\"⟩)
",
                vec![
                    texts(0),
                    texts(1),
                    texts(40),
                    json!([[row(1, "a"), "{", row(2, "b")]]),
                ],
            ),
            (
                "shared",
                "twice(a, b) : String × String → (Result Row String, Result Row String, Result String String) ←
  (schema.ingest(Row(), a), schema.ingest(Row(), b), printed(schema.ingest(Row(), a)))
printed(row) : Result Row String → Result String String ←
  match row
    Ok(row) → schema.print(Row(), row)
    Err(error) → Err(f\"no row: {error}\")
main(a, b) : String × String → (Bool, (Result Row String, Result Row String, Result String String), Result Bool String) ←
  (twice(a, b) = twice(b, a), twice(b, a), law(b))
law(text) : String → Result Bool String ←
  row ← schema.ingest(Row(), text)?
  schema.roundTrip(Row(), row)
",
                vec![
                    json!([row(1, "a"), row(1, "a")]),
                    json!([row(1, "a"), row(2, "a")]),
                    json!(["{", "{"]),
                    json!([row(1, "a"), "{"]),
                ],
            ),
        ],
        &[],
    );
}

/// Tasks run on small stacks of their own, take turns between codecs, and pass
/// rows to each other.
#[test]
fn codecs_in_tasks_match() {
    let packaged = Packaged::new();
    let source = format!(
        "{ROW}
through(text, unit) : String × Unit → Result (Row, String) String ←
  row ← schema.ingest(Row(), text)?
  _ ← task.yield()
  wire ← schema.print(Row(), row)?
  _ ← task.yield()
  Ok((schema.parse(Row(), wire)?, wire))
send(sender, text, unit) ← task.send(sender, schema.ingest(Row(), text))
handoff(text, unit) ←
  fifo ← task.channel(1, schema.ingest(Row(), text))
  _ ← task.spawn(send(fifo.sender, text), [])
  match task.receive(fifo.receiver)
    Some(value) → value
    None → Err(\"closed\")
late(text, n, unit) ←
  row ← schema.ingest(Row(), text)
  _ ← task.yield()
  (row, quotient(1, n))
main(a, b, n, texts) : String × String × Int × Seq String → ((Result (Row, String) String, Result (Row, String) String), Result Row String, Seq (Result (Row, String) String), ((Result Row String, Int), (Result Row String, Int))) ←
  (task.both(through(a), through(b), []), task.scope(handoff(a)), task.mapConcurrent(3, t ↦ through(t, ()), texts, []), task.both(late(a, n), late(b, 1), []))
"
    );
    let mut program = packaged.program("tasks", &source);
    program.stock = false;
    program.flags = &["--native-tasks"];
    let deep = |n| format!("{{\"x\":{}{}}}", "[".repeat(n), "]".repeat(n));
    let texts: Vec<_> = (0..9).map(|i| row(i, &format!("text {i}"))).collect();
    let inputs = [
        json!([row(1, "é"), row(2, "b"), 1, texts]),
        // The deepest document, and one that is too deep.
        json!([deep(126), deep(127), 1, ["{", row(1, "a")]]),
        // The other task still holds its row.
        json!([row(1, "a"), row(2, "b"), 0, []]),
    ]
    .map(|input| input.to_string());
    assert_eq!(succeeds(&packaged, &program, &inputs), 2);
}

#[test]
fn limits_of_documents_match() {
    const MIB8: usize = 8 << 20;
    let text = |n: usize| json!({"s": "a".repeat(n)}).to_string();
    let printed = |n: usize| "b".repeat(n);
    let list = |n: usize| format!("{{\"s\":[{}]}}", vec!["1"; n].join(","));
    // `{"s":""}` and `[1,[["s",""]]]` are 8 and 14 bytes.
    let inputs = [
        json!([text(MIB8 - 8), printed(MIB8 - 14)]),
        json!([text(MIB8 - 7), printed(MIB8 - 13)]),
        // A quote takes two bytes.
        json!([list(65_534), "\"".repeat(MIB8 / 2 - 7)]),
        json!([list(65_535), "\"".repeat(MIB8 / 2 - 6)]),
    ];
    let packaged = Packaged::new();
    let source = "use std.schema
pub type S ← ⟨s: String⟩
  codec 1
main(s, t) : String × String → (Result Int String, Result Int String) ← (size(schema.ingest(S(), s)), wire(t))
size(row) : Result S String → Result Int String ←
  found ← row?
  Ok(length(found.s))
wire(s) : String → Result Int String ←
  text ← schema.print(S(), ⟨s: s⟩)?
  Ok(length(text))
";
    let mut program = packaged.program("limits", source);
    program.stock = false;
    let cases: Vec<_> = inputs.iter().map(|input| input.to_string()).collect();
    let cases: Vec<_> = cases.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&program, &cases);
    let shown: Vec<_> = runs.iter().map(|run| packaged::text(&run.stdout)).collect();
    // Both limits lie between neighbours.
    assert!(shown[0].contains("(Ok(8388600), Ok(8388608))"), "{shown:?}");
    assert_eq!(shown[1].matches("Err(").count(), 2, "{shown:?}");
    assert!(shown[2].contains("Ok(8388608)"), "{shown:?}");
    assert!(!shown[3].contains("Ok("), "{shown:?}");
    assert_ne!(shown[2].split_once(','), shown[3].split_once(','));
}

/// A Result of the row and its error has two words more than the row, and a
/// value has at most 256.
#[test]
fn wide_rows_are_refused_by_name() {
    let packaged = Packaged::new();
    let source = |fields: usize| {
        let row: Vec<_> = (0..fields).map(|i| format!("f{i}: Int")).collect();
        format!(
            "use std.schema
pub type Wide ← ⟨{}⟩
  codec 1
main(s) : String → Result Int String ←
  row ← schema.ingest(Wide(), s)?
  Ok(row.f0 + row.f{})
",
            row.join(" ∥ "),
            fields - 1
        )
    };
    let document = |fields: usize| {
        let fields: serde_json::Map<_, _> =
            (0..fields).map(|i| (format!("f{i}"), json!(i))).collect();
        json!([json!(fields).to_string()]).to_string()
    };
    let mut widest = packaged.program("widest", &source(254));
    widest.stock = false;
    let inputs = [document(254), document(253)];
    assert_eq!(succeeds(&packaged, &widest, &inputs), 1);
    let wider = packaged.program("wider", &source(255));
    let expected = ("schemaIngest", "aggregate layout exceeds 256 SSA values");
    packaged.refuses(&wider, ("", &document(255)), expected);
}
