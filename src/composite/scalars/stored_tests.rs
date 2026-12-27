use super::*;
use crate::ExecutionFailure;
use crate::modules::{
    EffectBindings, EffectGrants, Project, Timestamp, VirtualClock, VirtualProvider,
};
use serde_json::{Value, json};
use std::{fs, iter, panic, path::Path};

fn linked(source: &str) -> Linked {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.tes");
    fs::write(&path, source).unwrap();
    let linked = Project::load(&path).and_then(|project| project.link());
    linked.unwrap_or_else(|why| panic!("{why}\n{source}"))
}

/// The plan as `tessera run` has it, and the bytes of it.
fn both(linked: &Linked) -> Result<(Plan, Vec<u8>), String> {
    let bytes = linked.second_run_plan()?;
    Ok((linked.own_plan(), bytes))
}

impl Linked {
    fn own_plan(&self) -> Plan {
        if self.needs_provider() {
            return self.scalar_plan().unwrap().into_scalar();
        }
        let program = self.program_with_origins();
        (program
            .ok()
            .and_then(crate::composite::Program::into_scalar_plan))
        .unwrap()
    }
}

/// Small numbers, always the same ones.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        let next = self.0.wrapping_mul(6364136223846793005);
        self.0 = next.wrapping_add(1442695040888963407);
        (self.0 >> 33) % below
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len() as u64) as usize].clone()
    }

    /// An input of a type, if this knows any. Only a number inside something else can
    /// be large, because a program may count up to its argument.
    fn value(&mut self, kind: &Kind, depth: usize) -> Option<Value> {
        let count = self.roll(if depth > 2 { 2 } else { 5 });
        let list = |dice: &mut Self, item: &Kind, count: u64| {
            let items = (0..count).map(|_| dice.value(item, depth + 1));
            items.collect::<Option<Vec<_>>>().map(Value::Array)
        };
        Some(match kind {
            Kind::Int(None) | Kind::I64 if depth > 0 && self.roll(4) == 0 => {
                json!(self.pick(&[i64::MAX, i64::MIN, 1 << 40, -(1 << 62)]))
            }
            Kind::Int(None) | Kind::I64 => json!(self.roll(24) as i64 - 6),
            Kind::Int(Some((low, _))) => json!(low),
            Kind::U8 => json!(self.roll(256)),
            Kind::Real | Kind::F32 => json!(self.pick(&[0.0, 1.5, -2.25, 1e6, 0.1])),
            Kind::Bool => json!(self.roll(2) == 1),
            Kind::Unit => json!(null),
            Kind::Rune => json!(self.pick(&["a", "é", " ", "7", "Σ"])),
            Kind::String => json!(self.pick(&[
                "",
                "a b a",
                "Straße, 12\nx=3",
                "9223372036854775807",
                "{\"a\":1}",
                "1,2,3",
            ])),
            Kind::Bytes => json!((0..count).map(|_| self.roll(256)).collect::<Vec<_>>()),
            Kind::Seq(item) => list(self, item, count)?,
            Kind::Dense(item, shape) if shape.len() == 1 => {
                list(self, item, shape[0].map_or(count, |length| length as u64))?
            }
            Kind::Tuple(items) => {
                let items = items.iter().map(|item| self.value(item, depth + 1));
                Value::Array(items.collect::<Option<_>>()?)
            }
            Kind::Record(fields) => {
                let fields = (fields.iter())
                    .map(|(name, kind)| Some((name.clone(), self.value(kind, depth + 1)?)));
                Value::Object(fields.collect::<Option<_>>()?)
            }
            Kind::Option(_) if self.roll(3) == 0 => json!(null),
            Kind::Option(item) => self.value(item, depth + 1)?,
            Kind::Map(key, item) if **key == Kind::String => {
                let entries =
                    (0..count).map(|i| Some((format!("k{i}"), self.value(item, depth + 1)?)));
                Value::Object(entries.collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }
}

/// The result or the failure, and what the program printed.
fn run(plan: &Plan, input: &str, effects: bool) -> (Result<String, ExecutionFailure>, String) {
    if !effects {
        let result = plan.run_ordered(input, false, None, false, true);
        return (result.map(|(output, _)| output), String::new());
    }
    let clock = VirtualClock::new(Timestamp::from_unix_nanos(0));
    let mut world = VirtualProvider::default()
        .with_clock(clock)
        .with_stdin("9223372036854775807\n1 2\n")
        .with_args(vec!["program".into(), "a b a".into()])
        .with_env("HOME", "/h")
        .with_file("a b a", "one two\n4,5\n");
    let grants = EffectGrants::default()
        .stdin()
        .stdout()
        .stderr()
        .args()
        .env("HOME")
        .monotonic_clock()
        .wall_clock()
        .timer()
        .read("a b a")
        .write("a b a");
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    let result = plan.run_ordered(input, false, Some(&mut bindings), false, true);
    let printed = format!("{}\n--\n{}", world.stdout(), world.stderr());
    (result.map(|(output, _)| output), printed)
}

/// Results and failures, from random inputs.
fn compare(name: &str, linked: &Linked, rounds: usize) -> [usize; 2] {
    let (own, bytes) = both(linked).unwrap();
    let read = read(&bytes).unwrap_or_else(|_| panic!("{name}: damaged"));
    let (a, b) = (own.describe(), read.describe());
    let differs = a.lines().zip(b.lines()).find(|(a, b)| a != b);
    assert_eq!(differs, None, "{name}");
    // The program has these beside its code.
    let more: Vec<_> = a.lines().skip(b.lines().count()).collect();
    assert_eq!(more, own.lints(), "{name}");
    assert_eq!(own.library_symbols(), read.library_symbols(), "{name}");
    assert_eq!(write(&read, linked).as_ref(), Ok(&bytes), "{name}");
    let effects = linked.needs_provider();
    let mut dice = Dice(20261227);
    let mut seen = [0; 2];
    for _ in 0..rounds {
        let args = own.inputs.iter().map(|kind| dice.value(kind, 0));
        let Some(args) = args.collect::<Option<Vec<_>>>() else {
            break;
        };
        let input = Value::Array(args).to_string();
        let (a, printed) = run(&own, &input, effects);
        // The plan of the compiler has places in the linked text.
        let a = a.map_err(|failure| linked.execution_failure(failure));
        let (b, prints) = run(&read, &input, effects);
        assert_eq!(a, b, "{name} {input}");
        assert_eq!(printed, prints, "{name} {input}");
        seen[usize::from(a.is_err())] += 1;
    }
    seen
}

/// Programs with functions, tasks, streams, tables, records, formats and effects.
#[test]
fn stored_programs_run_as_their_own_plan() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seen = [0; 2];
    let mut programs = 0;
    for group in ["effects", "numbers", "structures", "text"] {
        let folder = root.join("tests/user-programs").join(group);
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "tes") {
                continue;
            }
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let linked = Project::load(&path).unwrap().link().unwrap();
            if linked.second_run_plan().is_err() {
                continue;
            }
            // Its loop has no end for some numbers.
            let rounds = if name == "orbit" { 0 } else { 6 };
            let found = compare(&name, &linked, rounds);
            seen = [seen[0] + found[0], seen[1] + found[1]];
            programs += 1;
        }
    }
    assert!(
        programs > 35 && seen[0] > 60 && seen[1] > 20,
        "{programs} {seen:?}"
    );
}

