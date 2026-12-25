//! A program that would be too large with every helper call expanded compiles
//! the helpers that multiply once, and calls them (bn-26i5m).
use std::{fmt::Write, fs, path::Path, process::Command};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    let text = text.replace(&format!("{}/", dir.display()), "");
    (output.status.success(), text.trim().into())
}

fn on(args: &[&str], source: &str, input: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), input).unwrap();
    tessera(dir.path(), args)
}

fn run(source: &str, input: &str) -> (bool, String) {
    on(&["run", "p.tes", "in"], source, input)
}

/// `step20` stands for more than a million calls of `step0`.
fn chain(depth: usize, first: &str) -> String {
    let mut source = format!("use std.math (remainder)\n\n{first}\n");
    for i in 1..=depth {
        let last = i - 1;
        writeln!(
            source,
            "step{i}(x: Int) → Int ← step{last}(step{last}(x) + {i})"
        )
        .unwrap();
    }
    source
}

const FIRST: &str = "step0(x: Int) → Int ← remainder(x × 3 + 1, 1000003)";

#[test]
fn a_chain_that_doubles_runs_beyond_the_limit() {
    // The same steps in plain Rust.
    fn step(level: i64, x: i64) -> i64 {
        match level {
            0 => (x * 3 + 1) % 1_000_003,
            _ => step(level - 1, step(level - 1, x) + level),
        }
    }
    // The last depth that is expanded, and some that call.
    for depth in [10, 11, 12, 16] {
        let source = chain(depth, FIRST) + &format!("main(x: Int) → Int ← step{depth}(x)\n");
        let (ok, text) = run(&source, "[7]");
        assert!(ok, "{depth}: {text}");
        let expected = step(depth as i64, 7);
        assert_eq!(text, format!("⟨result: {expected}⟩"), "{depth}");
    }
    // Compiling does not follow the paths, of which there are 2^40.
    let source = chain(40, FIRST) + "main(x: Int) → Int ← if x > 0 then x else step40(x)\n";
    assert_eq!(run(&source, "[7]"), (true, "⟨result: 7⟩".into()));
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], &source, "");
    assert!(ok, "{text}");
}

/// Helpers in all the places where a failure or an order can show.
const MIXED: &str = r#"type Item ← ⟨name: String ∥ amount: Int⟩
type Shape ← Dot | Line(Int)

pick(xs: Seq Int, i: Int) → Int ← xs[i]
half(x: Int) → Int ← quotient(100, x)
parse(x: Int) → Result Int String ← if x > 90 then Err(f"big {x}") else Ok(x)
both(x: Int) → Result Int String ←
  a ← parse(x)?
  b ← parse(x + 1)?
  Ok(a + b)
item(x: Int) → Item ← ⟨name: f"n{x}" ∥ amount: half(x)⟩
shape(x: Int) → Shape ← if x > 3 then Line(x) else Dot
size(s: Shape) → Int ← match s
  Dot → 0
  Line(n) → n
total(xs: Seq Int) → Int ← fold((sum, x) ↦ sum + pick(xs, x), 0, xs)
pair(a: Int, b: Int) → (Int, Int) ← (half(a), half(b))
work(x: Int, xs: Seq Int) → (Int, String, Result Int String, (Int, Int)) ←
  (total(xs) + size(shape(x)), item(x).name, both(x), pair(x, x - 5))

main(x: Int, xs: Seq Int) → (Int, String, Result Int String, (Int, Int), Seq Int) ←
  (a, b, c, d) ← work(x, xs)
  rest ← REST
  (a + rest, b, c, d, map(half, xs))
"#;

#[test]
fn results_and_failures_do_not_change() {
    // Each helper repeated often enough to be called, in branches that never run.
    let mut many = String::from("many(x: Int, xs: Seq Int) → Int ←\n  if x > -1000 then 0\n");
    for _ in 0..700 {
        many += "  else if x = 1 then length(work(x, xs).1)\n";
    }
    many += "  else 0\n";
    let large = format!("{many}{}", MIXED.replace("REST", "many(x, xs)"));
    let small = MIXED.replace("REST", "0");
    let shift = many.lines().count() as u64;
    let failure = |text: &str| -> serde_json::Value {
        let start = text.find('{').unwrap_or_else(|| panic!("{text}"));
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter();
        let value: serde_json::Value = values.next().unwrap().unwrap();
        value.get("failure").unwrap_or(&value).clone()
    };
    let (ok, text) = on(
        &["build", "--backend", "rust", "p.tes", "-o", "p"],
        &large,
        "",
    );
    assert!(
        !ok && text.contains("is compiled once and called"),
        "{text}"
    );
    let mut failed = 0;
    for input in [
        "[4, [0, 1, 2]]",
        "[95, [1, 0]]",
        "[90, [1, 0]]",
        "[5, [1, 0]]",
        "[0, [0, 1]]",
        "[4, [0, 7]]",
        "[5, [7]]",
        "[4, [9223372036854775807, 1]]",
        "[4, [0, 1, 0]]",
    ] {
        let (ok, expected) = on(&["run", "--json", "p.tes", "in"], &small, input);
        let found = on(&["run", "--json", "p.tes", "in"], &large, input);
        assert_eq!(found.0, ok, "{input}: {}\n{expected}", found.1);
        if ok {
            assert_eq!(found.1, expected, "{input}");
            continue;
        }
        failed += 1;
        let (expected, mut found) = (failure(&expected), failure(&found.1));
        for place in ["declaration", "call"] {
            if let Some(line) = found[place].get_mut("line") {
                *line = (line.as_u64().unwrap() - shift).into();
            }
        }
        for key in ["class", "operation", "message", "declaration", "call"] {
            assert_eq!(found[key], expected[key], "{input}: {key}");
        }
    }
    assert!(failed >= 5, "{failed}");
}

