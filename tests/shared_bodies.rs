//! A helper that several calls expand is one function in a packaged native
//! program. Results, failures and their places are those of the interpreter.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fmt::Write,
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

/// Enough steps that a body is worth sharing.
fn work(value: &str) -> String {
    let terms = (1..12).map(|n| format!("{n} * ({value} + {n})"));
    terms.collect::<Vec<_>>().join(" + ")
}

/// The functions of an executable, by their symbols. Calls that the emitters
/// or LLVM expand again are not counted, so this is at most what was shared.
fn functions(binary: &Path) -> usize {
    let bytes = fs::read(binary).unwrap();
    let name = b"tessera_fn_";
    let at = bytes.windows(name.len()).enumerate();
    let found = at.filter(|(_, window)| window == name).map(|(at, _)| {
        let digits = bytes[at + name.len()..].iter();
        digits
            .take_while(|b| b.is_ascii_digit())
            .copied()
            .collect::<Vec<_>>()
    });
    found.collect::<BTreeSet<_>>().len()
}

/// Every line that a diagnostic names.
fn places(value: &Value, found: &mut Vec<u64>) {
    if let Some(fields) = value.as_object() {
        found.extend(fields.get("line").and_then(Value::as_u64));
        fields.values().for_each(|value| places(value, found));
    }
    let items = value.as_array().into_iter().flatten();
    items.for_each(|value| places(value, found));
}

/// Compare the program with the interpreter, and count its functions as
/// Cranelift leaves them. `lines` has the line of each failure and of the calls
/// around it, as far as they are known.
fn compare(name: &str, text: &str, effects: bool, count: usize, cases: &[(&str, &[u64])]) {
    let packaged = Packaged::new();
    let mut program = packaged.program(name, text);
    program.stock = false;
    program.effects = effects;
    let inputs: Vec<_> = cases.iter().map(|&(input, _)| ("", input)).collect();
    for ((input, lines), run) in cases.iter().zip(packaged.compare(&program, &inputs)) {
        assert_eq!(run.status.success(), lines.is_empty(), "{input}: {run:?}");
        if !lines.is_empty() {
            let failure = diagnostic(&run);
            let mut found = vec![];
            places(&failure, &mut found);
            assert!(
                lines.iter().all(|line| found.contains(line)),
                "{input}: {failure}"
            );
        }
    }
    let (_, binary) = packaged.build(&program, "cranelift");
    assert_eq!(functions(&binary), count, "{name}");
}

/// A failure in a shared body names the call that it came from, and one in a
/// function inside it names the call in the body, as the interpreter does.
///
/// A body with its own `ensures` checks the result after it is computed, which
/// needs a second value from inside, so `bounded` alone would stay expanded.
#[test]
fn contracts_of_a_shared_body_name_their_caller() {
    let work = work("x");
    let text = format!(
        "bounded(x) : I64 → I64
  spec
    ensures result ≤ 9000
  ← {work}
work(x, s) : I64 × Map String (Option I64) → I64
  spec
    requires x ≥ 0
  ← bounded(x) + length(s)
main(a, b, s) : I64 × I64 × Map String (Option I64) → I64 ←
  first ← work(a, s)
  second ← work(b, s)
  first + second
"
    );
    let cases: &[(&str, &[u64])] = &[
        ("[1,2,[]]", &[]),
        ("[-1,2,[]]", &[7, 10]),
        ("[1,-1,[]]", &[7, 11]),
        ("[500,2,[]]", &[3, 8]),
        ("[1,500,[]]", &[3, 8]),
        // In the body itself.
        ("[9000000000000000000,2,[]]", &[4, 8]),
    ];
    compare("contracts", &text, false, 2, cases);
}

