use serde_json::Value;
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const LOOPS: &str = "examples/loop-progress.tes";
const STALLED: &str = "tests/fixtures/machine/zero-progress.tes";
const SEGMENTED: &str = "tests/fixtures/machine/segmented-progress.tes";

fn cli(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn accepts_countdown_and_proves_the_guarded_step() {
    for input in ["0", "3"] {
        assert_eq!(
            success(cli(&["run", LOOPS, "--only", "retries"], input)).trim(),
            "⟨result: 0⟩"
        );
    }
    let rows: Vec<Value> = serde_json::from_str(&success(cli(
        &["obligations", LOOPS, "--only", "retries"],
        "",
    )))
    .unwrap();
    let termination = rows
        .iter()
        .find(|row| row["predicate"] == "loop terminates successfully")
        .unwrap();
    assert_eq!(termination["status"], "proved", "{rows:#?}");
    assert!(termination["site"]["line"].is_number());
    assert_eq!(termination["guards"].as_array().unwrap().len(), 1);
}

#[test]
fn rejects_zero_progress_before_running_another_step() {
    let output = cli(&["run", STALLED], "2");
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("loop measure must decrease and remain nonnegative: 2 → 2"),
        "{error}"
    );
    assert_eq!(success(cli(&["run", STALLED], "0")).trim(), "⟨result: 0⟩");

    let rows: Vec<Value> =
        serde_json::from_str(&success(cli(&["obligations", STALLED], ""))).unwrap();
    for (predicate, status) in [
        ("initial loop measure is nonnegative", "runtime_checked"),
        (
            "loop measure strictly decreases and stays nonnegative",
            "runtime_checked",
        ),
        ("loop terminates successfully", "unresolved"),
    ] {
        assert!(
            rows.iter()
                .any(|row| row["predicate"] == predicate && row["status"] == status),
            "{rows:#?}"
        );
    }
}

