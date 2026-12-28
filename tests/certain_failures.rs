//! `check` refuses a program that cannot end well, whatever its input, and gives a
//! note for a failure that some run can avoid (bn-1nc8n). A program that can end
//! well is never refused.
use std::{fs, path::Path, process::Command};

mod support {
    pub mod packaged;
}
use support::packaged::{call, text};

const ALWAYS: &str = "this always stops the program: ";
const REACHED: &str = "note: this stops the program whenever it is reached: ";

fn tessera(dir: &Path, args: &[&str], input: &str) -> (Option<i32>, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    let output = call(command.current_dir(dir).args(args), input);
    let said = format!("{}{}", text(&output.stdout), text(&output.stderr));
    let said = said.replace(&format!("{}/", dir.display()), "");
    (output.status.code(), said)
}

/// What `check` says of failures, and whether it takes the program.
fn check(source: &str) -> (bool, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    let (code, said) = tessera(dir.path(), &["check", "p.tes", "--no-lean"], "");
    let found = said
        .lines()
        .filter(|line| line.contains("stops the program"));
    let found: Vec<_> = found.map(|line| line.replace("p.tes:line ", "")).collect();
    assert!(
        code == Some(0) || found.iter().any(|line| !line.contains(": note: ")),
        "refused for another reason: {said}"
    );
    (code == Some(0), found)
}

fn runs(source: &str, input: &str) -> bool {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    tessera(dir.path(), &["run", "p.tes", "-"], input).0 == Some(0)
}

/// Refused with this text after `line N: this always stops the program: `, and the
/// run with this input fails.
fn refused(source: &str, input: &str, line: usize, what: &str) {
    let (taken, found) = check(source);
    let expected = format!("{line}: {ALWAYS}{what}");
    assert!(!taken && found.contains(&expected), "{source}{found:#?}");
    assert!(!runs(source, input), "this run ends well:\n{source}");
}

/// Taken with this note, and the run with this input ends well.
fn noted(source: &str, input: &str, line: usize, what: &str) {
    let (taken, found) = check(source);
    let expected = format!("{line}: {REACHED}{what}");
    assert!(taken && found == [expected], "{source}{found:#?}");
    assert!(runs(source, input), "this run fails:\n{source}");
}

/// Taken without a word, and the run with this input ends well.
fn silent(source: &str, input: &str) {
    let (taken, found) = check(source);
    assert!(taken && found.is_empty(), "{source}{found:#?}");
    assert!(runs(source, input), "this run fails:\n{source}");
}

const HALF: &str = "half(n: Int) → Int
  spec
    requires n > 0
  ← quotient(10, n)
";

#[test]
fn division_by_zero() {
    let zero = "division by zero";
    refused("main(n: Int) → Int ← quotient(n, 0)\n", "5", 1, zero);
    refused("main(n: F64) → F64 ← n ÷ 0.0\n", "5.0", 1, zero);
    refused("main(n: F64) → F64 ← 1.0 ÷ 0.0\n", "5.0", 1, zero);
    // The value is not used.
    let unused = "main(n: Int) → Int ←\n  x ← quotient(n, 0)\n  n\n";
    refused(unused, "5", 2, zero);
    let fold = "main(n: Int) → Int ← fold((s, x) ↦ s + quotient(x, 0), 0, [1, 2])\n";
    refused(fold, "5", 1, zero);
    let arm = "main(n: Int) → Int ← if n > 7 then quotient(n, 0) else n\n";
    noted(arm, "5", 1, zero);
    let map = "main(xs: Seq Int) → Seq Int ← map(x ↦ quotient(x, 0), xs)\n";
    noted(map, "[[]]", 1, zero);
}

#[test]
fn branches() {
    let both = "main(n: Int) → Int ← if n > 7 then quotient(n, 0) else quotient(1, 0)\n";
    refused(both, "5", 1, "every branch here fails");
    let never = "main(n: Int) → Int ← if false then quotient(n, 0) else n\n";
    silent(never, "5");
    // `unknown and false` is false.
    let and = "at(n: Int, on: Bool) → Int ← if n > 0 and on then quotient(n, 0) else n\n";
    silent(
        &and.replace("at(", "main(")
            .replace(", on: Bool", "")
            .replace("on then", "1 > 2 then"),
        "5",
    );
    // The first arm may take it, and the guard may let it through.
    let arms = "main(n: Int) → Int ← match n\n  0 → 1\n  _ if n > 7 → 2\n  _ → quotient(n, 0)\n";
    noted(arms, "0", 4, "division by zero");
}