/// The lambda ends at the same step as the call in it, and each is a function
/// of its own.
#[test]
fn a_shared_lambda_can_end_with_a_shared_body() {
    let [inner, outer] = ["x", "y"].map(work);
    let text = format!(
        "inner(x) : I64 → I64 ← {inner}
both(f, a, b) ← f(a) + 3 * f(b)
main(a, b, s) : I64 × I64 × String → (I64, String) ←
  p ← both(y ↦ inner({outer}), a, b)
  (p + inner(a) + inner(b), s)
"
    );
    let cases: &[(&str, &[u64])] = &[
        ("[1,2,\"é\"]", &[]),
        ("[1,9000000000000000000,\"\"]", &[4]),
        ("[1,10000000000000000,\"\"]", &[1, 4]),
    ];
    compare("ends", &text, false, 3, cases);
}

/// Whether `x × y` is accepted depends on where the lengths of a call come
/// from, which its steps do not show. Each call is judged on its own: a good
/// one does not admit a bad one, and a bad one is not hidden by being later.
#[test]
fn a_shared_body_does_not_answer_for_the_lengths_of_another_call() {
    let work = work("k");
    let program = |calls: &str| {
        let vectors = "Vec I64 n × Vec I64 n × Vec I64 m × Vec I64 m";
        format!(
            "f(x, y, k) ← {work} + sum(x × y)\nmain(a, b, c, d, s) : {vectors} × String → (I64, String) ←\n  ({calls}, s)\n"
        )
    };
    let [once, turns] = [
        |one: &str, other: &str| format!("f({one}, 1) + f({other}, 2)"),
        |one: &str, other: &str| format!("sum(map(k ↦ f({one}, k) + f({other}, k), [1, 2]))"),
    ];
    let cases: &[(&str, &[u64])] = &[
        ("[[1,2],[3,4],[5],[6],\"é\"]", &[]),
        ("[[],[],[5,6,7],[7,8,9],\"\"]", &[]),
        ("[[1],[2],[9000000000000000000],[2],\"\"]", &[1, 3]),
    ];
    compare("equal", &program(&once("a, b", "c, d")), false, 2, cases);
    compare("turns", &program(&turns("a, b", "c, d")), false, 2, cases);

    let packaged = Packaged::new();
    let why = "needs equal lengths, but 'n' and 'm' are not known to be equal";
    let refused = [
        ("later", once("a, b", "a, c")),
        ("earlier", once("a, c", "a, b")),
        ("later-turns", turns("a, b", "a, c")),
        ("earlier-turns", turns("a, c", "a, b")),
    ];
    each(&refused, |(name, calls)| {
        let program = packaged.program(name, &program(calls));
        let input = "[[1,2],[3,4],[5,6],[7,8],\"s\"]";
        packaged.refuses(&program, ("", input), ("multiply", why));
    });
}