#[test]
fn type_errors_name_the_calls() {
    let wrong = "step0(x: Int) → Int ← length(x)";
    let source = chain(14, wrong) + "main(x: Int) → Int ←\n  step14(x)\n";
    let (ok, text) = run(&source, "[7]");
    assert!(!ok && text.contains("p.tes:line 3: "), "{text}");
    assert!(text.ends_with("called from p.tes:line 19"), "{text}");
}

#[test]
fn what_cannot_be_called_says_what_multiplies() {
    // Without signatures, only a call gives the types.
    let mut source = chain(14, FIRST) + "main(x: Int) → Int ← step14(x)\n";
    source = source.replace("step", "part");
    let untyped = source.replace("(x: Int) → Int ← part", "(x) ← part");
    let untyped = untyped.replace("main(x) ←", "main(x: Int) → Int ←");
    let (ok, text) = run(&untyped, "[7]");
    assert!(!ok, "{text}");
    assert!(
        text.contains("specialization exceeds 4096 expanded calls; 'part"),
        "{text}"
    );
    assert!(
        text.contains("times") && text.contains("with a signature it could be compiled once"),
        "{text}"
    );
    // Native builds have no calls yet.
    let (ok, text) = on(
        &["build", "--backend", "rust", "p.tes", "-o", "p"],
        &source,
        "",
    );
    assert!(
        !ok && text.contains("is compiled once and called") && text.contains("use tessera run"),
        "{text}"
    );
}

#[test]
fn effects_stay_in_the_caller() {
    let source = chain(10, FIRST).replacen("use ", "use std.io as io\nuse ", 1)
        + "show(x: Int) → Unit ←
  io.printOrFail(f\"{step10(x)}\")

main(x: Int) → Unit ←
  show(x)
  show(x + 1)
  show(x + 2)
";
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], &source, "");
    assert!(ok, "{text}");
    let (ok, text) = on(&["run", "p.tes", "in", "--stdout"], &source, "[7]");
    assert!(ok, "{text}");
    let printed: Vec<_> = text.lines().take(3).collect();
    let once = |x: &str| {
        let source = chain(10, FIRST) + "main(x: Int) → Int ← step10(x)\n";
        let (ok, text) = run(&source, x);
        assert!(ok, "{text}");
        text
    };
    for (line, input) in printed.iter().zip(["[7]", "[8]", "[9]"]) {
        assert_eq!(format!("⟨result: {line}⟩"), once(input));
    }
}

#[test]
fn tests_and_limits_reach_called_helpers() {
    let source = chain(12, FIRST)
        + "main(x: Int) → Int ← step12(x)\n\ntest \"large\"\n  assert main(1) = step12(1)\n";
    let (ok, text) = on(&["test", "p.tes"], &source, "");
    assert!(ok && text.contains("1 passed; 0 failed"), "{text}");
    // Work counts the steps of every call.
    let (ok, text) = on(&["run", "--max-work=5000", "p.tes", "in"], &source, "[7]");
    assert!(!ok && text.contains("work_steps limit exceeded"), "{text}");
    let (ok, text) = on(
        &["run", "--max-work=1000000", "p.tes", "in"],
        &source,
        "[7]",
    );
    assert!(ok, "{text}");
}

#[test]
fn inspection_looks_for_opaque_values_in_called_helpers() {
    let ids = "pub opaque type Id ← Id(Int)\npub make(x: Int) → Id ← Id(x)\npub get(id: Id) → Int ← match id\n  Id(x) → x\n";
    let first = "step0(x: Int) → Int ← remainder(get(make(x)) × 3 + 1, 1000003)";
    for depth in [2, 13] {
        let dir = tempfile::tempdir().unwrap();
        let source = chain(depth, first).replacen("use ", "use ids (get, make)\nuse ", 1)
            + &format!("main(x: Int) → Int ← step{depth}(x)\n");
        fs::write(dir.path().join("ids.tes"), ids).unwrap();
        fs::write(dir.path().join("p.tes"), source).unwrap();
        fs::write(dir.path().join("in"), "[7]").unwrap();
        let (ok, text) = tessera(dir.path(), &["run", "p.tes", "in"]);
        assert!(ok, "{depth}: {text}");
        let (ok, text) = tessera(dir.path(), &["inspect", "p.tes", "in"]);
        assert!(
            !ok && text.contains("construct opaque values"),
            "{depth}: {text}"
        );
    }
}