/// What the user programs do not have.
#[test]
fn every_kind_of_step_is_stored() {
    for source in [
        "use std.table as table\nmain(xs: Seq (Int, String), ys: Seq (Int, Int)) → Seq (Int, String, Int) ←\n  table.withRows(xs, a ↦ table.withRows(ys, b ↦ table.innerJoin(a, b, m ↦ map(r ↦ (r.0, r.1, r.2), table.values(m)))))\n",
        "use std.math (max)\ntype Tree ← Leaf | Node(Tree, Int, Tree)\ninsert(t: Tree, x: Int) → Tree ← match t\n    Leaf → Node(Leaf(), x, Leaf())\n    Node(l, y, r) → if x < y then Node(insert(l, x), y, r) else Node(l, y, insert(r, x))\ndepth(t: Tree) → Int ← match t\n    Leaf → 0\n    Node(l, x, r) → quotient(x, x) + max(depth(l), depth(r))\nmain(xs: Seq Int) → Int ← depth(fold((t, x) ↦ insert(t, x), Leaf(), xs))\n",
        "main(xs: Vec Int n, ys: Vec Int n, r: Rune) → (Int, Seq Int) ← (sum(xs × ys × ys), if r = 'a' then [1] else [])\n",
        "main(s: String, r: Rune, xs: Seq Int) → Int ← match (s, r)\n    (\"\", _) → 0\n    (\"a b a\" | \"b\", _) → 1\n    (_, 'a') → length(xs)\n    _ → sum(xs) + 9223372036854775807\n",
        "use std.math (sin, power)\nmain(x: F64, y: F32) → (F64, F32, String) ← (sin(x) + power(x, 2.0), y × 0.1, f\"{x} {y}\")\n",
        "main(n) : Int → Int\n  spec\n    requires n < 8\n    ensures result ≥ 0\n  ← product(1..=n) - 1\n",
        "main(xs: Seq U8, i: Int) → U8 ← xs[i] + 200\n",
    ] {
        let linked = linked(source);
        let [results, failures] = compare(source, &linked, 30);
        assert!(results > 0, "{source} {results} {failures}");
    }
}