/// The right side of `and` may not run, nor the arm of a guard that is not known.
#[test]
fn sides_and_guards() {
    let zero = "division by zero";
    let and = "main(n: Int) → Bool ← n > 7 and quotient(1, 0) = 1\n";
    noted(and, "5", 1, zero);
    let guard = "main(n: Int) → Int ← match ()\n  _ if n > 7 → quotient(n, 0)\n  _ → n\n";
    noted(guard, "5", 2, zero);
}

#[test]
fn positions() {
    let index = "main(n: Int) → Int ← [n, n][2]\n";
    let beyond = "index 2 is out of bounds, the length is 2";
    refused(index, "5", 1, beyond);
    let below = "main(xs: Seq Int) → Int ← xs[0 - 1]\n";
    refused(below, "[[5]]", 1, "index -1 is below 0");
    silent("main(xs: Seq Int) → Int ← xs[3]\n", "[[1, 2, 3, 4]]");
    let slice = "main(xs: Seq Int) → Seq Int ← slice(0 - 1, 2, xs)\n";
    refused(slice, "[[5]]", 1, "slice -1 to 2 is out of bounds");
    let back = "main(xs: Seq Int) → Seq Int ← slice(3, 2, xs)\n";
    refused(back, "[[5]]", 1, "slice 3 to 2 is out of bounds");
    // It gives `[]`.
    let take = "use std.seq as seq\nmain(n: Int) → Seq Int ← seq.take(0 - 1, [n])\n";
    silent(take, "5");
}

#[test]
fn values_that_are_not_there() {
    let none = "nothing() → Option Int ← None()\nmain(n: Int) → Int ← must(nothing()) + n\n";
    refused(none, "5", 2, "must: there is no value");
    let error = "nothing() → Result Int String ← Err(\"no\")
main(n: Int) → Int ← must(nothing()) + n\n";
    refused(error, "5", 2, "must: no");
}

#[test]
fn calls_that_break_a_requires() {
    let main = |body: &str| format!("{HALF}main(n: Int) → Int ← {body}\n");
    let zero = "half needs n > 0, and n is 0 here";
    refused(&main("half(0) + n"), "5", 5, zero);
    refused(&main("half(3 - 3) + n"), "5", 5, zero);
    noted(&main("if n > 7 then half(0) else n"), "5", 5, zero);
    silent(&main("if n > 0 then half(n) else 1"), "5");
    let range = format!("{HALF}main(n: Int[-9..0]) → Int ← half(n)\n");
    refused(&range, "-5", 5, "half needs n > 0, which is false here");
    let lengths = "dot(a: Seq Int, b: Seq Int) → Int
  spec
    requires length(a) = length(b)
  ← length(a)
main(n: Int) → Int ← dot([n, 2], [n, 2, 3])\n";
    let what = "dot needs length(a) = length(b), which is false here";
    refused(lengths, "5", 5, what);
    // The names of the function, not those of its caller.
    let swapped = "gap(low: Int, high: Int) → Int
  spec
    requires low < high   # so the gap is positive
  ← high - low
main(n: Int) → Int ←
  (high, low) ← (7, 4)
  gap(high, low) + n\n";
    let what = "gap needs low < high, and low is 7 and high is 4 here";
    refused(swapped, "5", 7, what);
}

#[test]
fn broken_promises() {
    let source = "main(n: Int) → Int\n  spec\n    ensures 1 > 2\n  ← n\n";
    let (taken, found) = check(source);
    let what = "the result of the program breaks `ensures 1 > 2`";
    assert!(
        !taken && found == [format!("3: {ALWAYS}{what}")],
        "{found:?}"
    );
}

#[test]
fn loops_that_do_not_shrink() {
    let never = "the size of the loop never gets smaller";
    let once = "the size of the loop is not smaller in the next round";
    let countdown = |start: &str, step: &str| {
        format!("main(n: Int) → Int ← loopDecreasing({start}, k ↦ k, k ↦ {step})\n")
    };
    refused(&countdown("n", "Continue(k)"), "5", 1, never);
    let up = "if k > 9 then Continue(k + 2) else Continue(k + 1)";
    refused(&countdown("n", up), "5", 1, never);
    let negative = "loopDecreasing initial measure must be nonnegative";
    let down = "if k > n then Continue(k - 1) else Stop(k)";
    refused(&countdown("0 - 1", down), "5", 1, negative);
    let arm = "if k > 5 then Continue(k) else Stop(k)";
    noted(&countdown("n", arm), "3", 1, once);
    let pair = |size: &str, step: &str| {
        format!(
            "main(n: Int) → Int ← loopDecreasing((n, 0), ((a, b)) ↦ {size}, ((a, b)) ↦ if a < 1 then Stop(b) else Continue({step}))\n"
        )
    };
    noted(&pair("a", "(a, b + 1)"), "0", 1, once);
    noted(&pair("5", "(a - 1, b + 1)"), "0", 1, once);
    silent(&pair("a", "(a - 1, b + 1)"), "5");
}

