//! `tessera check` looks for inputs that break a scalar contract.
use std::{path::Path, process::Command};

/// Whether `check` accepted `source`, and what it said about each contract.
fn check(source: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.tes"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--no-lean", "main.tes"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    // No contract search may claim a proof.
    assert!(!text.replace("not proved", "").contains("proved"), "{text}");
    let root = format!("{}/", dir.path().canonicalize().unwrap().display());
    (out.status.success(), text.replace(&root, ""))
}

fn function(signature: &str, clauses: &[&str], body: &str) -> String {
    let clauses: String = clauses.iter().map(|c| format!("    {c}\n")).collect();
    format!("pub f{signature}\n  spec\n{clauses}  ← {body}\n")
}

#[track_caller]
fn passes(source: &str, message: &str) {
    let (accepted, text) = check(source);
    assert!(accepted, "{text}");
    assert!(text.lines().any(|line| line.ends_with(message)), "{text}");
}

#[track_caller]
fn fails(source: &str, message: &str) {
    let (accepted, text) = check(source);
    assert!(!accepted, "{text}");
    assert!(text.lines().any(|line| line.ends_with(message)), "{text}");
}

#[test]
fn a_correct_body_is_tested_but_not_called_proved() {
    passes(
        &function("(n) : Int → Int", &["ensures result = n"], "n"),
        "f: no counterexample in 7 inputs; not proved",
    );
}

#[test]
fn a_wrong_body_fails_with_the_input_and_clause() {
    fails(
        &function("(n) : Int → Int", &["ensures result = n"], "n + 1"),
        "main.tes:3: f: refuted: n = 0 returns 1, which breaks `ensures result = n`",
    );
    // Values written in the program are tried too.
    fails(
        &function(
            "(n) : Int → Int",
            &["ensures result = n"],
            "if n = 777 then 0 else n",
        ),
        "f: refuted: n = 777 returns 0, which breaks `ensures result = n`",
    );
}

#[test]
fn contradictory_clauses_fail() {
    fails(
        &function(
            "(n) : Int → Int",
            &["ensures result = n", "ensures result = n + 1"],
            "n",
        ),
        "main.tes:4: f: refuted: n = 0 returns 0, which breaks `ensures result = n + 1`",
    );
    fails(
        &function(
            "(n) : Int → Result Int String",
            &["ensures isOk(result)", "ensures not isOk(result)"],
            "Ok(n)",
        ),
        "main.tes:4: f: refuted: n = 0 returns Ok(0), which breaks `ensures not isOk(result)`",
    );
    fails(
        &function(
            "(b) : Bool → Bool",
            &["requires b", "requires not b", "ensures result"],
            "b",
        ),
        "f: no input satisfies `requires`",
    );
}

#[test]
fn small_types_are_checked_for_every_input() {
    let narrow = |clauses: &[&str], body: &str| function("(n) : Int[0..3] → Int", clauses, body);
    passes(
        &narrow(&["ensures result = n"], "n"),
        "f: checked for all 4 inputs",
    );
    passes(
        &narrow(&["requires n > 1", "ensures result = n"], "n"),
        "f: checked for all 2 inputs that `requires` allows",
    );
    // One failing return in the middle of the range.
    fails(
        &function(
            "(n) : Int[0..200] → Int",
            &["ensures result = n"],
            "if n × n = 10000 then 0 else n",
        ),
        "f: refuted: n = 100 returns 0, which breaks `ensures result = n`",
    );
}

#[test]
fn a_body_that_always_fails_is_not_reported_as_passing() {
    let body = "quotient(n, 0)";
    let clauses = ["ensures result = n"];
    passes(
        &function("(n) : Int → Int", &clauses, body),
        "f: contract not checked: all 7 inputs tried failed before returning, first n = 0 (division by zero)",
    );
    // Every value was tried, so no call can succeed.
    fails(
        &function("(n) : Int[0..3] → Int", &clauses, body),
        "f: every input fails before returning, first n = 0 (division by zero)",
    );
    fails(
        &function(
            "(n) : Int[0..3] → Result Int String",
            &["ensures isOk(result)"],
            "Ok(quotient(n, 0))",
        ),
        "f: every input fails before returning, first n = 0 (division by zero)",
    );
}

#[test]
fn inputs_without_a_verdict_are_counted_separately() {
    for number in ["Int", "I64"] {
        let signature = format!("(n) : {number} → {number}");
        passes(
            &function(&signature, &["ensures result > n"], "n + 1"),
            "f: no counterexample in 6 inputs; not proved; 1 more failed before returning, first n = 9223372036854775807 (integer overflow)",
        );
        passes(
            &function(&signature, &["ensures result + 1 > n"], "n"),
            "f: no counterexample in 6 inputs; not proved; 1 more could not be judged because a clause failed, first n = 9223372036854775807 (integer overflow)",
        );
    }
}

#[test]
fn quantile_can_state_its_bounds() {
    let source = |body: &str| {
        format!(
            "use std.stats (quantile)
least(xs) : Seq F64 → F64 ← sort(xs)[0]
greatest(xs) : Seq F64 → F64 ← sort(xs)[length(xs) - 1]
pub at(xs, p) : Seq F64 × F64 → F64
  spec
    requires length(xs) > 0 and p ≥ 0.0 and p ≤ 1.0
    ensures result ≥ least(xs) and result ≤ greatest(xs)
  ← {body}
"
        )
    };
    let (accepted, text) = check(&source("quantile(xs, p)"));
    assert!(accepted, "{text}");
    assert!(text.contains("at: no counterexample in "), "{text}");
    assert!(text.trim_end().ends_with("inputs; not proved"), "{text}");
    let (accepted, text) = check(&source("quantile(xs, p) + p"));
    assert!(!accepted, "{text}");
    assert!(text.contains("at: refuted: xs = ["), "{text}");
}

#[test]
fn programs_that_cannot_be_tested_say_why() {
    let effect = "use std.io (printOrFail as print)
pub main(n) : Int → Int
  spec
    ensures result = n + 5
  ←
    _ ← print(\"must not run\")
    n
";
    passes(effect, "main: contract not checked: it performs io.stdout");
    assert!(!check(effect).1.contains("must not run"));
    passes(
        &function("(n) : Int → Int", &["requires n > 0"], "n"),
        "f: contract not checked: it has no `ensures` clause to test",
    );
}

#[test]
fn the_search_is_bounded_and_repeatable() {
    let doubling = function(
        "(s) : String → Int",
        &["ensures result ≥ 0"],
        "length(encodeUtf8(iterate(x ↦ f\"{x}{x}\", 60, s)))",
    );
    passes(
        &doubling,
        "f: no counterexample in 1 input; not proved; 5 more took too long",
    );
    let counting = function(
        "(n) : Int → Int",
        &["requires n ≥ 0", "ensures result = n"],
        "iterate(x ↦ x + 1, n, 0)",
    );
    passes(
        &counting,
        "f: no counterexample in 3 inputs; not proved; 1 more took too long",
    );
    assert_eq!(check(&doubling), check(&doubling));
}

#[test]
fn deliberately_wrong_example_contracts_fail() {
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--no-lean", "examples/specs/adequacy.tes"])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
        .output()
        .unwrap();
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(error.contains("adequacy.tes:23: closed: no input satisfies `requires`"));
    assert!(
        error.contains("adequacy.tes:33: conflict: refuted: approved = false returns Ok(false)")
    );
    assert_eq!(error.matches(".tes:").count(), 2, "{error}");
}