#[test]
fn a_program_without_a_second_run_says_what_it_has() {
    for (source, why) in [
        (
            "main(xs: Vec Int n) → Int ← sum(xs × xs)\n",
            "arrays of numbers alone, or a pipeline of them",
        ),
        (
            "double(xs: Vec F64 n) → Vec F64 n ← xs + xs\nmain(xs: Vec F64 n, s: String) → (Vec F64 n, String) ← (double(xs), s)\n",
            "a helper that the evaluator for arrays runs",
        ),
    ] {
        assert_eq!(linked(source).second_run_plan(), Err(why.into()));
    }
}

/// The compiler and the reader compute much of this one before it runs.
const CONSTANTS: &str = "main(n: Int) → (Int, Bool, Bool) ←\n  a ← 3 × 4 - 2\n  b ← a < 11 and not (a = 7)\n  (if b then -a + n else n, b or n > 2, 1 < a < 5 < n)\n";

const SMALL: &str = "type Row ← ⟨name: String ∥ n: Int⟩\nmain(rows: Seq Row) → Int ← fold((s, r) ↦ if r.name = \"x\" then s + r.n else s × 2, 1, rows)\n";

#[test]
fn a_damaged_plan_is_refused() {
    let (_, bytes) = both(&linked(SMALL)).unwrap();
    assert!(read(&bytes).is_ok());
    for at in 0..bytes.len() {
        assert_eq!(read(&bytes[..at]).err(), Some(Damaged));
        for change in [1, 0x80, 0xff] {
            let mut other = bytes.clone();
            other[at] ^= change;
            assert_eq!(read(&other).err(), Some(Damaged), "{at} {change}");
        }
    }
    assert!(read(&[&bytes[..], &[0]].concat()).is_err());
}

/// Behind the checksum, where a mistake of the writer would show. The reader has to
/// end, without a panic, and what it accepts names only slots that exist.
#[test]
fn the_reader_checks_what_the_checksum_does_not() {
    for source in [SMALL, CONSTANTS] {
        change_every_byte(source);
    }
}

fn change_every_byte(source: &str) {
    let linked = linked(source);
    let (_, bytes) = both(&linked).unwrap();
    let body = &bytes[head().len() + CHECKSUM..];
    let mut dice = Dice(7);
    let (mut tries, mut refused) = (0, 0);
    let mut check = |other: &[u8]| {
        tries += 1;
        let read = match panic::catch_unwind(|| read_body(other)) {
            Ok(Ok(read)) => read,
            Ok(Err(Damaged)) => return refused += 1,
            Err(_) => panic!("{other:?}"),
        };
        let functions = read.functions.iter().map(|function| &function.1);
        for Unfinished { plan, .. } in iter::once(&read.main).chain(functions) {
            for (at, step) in plan.steps.iter().enumerate() {
                assert!(step.src <= at, "step {at} reads a later one: {other:?}");
                let mut slots = step.op.operands();
                assert!(slots.all(|slot| slot < plan.slots.len()), "{at}: {other:?}");
            }
        }
    };
    for at in 0..body.len() {
        check(&body[..at]);
        let mut other = body.to_vec();
        for value in 0..=u8::MAX {
            if value != body[at] {
                other[at] = value;
                check(&other);
            }
        }
    }
    for _ in 0..5000 {
        let mut other = body.to_vec();
        for _ in 0..=dice.roll(3) {
            let at = dice.roll(body.len() as u64) as usize;
            other[at] = dice.roll(256) as u8;
        }
        check(&other);
    }
    assert!(refused > tries / 2, "{refused} of {tries}");
}

/// The build links these, and the evaluator asks for them.
#[test]
fn a_plan_names_the_functions_of_the_runtime() {
    for (source, expected) in [
        ("main(n: Int) → Int ← n + 1\n", &[][..]),
        (
            "use std.text (upper)\nmain(s: String) → String ← upper(s)\n",
            &["nc_unicode_upper_v1", "nc_utf8_release_v1"],
        ),
        (
            "use std.math (sin)\ntype Tree ← Leaf | Node(Tree, F64)\nf(t: Tree) → F64 ← match t\n    Leaf → 0.0\n    Node(l, x) → f(l) + sin(x)\nmain(x: F64) → F64 ← f(Node(Leaf(), x))\n",
            &["nc_f64_sin_v1"],
        ),
    ] {
        let (own, bytes) = both(&linked(source)).unwrap();
        for plan in [own, read(&bytes).unwrap()] {
            let symbols: Vec<_> = plan.library_symbols().into_iter().collect();
            assert_eq!(symbols, expected, "{source}");
        }
    }
    let linked = linked(
        "use std.fs (streamFile)\nuse std.text (countUtf8Words, WordLimitError)\nmain(path) : String → Result (Result (Map String Int) WordLimitError) IOError ←\n  path → streamFile(1) → countUtf8Words((1, 64, 128))\n",
    );
    let symbols = linked.own_plan().library_symbols();
    assert!(symbols.contains("nc_unicode_lower_v1"), "{symbols:?}");
}