/// What only the first round of a loop knows says nothing about the others.
#[test]
fn later_rounds() {
    let count = |start: &str, step: &str| {
        format!(
            "main(n: Int) → Int ←
  step ← ((a, b)) ↦
    square ← b × b
    if a < 1 then Stop(b)
    else if {step}
    else Continue((a - 1, b + 1))
  loopDecreasing((9, {start}), ((a, b)) ↦ a, step)\n"
        )
    };
    // The first round has 0 for b, and does not divide.
    let quotient = "n = b then Continue((a - 1, b + quotient(4, b)))";
    silent(&count("0", quotient), "5");
    // It has 1 for the square, and does not read.
    let index = "n = b then Continue((a - 1, [7, 8][square - 9]))";
    silent(&count("1", index), "3");
    // This holds in each round.
    let index = "n = b then Continue((a - 1, [7, 8][2]))";
    noted(&count("1", index), "20", 5, "index 2 is out of bounds");
}

/// `tryFold` compares the length of its state like a promise, but no clause says it.
/// `check` once looked for one and crashed.
#[test]
fn a_state_that_changes_its_length() {
    let source = "keep(v: Vec Int _) → Vec Int _ ← v
main(n: Int) → Bool ←
  seed: Vec Int 2 ← [1, 2]
  isOk(tryFold((s, x) ↦ if x > 0 then Ok(keep([1, 2, 3])) else Err(\"no\"), seed, [1]))\n";
    let (taken, found) = check(source);
    let note = "4: note: this always stops the program: shape [3] does not match expected [2]";
    assert!(taken && found == [note], "{found:#?}");
    assert!(!runs(source, "5"));
}

/// Only a result that does not fit stops `sum` and `product`, and `check` says
/// nothing of numbers past 64 bits (bn-2ejx2). So no total on the way counts.
#[test]
fn totals_on_the_way() {
    let max = "toI64(9223372036854775807)";
    let sum = format!("sum([{max}, toI64(1), toI64(0 - 1)])");
    let product = format!("product([{max}, toI64(2), toI64(0)])");
    let floats = "sum([1.0e308, 1.0e308, 0.0 - 1.0e308])";
    let needs = "needs(xs: Seq I64) → Int
  spec
    requires sum(xs) > 0
  ← 1\n";
    for source in [
        format!("main(n: Int) → I64 ← {sum}\n"),
        format!("main(n: Int) → I64 ← {product}\n"),
        format!("main(n: Int) → F64 ← {floats}\n"),
        format!("main(n: Int) → I64 ← if n > 7 then {sum} else {product}\n"),
        format!("main(n: Int) → Seq I64 ← map(x ↦ {sum}, [1, 2])\n"),
        format!("{needs}main(n: Int) → Int ← needs([{max}, toI64(1), toI64(0 - 1)])\n"),
        format!(
            "{needs}main(n: Int) → Seq Int ← map(x ↦ needs([{max}, toI64(1), toI64(0 - 1)]), [1, 2])\n"
        ),
    ] {
        let (taken, found) = check(&source);
        assert!(taken && found.is_empty(), "{source}{found:#?}");
    }
    // An Int has no such limit today.
    silent(
        "main(n: Int) → Int ← sum([9223372036854775807, 1, 0 - 1])\n",
        "5",
    );
}

/// The same for a loop that stands behind a condition itself.
#[test]
fn later_rounds_behind_a_condition() {
    let source = "main(n: Int) → Int ←
  step ← ((a, b)) ↦
    if a < 1 then Stop(b)
    else if n = b then Continue((a - 1, b + quotient(4, b)))
    else Continue((a - 1, b + 1))
  if n > 2 then loopDecreasing((9, 0), ((a, b)) ↦ a, step) else 0\n";
    silent(source, "5");
}

/// The rule is about `main`. Another function may never be called.
#[test]
fn only_main_is_refused() {
    let source = "bad(n: Int) → Int ← quotient(n, 0)\nmain(n: Int) → Int ← n\n";
    let (taken, found) = check(source);
    let note = "1: note: every call of bad stops the program here: division by zero";
    assert!(taken && found == [note], "{found:?}");
    assert!(runs(source, "5"));
    // `main` calls it always. The place is in the function, then comes the call.
    let source = "bad(n: Int) → Int ← quotient(n, 0)\nmain(n: Int) → Int ← bad(n)\n";
    refused(source, "5", 1, "division by zero");
    // The function has its note, so its caller needs none.
    let source =
        "bad(n: Int) → Int ← quotient(n, 0)\nmain(n: Int) → Int ← if n > 7 then bad(n) else n\n";
    let (taken, found) = check(source);
    assert!(taken && found == [note], "{found:?}");
}

/// A `?` leaves the function before the failure, but not the function around it.
#[test]
fn early_returns() {
    let get = "get(n: Int) → Result Int String ← if n > 7 then Ok(n) else Err(\"small\")\n";
    let early =
        format!("{get}main(n: Int) → Result Int String ←\n  x ← get(n)?\n  Ok(quotient(x, 0))\n");
    let (taken, found) = check(&early);
    let note = format!("4: {REACHED}division by zero");
    assert!(taken && found == [note], "{found:?}");
    let held = format!(
        "{get}next(n: Int) → Result Int String ← Ok(get(n)? + 1)
main(n: Int) → Int ←
  x ← next(n)
  if isOk(x) then quotient(1, 0) else quotient(2, 0)\n"
    );
    refused(&held, "5", 5, "every branch here fails");
}

/// What stands behind a task, a `serve` or a wait may never be reached: a request to
/// stop can end the program there. The wait may be in a function that is called, and
/// a `?` may stand between.
#[test]
fn nothing_behind_a_wait_is_refused() {
    let waits = [
        "task.scope(unit ↦ getOr(task.join(task.spawn(unit ↦ 1, [])), 2))",
        "task.bracket(1, x ↦ x, (x, outcome) ↦ printOrFail(\"released\"))",
        "if isOk(readText(9)) then 1 else 2",
    ];
    for wait in waits {
        for (result, body) in [
            ("Int", "  x ← wait(n)\n  quotient(x, 0)"),
            (
                "Result Int String",
                "  x ← wait(n)\n  y ← get(x + n)?\n  Ok(quotient(y, 0))",
            ),
        ] {
            let source = format!(
                "use std.io (printOrFail, readText)
use std.task
get(n: Int) → Result Int String ← if n > 7 then Ok(n) else Err(\"small\")
wait(n: Int) → Int ← {wait}
main(n: Int) → {result} ←
{body}\n"
            );
            let (taken, found) = check(&source);
            assert!(taken && found.len() == 1, "{source}{found:#?}");
            assert!(found[0].contains(REACHED), "{source}{found:#?}");
        }
    }
}

/// `exp` and the like belong to the library of a machine.
#[test]
fn library_results_are_not_known() {
    let source = "use std.math as math\nmain(n: Int) → Int ← if math.exp(0.0) = 1.0 then n else quotient(n, 0)\n";
    noted(source, "5", 2, "division by zero");
}

/// Nor inside a loop whose values are all known.
#[test]
fn library_results_in_loops_are_not_known() {
    let source = "use std.math as math
main(n: Int) → Int ←
  fold((s, x) ↦ if math.exp(x) = 1.0 then quotient(s, 0) else s, 5, [0.0])\n";
    let (taken, found) = check(source);
    let note = format!("3: {REACHED}division by zero");
    assert!(taken && found == [note], "{found:#?}");
}

/// A wait in a function that a `?` can leave: the `?` ends there, the wait does not.
#[test]
fn a_wait_beside_an_early_return() {
    let source = "use std.task
get(n: Int) → Result Int String ← if n > 7 then Ok(n) else Err(\"small\")
wait(n: Int) → Result Int String ←
  x ← get(n)?
  Ok(task.scope(unit ↦ getOr(task.join(task.spawn(unit ↦ x, [])), 2)))
main(n: Int) → Int ←
  x ← wait(n)
  quotient(getOr(x, 1), 0)\n";
    let (taken, found) = check(source);
    let note = format!("8: {REACHED}division by zero");
    assert!(taken && found == [note], "{found:#?}");
}

/// Tests want failures, and `run` and `build` do not refuse.
#[test]
fn only_check_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let source = "use std.test (expectFailure)
main(n: Int) → Int ← n
bad(n: Int) → Int ← quotient(n, 0)

test \"fails\"
  expectFailure(Arithmetic, bad, () ↦ bad(4))
";
    fs::write(dir.path().join("p.tes"), source).unwrap();
    let (code, said) = tessera(dir.path(), &["test", "p.tes"], "");
    assert_eq!(code, Some(0), "{said}");
    fs::write(
        dir.path().join("q.tes"),
        "main(n: Int) → Int ← quotient(n, 0)\n",
    )
    .unwrap();
    let (code, said) = tessera(dir.path(), &["run", "q.tes", "-"], "5");
    assert!(
        code == Some(1) && said.trim() == "division by zero",
        "{said}"
    );
}