#[test]
fn distinguishes_wait_completion_and_exhaustion_and_resumes_with_new_input() {
    for (input, expected) in [
        ("2 0 0", "Err(Advance(0))"),
        ("2 2 0", "Err(Advance(2))"),
        ("2 3 0", r#"Ok(Await(2, "more input"))"#),
        ("3 2 2", "Ok(Finish(3))"),
        ("3 1 3", "Ok(Finish(3))"),
    ] {
        assert_eq!(
            success(cli(&["run", LOOPS], input)).trim(),
            format!("⟨parse: {expected}⟩")
        );
    }
    let rows: Vec<Value> =
        serde_json::from_str(&success(cli(&["obligations", LOOPS], ""))).unwrap();
    assert!(
        rows.iter()
            .any(|row| row["operation"] == "loopFuel" && row["status"] == "unresolved"),
        "{rows:#?}"
    );
}

#[test]
fn checks_measure_and_fuel_boundaries_without_masking_callback_failures() {
    for (entry, input, message) in [
        ("increase", "2", "2 → 3"),
        ("belowZero", "0", "0 → -1"),
        (
            "stopImmediately",
            "-1",
            "initial measure must be nonnegative",
        ),
        ("fuelBeforeFailure", "-1", "budget must be nonnegative"),
        ("fuelBeforeFailure", "1", "overflow"),
        // No fuel: the returned state fails the run before the callback can.
        (
            "fuelBeforeFailure",
            "0",
            "entry returned Err(9223372036854775807)",
        ),
        ("unproved", "1", "overflow"),
    ] {
        let output = cli(&["run", STALLED, "--only", entry], input);
        assert!(!output.status.success(), "{entry} with {input}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(message), "{entry}: {error}");
    }
    let max = "9223372036854775807";
    assert_eq!(
        success(cli(&["run", STALLED, "--only", "stopImmediately"], max)).trim(),
        format!("⟨result: {max}⟩")
    );
    let rows: Vec<Value> = serde_json::from_str(&success(cli(
        &["obligations", STALLED, "--only", "unproved"],
        "",
    )))
    .unwrap();
    assert!(
        rows.iter()
            .any(|row| row["predicate"] == "loop terminates successfully"
                && row["status"] == "unresolved"),
        "{rows:#?}"
    );
}

#[test]
fn a_countdown_proof_requires_initial_nonnegativity() {
    for (entry, status, guard_count) in [
        ("uncheckedInitial", "unresolved", 0),
        ("guardedInitial", "proved", 2),
    ] {
        let rows: Vec<Value> = serde_json::from_str(&success(cli(
            &["obligations", STALLED, "--only", entry],
            "",
        )))
        .unwrap();
        let row = rows
            .iter()
            .find(|row| row["predicate"] == "loop terminates successfully")
            .unwrap();
        assert_eq!(row["status"], status, "{row:#?}");
        assert_eq!(row["guards"].as_array().unwrap().len(), guard_count);
    }
    let rejected = cli(&["run", STALLED, "--only", "uncheckedInitial"], "-1");
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8(rejected.stderr)
            .unwrap()
            .contains("initial measure must be nonnegative")
    );
}

/// The state counts down in each of these, but the size has to be the state.
#[test]
fn a_countdown_with_another_size_is_no_proof() {
    for (size, status, result) in [
        ("k", "proved", Some("0")),
        ("5", "unresolved", None),
        ("n", "unresolved", None),
    ] {
        let (_dir, path) = source(&format!(
            "main(n: Int) → Int ←\n  if n ≥ 0 then loopDecreasing(n, k ↦ {size}, k ↦ if k > 0 then Continue(k - 1) else Stop(k)) else n\n"
        ));
        let rows: Vec<Value> =
            serde_json::from_str(&success(cli(&["obligations", &path], ""))).unwrap();
        let row = rows
            .iter()
            .find(|row| row["predicate"] == "loop terminates successfully")
            .unwrap();
        assert_eq!(row["status"], status, "{size}: {row:#?}");
        let run = cli(&["run", &path], "3");
        assert_eq!(run.status.success(), result.is_some(), "{size}");
    }
}

#[test]
fn nested_fuel_keeps_segment_boundaries() {
    assert_eq!(
        success(cli(&["run", SEGMENTED], "[[[0,2],[],[1,20]]]")).trim(),
        "⟨result: ([0, 2, 2, 4], [10, 10, 11, -7], [10, 10])⟩"
    );
}

#[test]
fn a_stalled_loop_in_a_segment_reports_its_own_first_failure() {
    let rejected = cli(
        &["run", SEGMENTED, "--only", "stalled", "--json"],
        "[[[],[0,2,3]]]",
    );
    assert!(!rejected.status.success());
    let failure: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert_eq!(failure["class"], "precondition", "{failure:#?}");
    assert_eq!(failure["operation"], "loopDecreasing", "{failure:#?}");
    assert_eq!(
        failure["message"],
        "loop measure must decrease and remain nonnegative: 2 → 2"
    );
    assert!(
        failure["declaration"]["file"]
            .as_str()
            .unwrap()
            .ends_with(SEGMENTED)
    );
}

fn source(text: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    std::fs::write(&path, text).unwrap();
    let path = path.to_str().unwrap().to_owned();
    (dir, path)
}

/// What is said to write instead gives the program that it stands for.
#[test]
fn the_form_with_one_number_says_what_to_write() {
    for (before, after, result) in [
        (
            "loopDecreasing(k ↦ if k > 2 then Continue(k - 1) else Stop(k), n + 1)",
            "loopDecreasing(n + 1, n ↦ n, k ↦ if k > 2 then Continue(k - 1) else Stop(k))",
            "2",
        ),
        (
            "loopDecreasing(step, n)",
            "loopDecreasing(n, n ↦ n, step)",
            "0",
        ),
        (
            "n → loopDecreasing(step)",
            "loopDecreasing(n, n ↦ n, step)",
            "0",
        ),
    ] {
        let program = |body: &str| {
            format!(
                "step(k: Int) → Transition Int Int ← if k < 1 then Stop(k) else Continue(k - 1)\n\nmain(n: Int) → Int ← {body}\n"
            )
        };
        let (_dir, path) = source(&program(before));
        let refused = cli(&["check", &path, "--no-lean"], "");
        let text = String::from_utf8(refused.stderr).unwrap();
        assert!(!refused.status.success(), "{before}");
        assert!(text.contains(&format!("write '{after}'")), "{text}");
        let (_dir, path) = source(&program(after));
        assert_eq!(
            success(cli(&["run", &path], "5")).trim(),
            format!("⟨result: {result}⟩")
        );
    }
}

#[test]
fn a_loop_of_another_shape_is_refused_with_the_reason() {
    for (body, why) in [
        (
            "loopDecreasing(n, 5, k ↦ Stop(k))",
            "needs a function for the size",
        ),
        (
            "loopDecreasing(n, k ↦ k, 5)",
            "needs a function for the step",
        ),
        (
            "loopDecreasing(n, k ↦ \"a\", k ↦ Stop(k))",
            "the size of loopDecreasing must be an Int, got String",
        ),
        (
            "loopDecreasing(n, k ↦ k, (a, b) ↦ Stop(a))",
            "the step of loopDecreasing must take one argument",
        ),
        (
            "loopDecreasing(n, (a, b) ↦ a, k ↦ Stop(k))",
            "the size of loopDecreasing must take one argument",
        ),
        (
            "loopDecreasing(n, k ↦ k, k ↦ Continue(\"a\"))",
            "seed has type Int, step returns String",
        ),
        (
            "loopDecreasing(n, k ↦ k, k ↦ k)",
            "must return Continue(state) or Stop(result), got Int",
        ),
    ] {
        let (_dir, path) = source(&format!("main(n: Int) → Int ← {body}\n"));
        let refused = cli(&["check", &path, "--no-lean"], "");
        let text = String::from_utf8(refused.stderr).unwrap();
        assert!(
            !refused.status.success() && text.contains(why),
            "{body}: {text}"
        );
    }
}

/// A size of any state: the start is proved from the type of the size.
#[test]
fn a_size_of_a_pair_is_checked_and_a_length_never_starts_below_zero() {
    for (body, status) in [
        (
            "loopDecreasing(xs, s ↦ length(s), s ↦ if length(s) = 0 then Stop(0) else Continue(slice(1, length(s), s)))",
            "proved",
        ),
        (
            "loopDecreasing((xs, 3), ((_, k)) ↦ k, ((s, k)) ↦ if k = 0 then Stop(0) else Continue((s, k - 1)))",
            "runtime_checked",
        ),
    ] {
        let (_dir, path) = source(&format!("main(xs: Seq Int) → Int ← {body}\n"));
        assert_eq!(
            success(cli(&["run", &path], "[[4,5]]")).trim(),
            "⟨result: 0⟩"
        );
        let rows: Vec<Value> =
            serde_json::from_str(&success(cli(&["obligations", &path], ""))).unwrap();
        let find = |predicate: &str| {
            let row = rows.iter().find(|row| row["predicate"] == predicate);
            row.unwrap_or_else(|| panic!("{rows:#?}"))["status"].clone()
        };
        assert_eq!(
            find("initial loop measure is nonnegative"),
            status,
            "{body}"
        );
        // Nothing proves yet that such a loop ends.
        assert_eq!(find("loop terminates successfully"), "unresolved", "{body}");
    }
}