/// A `?` returns from the shared body, and its caller goes on.
#[test]
fn an_early_return_ends_only_the_shared_body() {
    let work = work("n");
    let text = format!(
        "half(x) : I64 → Result I64 String ← if x > 3 then Ok(x - 3) else Err(f\"{{x}} is small\")
work(x, log) : I64 × Seq String → Result (I64, Seq String) String ←
  n ← half(x)?
  Ok(({work}, [f\"{{n}}\", log[0]]))
main(a, b, s) : I64 × I64 × String → (Result (I64, Seq String) String, Result (I64, Seq String) String, String) ←
  first ← work(a, [\"start\"])
  second ← work(b, [\"again\"])
  (first, second, s)
"
    );
    let cases: &[(&str, &[u64])] = &[
        ("[1,9,\"é\"]", &[]),
        ("[9,1,\"é\"]", &[]),
        ("[1,1,\"é\"]", &[]),
        ("[9,8,\"é\"]", &[]),
        ("[1,9000000000000000000,\"é\"]", &[4, 7]),
    ];
    compare("returns", &text, false, 2, cases);
}

/// Output happens around the calls, in the order of the source, and stops at a
/// failure in a shared body.
#[test]
fn effects_stay_around_shared_bodies() {
    let work = work("x");
    let text = format!(
        "use std.io (printOrFail, tryPrint)
use std.seq as seq
work(x, log) : I64 × Seq String → (I64, Seq String) ←
  n ← {work}
  (n, seq.append(log, [f\"{{n}}\"]))
main(a, b) : I64 × I64 → Result I64 IOError ←
  (n, first) ← work(a, [\"start\"])
  _ ← printOrFail(f\"{{n}} {{length(first)}};\")
  (m, second) ← work(b, first)
  _ ← tryPrint(f\"{{m}} {{length(second)}} {{length(first)}};\")?
  (k, _) ← work(m, second)
  Ok(k)
"
    );
    let cases: &[(&str, &[u64])] = &[
        ("1 2", &[]),
        ("9000000000000000000 1", &[4, 7]),
        ("1 9000000000000000000", &[4, 9]),
        ("1 10000000000000000", &[4, 11]),
    ];
    compare("effects", &text, true, 2, cases);
}

/// A matrix crosses the call as its cells and extents, and the body returns
/// either a new one or its argument.
#[test]
fn matrices_cross_the_call_of_a_shared_body() {
    let work = work("x");
    let text = format!(
        "work(m, x, s) : Matrix Int _ _ × Int × Seq String → Matrix Int _ _ ←
  y ← {work}
  if x > 50 then m else [[y + m[0][x], length(s)]]
main(m, a, b, s) : Matrix Int _ _ × Int × Int × Seq String → (Matrix Int _ _, Matrix Int _ _, Int) ←
  own ← [m[0], m[1]]
  x ← work(own, a, s)
  y ← work(own, b, s)
  (x, y, a)
"
    );
    let cases: &[(&str, &[u64])] = &[
        (r#"[[[1,2],[3,4]],0,1,["s"]]"#, &[]),
        (r#"[[[1,2],[3,4]],90,1,["s"]]"#, &[]),
        (r#"[[[1,2],[3,4]],1,90,["s"]]"#, &[]),
        (r#"[[[1,2],[3,4]],2,90,["s"]]"#, &[3, 6]),
        (r#"[[[1,2],[3,4]],90,-1,["s"]]"#, &[3, 7]),
    ];
    compare("matrices", &text, false, 2, cases);
}

/// SplitMix64, so that the programs are the same on every machine.
struct Random(u64);

impl Random {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) % count as u64) as usize
    }

    fn pick<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())].clone()
    }
}

/// The values of each kind that an expression can read: numbers, strings,
/// lists and maps. The first numbers are arguments.
#[derive(Default)]
struct Scope([Vec<String>; 4], usize);

const TYPES: [&str; 4] = ["Int", "String", "Seq String", "Map String Int"];

impl Random {
    fn value(&mut self, scope: &Scope, kind: usize, depth: usize) -> String {
        let known = &scope.0[kind];
        if !known.is_empty() && (depth == 0 || self.below(3) == 0) {
            return self.pick(known);
        }
        let deeper = depth.saturating_sub(1);
        let value = |random: &mut Self, kind| random.value(scope, kind, deeper);
        match (kind, self.below(if depth == 0 { 1 } else { 4 })) {
            (0, 0) => format!("{}", self.below(9)),
            (0, 1) => format!("length({})", value(self, 2)),
            (0, 2) => format!("({} + {})", value(self, 0), value(self, 0)),
            (0, _) => format!("length({})", value(self, 3)),
            (1, 0) => "\"long enough to own\"".into(),
            (1, 1) => format!("f\"{{{}}}.\"", value(self, 0)),
            (1, _) => format!("f\"{{{}}}{{{}}}\"", value(self, 1), value(self, 1)),
            (2, 0) => "[\"p\", \"q\"]".into(),
            (2, 1) => format!("[{}]", value(self, 1)),
            (2, 2) => format!("map(t ↦ f\"{{t}}.\", {})", value(self, 2)),
            (2, _) => format!("seq.append({}, [{}])", value(self, 2), value(self, 1)),
            (_, 0) => "c.mapFromEntries([(\"k\", 1)])".into(),
            (..) => {
                let (key, number) = (value(self, 1), value(self, 0));
                format!("c.mapInsert({key}, {number}, {})", value(self, 3))
            }
        }
    }

    /// A program with two helpers that use up, keep and give back what they
    /// get, and fail for some inputs. They are called straight, in arms, in a
    /// loop and from each other.
    fn program(&mut self) -> String {
        let mut text = String::from("use std.collections as c\nuse std.seq as seq\n");
        let mut helpers: Vec<(&str, [usize; 3], usize)> = vec![];
        for name in ["first", "second"] {
            let kinds = [0, 1 + self.below(3), 1 + self.below(3)];
            let result = kinds[1];
            let mut scope = Scope::default();
            for (at, &kind) in kinds.iter().enumerate() {
                scope.0[kind].push(format!("p{at}"));
            }
            scope.1 = 1;
            let types = kinds.map(|kind| TYPES[kind]).join(" × ");
            writeln!(text, "{name}(p0, p1, p2) : {types} → {} ←", TYPES[result]).unwrap();
            for at in 0..10 {
                let kind = self.below(4);
                let value = self.value(&scope, kind, 3);
                writeln!(text, "  v{at} ← {value}").unwrap();
                scope.0[kind].push(format!("v{at}"));
            }
            // Overflows from 7 on.
            writeln!(text, "  n ← (p0 + 1) * {}", 1_i64 << 60).unwrap();
            if let Some((other, kinds, result)) = helpers.first() {
                let call = self.call(&scope, other, kinds);
                writeln!(text, "  w ← {call}").unwrap();
                scope.0[*result].push("w".into());
            }
            let value = self.value(&scope, result, 2);
            writeln!(text, "  if n = 0 then p1 else {value}").unwrap();
            helpers.push((name, kinds, result));
        }
        let mut scope = Scope::default();
        scope.0[0] = vec!["a".into(), "b".into()];
        scope.0[1].push("s".into());
        scope.1 = 2;
        text += "main(a, b, s) : Int × Int × String → String ←\n";
        let mut shown = vec![];
        for (at, (name, kinds, result)) in helpers.iter().enumerate() {
            for (form, prefix) in ["x", "y", "z"].into_iter().enumerate() {
                let one = self.call(&scope, name, kinds);
                let line = match form {
                    0 => one,
                    1 => format!(
                        "if a > b then {one} else {}",
                        self.call(&scope, name, kinds)
                    ),
                    _ => {
                        let start = self.value(&scope, *result, 1);
                        let last = self.value(&scope, kinds[2], 0);
                        let call = format!("{name}(i, t, {last})");
                        format!("fold((t, i) ↦ {call}, {start}, [0, 1, b])")
                    }
                };
                let local = format!("{prefix}{at}");
                writeln!(text, "  {local} ← {line}").unwrap();
                shown.push(match result {
                    1 => format!("{{{local}}}"),
                    2 => format!("{{fold((t, u) ↦ f\"{{t}},{{u}}\", \"\", {local})}}"),
                    _ => format!("{{length({local})}}"),
                });
                scope.0[*result].push(local);
            }
        }
        writeln!(text, "  f\"{}\"", shown.join("|")).unwrap();
        text
    }

    fn call(&mut self, scope: &Scope, name: &str, kinds: &[usize; 3]) -> String {
        // The arguments of the function around the call decide what fails.
        let args = kinds.map(|kind| match kind {
            0 => self.pick(&scope.0[0][..scope.1]),
            _ => self.value(scope, kind, 1),
        });
        format!("{name}({})", args.join(", "))
    }
}

/// Loops that run as one leave for the separate loops at any failure, because
/// an earlier loop may fail at a later item. A shared body in such a loop has to
/// do the same. A body with a loop is a call among loops.
#[test]
fn joined_loops_around_shared_bodies_keep_the_first_failure() {
    let inside = format!(
        "part(x, d) : I64 × I64 → I64 ←
  y ← {}
  quotient(y, x)
main(xs, s) : Seq I64 × String → (I64, String) ←
  a ← map(x ↦ x + 1, xs)
  b ← map(x ↦ part(x - 1, 1) + part(x - 1, 2), a)
  (fold((t, x) ↦ t + x, 0, b), s)
",
        work("d")
    );
    let max = i64::MAX;
    // The first map overflows at the second item, the next one divides by zero
    // at the first.
    let both = format!("[[0,{max}],\"s\"]");
    let cases = [
        ("[[1,2],\"s\"]", &[][..]),
        (both.as_str(), &[5]),
        ("[[1,0],\"s\"]", &[3, 6]),
        ("[[],\"s\"]", &[]),
    ];
    compare("inside", &inside, false, 2, &cases);
    let last = format!(
        "total(xs, d) : Seq I64 × I64 → I64 ←
  y ← {}
  fold((t, x) ↦ t + x * y, 0, xs)
main(xs, s) : Seq I64 × String → (I64, I64, I64, String) ←
  n ← length(s)
  m ← n + 1
  c ← fold((t, x) ↦ t + x, 0, xs)
  a ← total(xs, n)
  b ← total(xs, m)
  (a, b, c, s)
",
        work("d")
    );
    let large = format!("[[{max}],\"s\"]");
    let cases = [("[[1,2],\"s\"]", &[][..]), (large.as_str(), &[3])];
    compare("last", &last, false, 2, &cases);
    // Without a declared result the call ends with the loop itself, after a loop
    // over the same items. Both calls see that something reads them later.
    let ends = format!(
        "total(xs, d) ←
  y ← {}
  fold((t, x) ↦ t + x * y, 0, xs)
main(xs, n, m, s) : Seq I64 × I64 × I64 × String → (I64, I64, I64, I64, String) ←
  c ← fold((t, x) ↦ t + x, 0, xs)
  a ← total(xs, n)
  b ← total(xs, m)
  (a, b, c, length(xs), s)
",
        work("d")
    );
    let large = format!("[[{max}],1,1,\"s\"]");
    let cases = [("[[1,2],1,2,\"s\"]", &[][..]), (large.as_str(), &[3])];
    compare("ends", &ends, false, 2, &cases);
    // Nothing reads the first result, so its last loop has nothing to store.
    let unused = format!(
        "part(xs, d) ←
  y ← {}
  map(x ↦ x + y, map(x ↦ x * y, xs))
main(xs, n, m, s) : Seq I64 × I64 × I64 × String → (I64, I64, String) ←
  a ← part(xs, n)
  b ← part(xs, m)
  (fold((t, x) ↦ t + x, 0, b), length(xs), s)
",
        work("d")
    );
    compare("unused", &unused, false, 1, &cases);
}

/// A task defines only the values that it captures, and a contract words the
/// failures inside it in its own way.
#[test]
fn tasks_and_contracts_use_shared_bodies() {
    let part = format!(
        "part(x, k) : I64 × I64 → I64 ←
  fold((t, i) ↦ t + i * x, k, seq.range(0, 5)) + {}
",
        work("x")
    );
    let tasks = format!(
        "use std.seq as seq
use std.task as task
{part}both(n, unit) ← part(n, 1) + part(n + 1, 2)
each(n, x) ← part(x, n) - part(n, x)
inner(n, unit) ←
  a ← task.spawn(both(n), [])
  b ← task.spawn(unit ↦ part(n, 3), [])
  (task.join(b), task.join(a), part(n + 2, 4))
run(n, unit) ←
  a ← task.spawn(unit ↦ task.scope(inner(n)), [])
  (task.join(a), task.mapConcurrent(2, each(n), [n, 1, 2], []))
go(n) : I64 → (Option (Option I64, Option I64, I64), Seq I64) ← task.scope(run(n))
main(n) : I64 → (Option (Option I64, Option I64, I64), Seq I64) ← go(n)
"
    );
    // What the tasks capture is the value in `go`, not slot 0. The empty list
    // in `part` names that slot and does not read it.
    let large = (i64::MAX / 40).to_string();
    let cases = [("3", &[][..]), ("-7", &[]), (large.as_str(), &[4])];
    compare("tasks", &tasks, true, 6, &cases);
    let contracts = format!(
        "use std.seq as seq
{part}sure(n) : I64 → I64
  spec
    requires part(n, 3) > 0
    ensures part(result, 3) ≥ part(n, 3)
  ← n + part(n, 3)
main(n) : I64 → I64 ← sure(n) + sure(n + 1)
"
    );
    let cases = [("3", &[][..]), ("-9", &[6]), (large.as_str(), &[3, 6])];
    compare("contracts", &contracts, false, 3, &cases);
}

/// The blocks that a codec reads into and prints from belong to the body, also
/// when it returns early, fails after a codec or runs in two tasks.
#[test]
fn codecs_in_shared_bodies_match() {
    let trip = format!(
        "use std.schema
use std.task as task
pub type Row ← ⟨x: I64 ∥ s: String⟩
  codec 1
trip(text, k) : String × I64 → Result (I64, Row, String) String ←
  row ← schema.ingest(Row(), text)?
  wire ← schema.print(Row(), ⟨row ∥ s: f\"{{row.s}}, copy {{k}}\"⟩)?
  again ← schema.parse(Row(), wire)?
  Ok(({}, row, again.s))
",
        work("again.x")
    );
    let main = "main(a, b) : String × String → (Result (I64, Row, String) String, Result (I64, Row, String) String, Result (I64, Row, String) String) ←";
    let row = |x: i64| format!("{{\"x\":{x},\"s\":\"a text on the heap\"}}");
    let input = |a: &str, b: &str| serde_json::json!([a, b]).to_string();
    let (small, large) = (row(3), row(9000000000000000000));
    let inputs = [
        input(&small, &row(-4)),
        input("{", &small),
        input(&small, "[]"),
        input(&large, &small),
        input(&small, &large),
    ];
    let lines: [&[u64]; 5] = [&[], &[], &[], &[9, 11], &[9, 12]];
    let cases: Vec<_> = inputs.iter().map(String::as_str).zip(lines).collect();
    let plain = format!(
        "{trip}{main}
  (trip(a, 1),
   trip(b, 2), trip(\"none\", 3))
"
    );
    compare("codecs", &plain, false, 2, &cases);
    let tasks = format!(
        "{trip}{main}
  both ← task.both(unit ↦ trip(a, 1),
    unit ↦ trip(b, 2), [])
  (both.0, both.1, trip(\"none\", 3))
"
    );
    // The entry, two tasks and the body.
    compare("codec-tasks", &tasks, true, 4, &cases);
}

/// Programs from fixed seeds. The heap checker finds a block that is freed
/// twice or read after its release.
#[test]
fn generated_programs_match() {
    const INPUTS: [&str; 6] = [
        "[0,0,\"é\"]",
        "[1,0,\"a longer text\"]",
        "[0,2,\"\"]",
        "[2,3,\"x\"]",
        "[9,0,\"x\"]",
        "[0,9,\"x\"]",
    ];
    let seeds: Vec<u64> = (0..12).collect();
    let packaged = Packaged::new();
    let shared = AtomicUsize::new(0);
    each(&seeds, |&seed| {
        let name = format!("seed{seed}");
        let text = Random(seed).program();
        let mut program = packaged.program(&name, &text);
        program.stock = false;
        let inputs = INPUTS.map(|input| ("", input));
        let (runs, limited) = packaged.compare_counted(&program, &inputs);
        let failed = limited + runs.iter().filter(|run| !run.status.success()).count();
        assert!(failed > 0 && failed < runs.len(), "{text}\n{failed}");
        let (_, binary) = packaged.build(&program, "cranelift");
        shared.fetch_add(functions(&binary) - 1, Ordering::Relaxed);
    });
    // Some helpers are too small, or the versions of them differ.
    let shared = shared.into_inner();
    assert!(shared >= seeds.len(), "{shared} shared bodies");
}