/// A call compares its arguments with the signature, as an expanded one does.
#[test]
fn called_helpers_keep_i64_apart_from_int() {
    let sized = |main: &str| {
        (chain(16, FIRST) + main).replace("(x: Int) → Int ← step", "(x: I64) → I64 ← step")
    };
    let first = "step0(x: Int) → Int";
    let program = |main: &str| sized(main).replace(first, "step0(x: I64) → I64");
    let ints = chain(16, FIRST) + "main(x: Int) → Int ← step16(x)\n";
    let expected = run(&ints, "[7]");
    assert!(expected.0, "{}", expected.1);
    // A literal and a length take the type I64 at a call too.
    for main in [
        "main(x: I64) → I64 ←\n  step16(x)\n",
        "main(x: Int) → I64 ←\n  step16(toI64(x))\n",
        "main(x: Int) → I64 ←\n  step16(7)\n",
        "main(x: Int) → Int ←\n  toInt(step16(length([1, 2, 3, 4, 5, 6, 7])))\n",
    ] {
        assert_eq!(run(&program(main), "[7]"), expected, "{main}");
    }
    for (main, message) in [
        ("main(x: Int) → I64 ←\n  step16(x)\n", "write toI64(x)"),
        ("main(x: I64) → Int ←\n  step16(x)\n", "write toInt("),
        (
            "main(x: I64, n: Int) → I64 ←\n  step16(x) + n\n",
            "add cannot mix I64 and Int",
        ),
    ] {
        let (ok, text) = run(&program(main), "[7, 7]");
        assert!(!ok && text.contains(message), "{main}{text}");
    }
    // The other way around, and inside a body that is compiled on its own.
    let (ok, text) = run(
        &(chain(16, FIRST) + "main(x: I64) → Int ←\n  step16(x)\n"),
        "[7]",
    );
    assert!(!ok && text.contains("write toInt(x)"), "{text}");
    let mixed = program("main(x: I64) → I64 ←\n  step16(x)\n").replace(
        "step3(x: I64) → I64 ← step2(step2(x) + 3)",
        "step3(x: I64) → I64 ← step2(step2(x) + toInt(x))",
    );
    let (ok, text) = run(&mixed, "[7]");
    assert!(!ok && text.contains("add cannot mix I64 and Int"), "{text}");
}

const LIBRARY: &str = "use std.math (gcd, modulo, powerInt)\nuse std.seq (range)\n";

/// Many calls of library functions with Int in their signatures, starting from
/// the parameter `name`.
fn flat(name: &str) -> String {
    let mut source = format!("  {name}0 ← {name}\n");
    for i in 1..=400 {
        let last = i - 1;
        writeln!(
            source,
            "  {name}{i} ← modulo({name}{last} + 1, 1000) + length(range(0, 1)) + powerInt(1, {name}{last})"
        )
        .unwrap();
    }
    source
}

/// The same functions with both types in one program.
fn flat_with_both(result: &str) -> (bool, String) {
    let bodies = flat("x") + &flat("n");
    let source = format!("{LIBRARY}main(x: I64, n: Int) → (I64, Int) ←\n{bodies}  {result}\n");
    run(&source, "[7, 7]")
}

/// A library function that says Int is compiled once for Int and once for I64.
#[test]
fn library_functions_are_called_with_int_and_i64() {
    let expected = (0..400).fold(7, |last, _| (last + 1) % 1000 + 2);
    for ty in ["Int", "I64"] {
        let source = format!("{LIBRARY}main(x: {ty}) → {ty} ←\n{}  x400\n", flat("x"));
        let result = (true, format!("⟨result: {expected}⟩"));
        assert_eq!(run(&source, "[7]"), result, "{ty}");
    }
    let result = (true, format!("⟨result: ({expected}, {expected})⟩"));
    assert_eq!(flat_with_both("(x400, n400)"), result);
}

#[test]
fn called_library_functions_refuse_what_they_refuse_expanded() {
    for (result, message) in [
        (
            "(modulo(x, n), n)",
            "modulo cannot mix I64 and Int; write modulo(x0, toI64(n0)) or modulo(toInt(x0), n0)",
        ),
        ("(x, gcd(x, 2))", "expected Int, inferred I64; write toInt("),
        ("(x, gcd(2.5, 2))", "expected Int, got F64"),
    ] {
        let (ok, text) = flat_with_both(result);
        assert!(!ok && text.contains(message), "{result}: {text}");
    }
}
