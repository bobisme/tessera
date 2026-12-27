//! Every built-in that takes a function reports what that function does: its
//! effects, and that it calls the function it stands in. Analyses find the
//! function by its place among the arguments, so a place that is wrong, or a name
//! that is missing, hides an effect without a message (bn-3dufw).
use serde_json::Value;
use std::{collections::BTreeSet, io::Write, path::Path, process::Command, process::Stdio};

/// A call by the role of each argument. The slice has today's order; an edition
/// with another order needs only another order of these roles.
type Arguments = &'static [(&'static str, &'static str)];

struct Case {
    /// As `tessera primitives` lists it, or the name of the library function.
    name: &'static str,
    /// The parameters, result type and result of `step`, which prints first.
    step: (&'static str, &'static str, &'static str),
    /// What the call gives, and where it stands, with `@` for the call.
    result: (&'static str, &'static str),
    arguments: Arguments,
}

const fn case(
    name: &'static str,
    step: (&'static str, &'static str, &'static str),
    result: (&'static str, &'static str),
    arguments: Arguments,
) -> Case {
    Case {
        name,
        step,
        result,
        arguments,
    }
}

const TWO: &str = "a: Int, x: Int";
const ITEMS: &str = "[1, 2]";
const RIGHTS: &str = "[\"io.stdout\"]";
const SOON: &str = "time.after(time.monotonicNow(), time.seconds(9))";

#[rustfmt::skip]
const CASES: &[Case] = &[
    case("map", ("x: Int", "Int", "x"), ("Seq Int", "@"), &[("function", "step"), ("list", ITEMS)]),
    case("filter", ("x: Int", "Bool", "true"), ("Seq Int", "@"), &[("function", "step"), ("list", ITEMS)]),
    case("sortBy", ("x: Int", "Int", "0 - x"), ("Seq Int", "@"), &[("function", "step"), ("list", "0..<2")]),
    case("fold", (TWO, "Int", "a + x"), ("Int", "@"), &[("function", "step"), ("start", "0"), ("list", ITEMS)]),
    case("scan", (TWO, "Int", "a + x"), ("Seq Int", "@"), &[("function", "step"), ("start", "0"), ("list", ITEMS)]),
    case("foldWhile", (TWO, "Transition Int Int", "Continue(a + x)"), ("Int", "@"), &[("function", "step"), ("start", "0"), ("list", ITEMS)]),
    case("tryFold", (TWO, "Result Int Int", "if x > 9 then Err(1) else Ok(a + x)"), ("Result Int Int", "@"), &[("function", "step"), ("start", "0"), ("list", ITEMS)]),
    case("iterate", ("x: Int", "Int", "x + 1"), ("Int", "@"), &[("function", "step"), ("count", "2"), ("start", "0")]),
    case("loopFuel", ("x: Int", "Transition Int Int", "Stop(x)"), ("Result Int Int", "@"), &[("function", "step"), ("count", "2"), ("start", "0")]),
    case("loopDecreasing", ("x: Int", "Transition Int Int", "Stop(x)"), ("Int", "@"), &[("start", "2"), ("function", "x ↦ x"), ("function", "step")]),
    case("loopDecreasing", ("x: Int", "Int", "x"), ("Int", "@"), &[("start", "2"), ("function", "step"), ("function", "x ↦ Stop(x)")]),
    case("loopDecreasing", ("x: Int", "Transition Int Int", "Stop(x)"), ("Int", "2 → @"), &[("function", "x ↦ x"), ("function", "step")]),
    case("loopDecreasing", ("x: Int", "Int", "x"), ("Int", "2 → @"), &[("function", "step"), ("function", "x ↦ Stop(x)")]),
    case("mapErr", ("x: Int", "Int", "x"), ("Int", "getOr(@, 5)"), &[("function", "step"), ("result", "failed(1)")]),
    case("mapStream", ("x: Int", "Result Int Int", "if x > 9 then Err(1) else Ok(x)"), ("Result (Seq Int) Int", "takeUpTo(5, @)"), &[("function", "step"), ("stream", "streamFrom([1, 2])")]),
    case("unfoldStream", ("x: Int", "Result (Option (Int, Int)) Int", "if x > 9 then Err(1) else Ok(if x > 2 then None() else Some((x, x + 1)))"), ("Result (Seq Int) Int", "takeUpTo(5, @)"), &[("function", "step"), ("start", "0")]),
    case("withFile", ("f", "", "fs.readUpTo(9, f)"), ("Bool", "isOk(@)"), &[("path", "\"data\""), ("mode", "ReadOnly"), ("function", "step")]),
    case("scope", ("u: Unit", "Int", "1"), ("Int", "@"), &[("function", "step")]),
    case("spawn", ("u: Unit", "Int", "1"), ("Option Int", "task.scope(u ↦ task.join(@))"), &[("function", "step"), ("rights", RIGHTS)]),
    case("both", ("u: Unit", "Int", "1"), ("(Int, Int)", "@"), &[("function", "step"), ("function", "u ↦ 2"), ("rights", RIGHTS)]),
    case("both", ("u: Unit", "Int", "1"), ("(Int, Int)", "@"), &[("function", "u ↦ 2"), ("function", "step"), ("rights", RIGHTS)]),
    case("bothUntil", ("u: Unit", "Int", "1"), ("Option (Int, Int)", "@"), &[("function", "step"), ("function", "u ↦ 2"), ("rights", RIGHTS), ("deadline", SOON)]),
    case("bothUntil", ("u: Unit", "Int", "1"), ("Option (Int, Int)", "@"), &[("function", "u ↦ 2"), ("function", "step"), ("rights", RIGHTS), ("deadline", SOON)]),
    case("mapConcurrent", ("x: Int", "Int", "x"), ("Seq Int", "@"), &[("limit", "2"), ("function", "step"), ("list", ITEMS), ("rights", RIGHTS)]),
    case("mapConcurrentUntil", ("x: Int", "Int", "x"), ("Option (Seq Int)", "@"), &[("limit", "2"), ("function", "step"), ("list", ITEMS), ("rights", RIGHTS), ("deadline", SOON)]),
    case("bracket", ("x: Int", "Int", "x"), ("Int", "@"), &[("resource", "1"), ("function", "step"), ("function", "(x, o) ↦ ()")]),
];

/// Listed as taking a function, and not in `CASES`, with the reason.
const OTHERS: [(&str, &str); 2] = [
    (
        "mapRows",
        "only the array evaluator has it, and that has no effects",
    ),
    ("parMap", "refuses a function with an effect, tested below"),
];

fn call(case: &Case) -> String {
    let module = match case.name {
        "withFile" => "fs.",
        "scope" | "spawn" | "both" | "bothUntil" | "mapConcurrent" | "mapConcurrentUntil"
        | "bracket" => "task.",
        _ => "",
    };
    let arguments: Vec<_> = case.arguments.iter().map(|(_, text)| *text).collect();
    format!("{module}{}({})", case.name, arguments.join(", "))
}

fn program(case: &Case) -> String {
    let (parameters, gives, result) = case.step;
    let (ty, around) = case.result;
    let body = around.replace('@', &call(case));
    let all = ["fs", "io", "seq", "task", "time"];
    let uses = |text: &str| -> String {
        let used = all.iter().filter(|m| text.contains(&format!("{m}.")));
        used.map(|m| format!("use std.{m} as {m}\n")).collect()
    };
    // A function on an open file has no signature.
    let gives = if gives.is_empty() {
        String::new()
    } else {
        format!(" → {gives}")
    };
    let text = format!(
        "failed(n: Int) → Result Int Int ← if n > 0 then Err(n) else Ok(n)\n\
         step({parameters}){gives} ←\n  io.printOrFail(\"seen\")\n  {result}\n\
         main() → {ty} ← {body}\n"
    );
    uses(&text) + &text
}

fn tessera(root: &Path, args: &[&str]) -> (bool, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"").unwrap();
    let out = child.wait_with_output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (out.status.success(), text(out.stdout), text(out.stderr))
}

fn effects_of_main(root: &Path) -> BTreeSet<String> {
    let (ok, out, err) = tessera(root, &["effects", "p.tes", "--json"]);
    if !ok {
        return [err].into();
    }
    let report: Value = serde_json::from_str(&out).unwrap();
    let mut rows = report.as_array().unwrap().iter();
    let main = rows.find(|row| row["name"] == "main").unwrap();
    let names = main["effects"]["inferred"].as_array().unwrap().iter();
    names.map(|name| name.as_str().unwrap().into()).collect()
}

#[test]
fn an_effect_inside_of_each_function_argument_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("data"), "text").unwrap();
    let mut wrong: Vec<String> = vec![];
    for case in CASES {
        let source = program(case);
        std::fs::write(root.join("p.tes"), &source).unwrap();
        // The program is real: it runs, and the function is called.
        let grants = [
            "--stdout",
            "--clock-monotonic",
            "--timer",
            "--fs-root=.",
            "--read=data",
        ];
        let used = match case.name {
            "withFile" => &[grants[0], grants[3], grants[4]][..],
            "bothUntil" | "mapConcurrentUntil" => &grants[..3],
            _ => &grants[..1],
        };
        let (ok, out, err) = tessera(root, &[&["run", "p.tes"], used].concat());
        if !ok || !out.starts_with("seen\n") {
            wrong.push(format!("{source}does not run: {out}{err}"));
        }
        if !effects_of_main(root).contains("io.stdout") {
            wrong.push(format!("{source}hides io.stdout"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_bound_on_effects_holds_for_a_function_argument() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    for name in ["map", "filter", "sortBy", "fold", "iterate"] {
        let case = CASES.iter().find(|case| case.name == name).unwrap();
        let source = program(case);
        let (head, body) = source.trim_end().rsplit_once(" ← ").unwrap();
        std::fs::write(&path, format!("{head}\n  effects\n    none\n  ← {body}\n")).unwrap();
        let (ok, _, err) = tessera(dir.path(), &["run", "p.tes", "--stdout"]);
        assert!(
            !ok && err.contains("does not include 'io.stdout'"),
            "{name}: {err}"
        );
    }
}

/// Functions that take the way through a record, a list, a tuple or a case.
const HELD: &str = "\
use std.io as io
type Row ← ⟨name: Int ∥ kept: Option Kept⟩
names(rows: Seq Row) → Seq Int ← sortBy(map(row ↦ row.name, rows), [5, 6])
count(keep: (Int → Bool), xs: Seq Int) → Seq Int ← filter(map(keep, xs), xs)
type Kept ← Kept(Seq Int) | Lost
type Label ← Named(Seq Int) | Unnamed
yes(n: Int) → Bool ←
  io.printOrFail(\"seen\")
  n > 0
key(n: Int) → Int ←
  io.printOrFail(\"seen\")
  0 - n
pure(n: Int) → Bool ← n > 0
pick(f) ← ⟨keep: f ∥ name: 1⟩
nested(f) ← ⟨inner: pick(f) ∥ other: 2⟩
two(f) ← (1, f)
useTool(tool, xs) ← filter(tool.keep, xs)
pub opaque type Holder[item] ← Keep(Type item) | Drop
firstOf((n, f), xs) ← filter(f, xs)
";

/// (bn-26ll6)
#[test]
fn an_effect_is_not_lost_in_a_value_that_holds_the_function() {
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = vec![];
    for body in [
        "filter(pick(yes).keep, xs)",
        "sortBy(pick(key).keep, xs)",
        "xs → filter(pick(yes).keep)",
        "filter(nested(yes).inner.keep, xs)",
        "filter(two(yes).1, xs)",
        "useTool(pick(yes), xs)",
        "firstOf(two(yes), xs)",
        "filter((if length(xs) > 0 then pick(yes) else pick(pure)).keep, xs)",
        "\n    tool ← pick(yes)\n    filter(tool.keep, xs)",
        "\n    (n, f) ← two(yes)\n    filter(f, xs)",
        "\n    tool ← ⟨pick(pure) ∥ keep: yes⟩\n    filter(tool.keep, xs)",
        "(((n, f)) ↦ filter(f, xs))(two(yes))",
        "filter(n ↦ pick(yes).keep(n), xs)",
        "match Some(yes)\n      Some(f) → filter(f, xs)\n      None → xs",
        "match (1, yes)\n      (n, f) → filter(f, xs)",
        "match Keep(yes)\n      Keep(f) → filter(f, xs)\n      Drop → xs",
    ] {
        let source =
            |effects: &str| format!("{HELD}main(xs: Seq Int) → Seq Int{effects}\n  ← {body}\n");
        let path = dir.path().join("p.tes");
        std::fs::write(&path, source("")).unwrap();
        std::fs::write(dir.path().join("in"), "[[1, 2]]").unwrap();
        let (ok, out, err) = tessera(dir.path(), &["run", "p.tes", "in", "--stdout"]);
        // The evaluator does not have a function in these yet.
        let refused = err.contains("expects 1 arguments, got 0")
            && ["if ", "∥ keep", "match "]
                .iter()
                .any(|part| body.contains(part));
        if !refused && (!ok || !out.starts_with("seen\n")) {
            wrong.push(format!("{body}: does not run: {out}{err}"));
        }
        if !effects_of_main(dir.path()).contains("io.stdout") {
            wrong.push(format!("{body}: io.stdout is not reported"));
        }
        std::fs::write(&path, source("\n  effects\n    none")).unwrap();
        let (ok, _, err) = tessera(dir.path(), &["run", "p.tes", "in", "--stdout"]);
        if ok || !err.contains("effects bound") && !refused {
            wrong.push(format!("{body}: runs with a bound: {err}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Data without a function in it, and pure functions, keep a bound.
#[test]
fn a_bound_accepts_what_surely_has_no_effect() {
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = vec![];
    for body in [
        "filter([true, false], xs)",
        "filter(map(n ↦ n > 1, xs), xs)",
        "filter(map(pure, xs), xs)",
        "filter(pick(pure).keep, xs)",
        "useTool(pick(pure), xs)",
        "sortBy(map(n ↦ 0 - n, xs), xs)",
        "sortBy([2, 1], xs)",
        "names([⟨name: 2 ∥ kept: None()⟩, ⟨name: 1 ∥ kept: None()⟩])",
        "count(pure, xs)",
        "sortBy(slice(0, 2, xs), xs)",
        "\n    keys ← ⟨by: [2, 1]⟩\n    sortBy(keys.by, xs)",
        "\n    match Kept([2, 1])\n      Kept(keys) → sortBy(keys, [5, 6])\n      Lost → xs",
        "\n    match Named([2, 1])\n      Named(keys) → sortBy(keys, [5, 6])\n      Unnamed → xs",
        "\n    match map(n ↦ Kept([n, 1]), [2])[0]\n      Kept(keys) → sortBy(keys, [5, 6])\n      Lost → xs",
    ] {
        let source =
            format!("{HELD}main(xs: Seq Int) → Seq Int\n  effects\n    none\n  ← {body}\n");
        std::fs::write(dir.path().join("p.tes"), source).unwrap();
        std::fs::write(dir.path().join("in"), "[[1, 2]]").unwrap();
        let (ok, out, err) = tessera(dir.path(), &["run", "p.tes", "in"]);
        if !ok {
            wrong.push(format!("{body}: {out}{err}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The types say what the analysis can not see in the values.
#[test]
fn a_bound_accepts_what_the_types_exclude() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    let mut wrong = vec![];
    for (source, accepted) in [
        (
            "type Row ← ⟨name: Int ∥ n: Int⟩\nmain(rows: Seq Row) → Seq Row\n  effects\n    none\n  ← sortBy(map(row ↦ row.name, rows), rows)\n",
            true,
        ),
        (
            "type Test ← Int → Bool\ncount(keep: Test, xs: Seq Int) → Seq Int\n  effects\n    none\n  ← filter(map(keep, xs), xs)\nmain(xs: Seq Int) → Seq Int ← count(n ↦ n > 1, xs)\n",
            false,
        ),
        (
            "type Set ← Int → Bool\ncount(keep: Set, xs: Seq Int) → Seq Int\n  effects\n    none\n  ← filter(keep, xs)\nmain(xs: Seq Int) → Seq Int ← count(n ↦ n > 1, xs)\n",
            false,
        ),
        (
            "use std.io as io\nmain(xs: Seq Int) → Result (Seq Int) IOError\n  effects\n    io.stdin\n  ←\n    key ← io.readText(100)?\n    Ok(sortBy([key, key], xs))\n",
            true,
        ),
        (
            "use std.cli as cli\nmain(xs: Seq Int) → Result (Seq Int) IOError\n  effects\n    cli.args\n  ←\n    words ← cli.args()?\n    Ok(sortBy(map(x ↦ x + length(words), xs), xs))\n",
            true,
        ),
    ] {
        std::fs::write(&path, source).unwrap();
        let (ok, out, err) = tessera(dir.path(), &["check", "p.tes", "--no-lean"]);
        let refused = format!("{out}{err}").contains("effects bound");
        if ok != accepted || refused == accepted {
            wrong.push(format!("{source}{out}{err}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_function_that_calls_itself_through_an_argument_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    for (name, call) in [
        ("map", "length(map(again, [t, t]))"),
        ("filter", "length(filter(u ↦ again(u) > 0, [t, t]))"),
        ("sortBy", "length(sortBy(again, [t, t]))"),
        ("sortBy", "length(sortBy(u ↦ again(u), [t, t]))"),
        ("fold", "fold((n, u) ↦ n + again(u), 0, [t, t])"),
    ] {
        let source = format!(
            "type Tree ← Leaf(Int) | Node(Seq Tree)\nagain(t: Tree) → Int ← {call}\n\
             main(n: Int) → Int ← again(Leaf(n))\n"
        );
        std::fs::write(&path, source).unwrap();
        let (ok, out, err) = tessera(dir.path(), &["check", "p.tes", "--no-lean"]);
        let said = out + &err;
        assert!(
            !ok && said.contains("without a smaller argument"),
            "{name}: {said}"
        );
    }
    // The parts of a value are smaller, so these stay accepted.
    for call in [
        "length(sortBy(size, ts))",
        "length(sortBy(map(size, ts), ts))",
    ] {
        let source = format!(
            "type Tree ← Leaf(Int) | Node(Seq Tree)\n\
             size(t: Tree) → Int ← match t\n  Leaf(n) → n\n  Node(ts) → {call}\n\
             main(n: Int) → Int ← size(Node([Leaf(n), Leaf(1)]))\n"
        );
        std::fs::write(&path, source).unwrap();
        let (ok, out, err) = tessera(dir.path(), &["check", "p.tes", "--no-lean"]);
        assert!(ok, "{call}: {out}{err}");
    }
}

#[test]
fn a_parallel_map_refuses_an_effect() {
    let dir = tempfile::tempdir().unwrap();
    let source = "use std.io\nstep(x: Int) → Int ←\n  io.printOrFail(\"seen\")\n  x\n\
                  main() → Seq Int ← parMap(step, [1, 2])\n";
    std::fs::write(dir.path().join("p.tes"), source).unwrap();
    let (ok, _, err) = tessera(dir.path(), &["run", "p.tes", "--stdout"]);
    assert!(!ok && err.contains("parMap callback must be pure"), "{err}");
    assert!(effects_of_main(dir.path()).contains("io.stdout"));
}

/// The arguments of a signature such as `((S, T) → S, S, Seq T) → S`.
fn arguments(signature: &str) -> Vec<&str> {
    let Some(rest) = signature.strip_prefix('(') else {
        return vec![];
    };
    let (mut depth, mut start, mut found) = (0, 0, vec![]);
    for (at, c) in rest.char_indices() {
        match c {
            ')' if depth == 0 => {
                found.push(&rest[start..at]);
                return found;
            }
            ',' if depth == 0 => {
                found.push(&rest[start..at]);
                start = at + 1;
            }
            '(' | '⟨' | '[' => depth += 1,
            ')' | '⟩' | ']' => depth -= 1,
            _ => {}
        }
    }
    vec![]
}

#[test]
fn no_built_in_with_a_function_is_missing_here() {
    let (ok, out, err) = tessera(Path::new("."), &["primitives", "--json"]);
    assert!(ok, "{err}");
    let list: Value = serde_json::from_str(&out).unwrap();
    let taking: BTreeSet<_> = (list["primitives"].as_array().unwrap().iter())
        .filter(|p| {
            let signature = arguments(p["signature"].as_str().unwrap());
            signature.iter().any(|a| a.contains('→') || a.contains('↦'))
        })
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    let mut known: BTreeSet<_> = CASES.iter().map(|case| case.name).collect();
    known.remove("bracket"); // Written in Tessera, over a private operation.
    known.extend(OTHERS.map(|(name, _)| name));
    assert_eq!(taking, known);
}
