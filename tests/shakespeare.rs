use serde_json::{Value, json};
use std::process::{Command, Stdio};
use tessera::modules::{EffectBindings, EffectGrants, Project, VirtualProvider};

#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "support/native_shakespeare.rs"]
mod native;

fn run(entry: &str, input: Value) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["run", "examples/shakespeare.tes", "-", "--only", entry])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

#[test]
fn rune_order_split_and_first_missing_rune_follow_the_training_alphabet() {
    assert_eq!(
        run("prepare", json!(["é🙂λé🙂λé🙂λ🙂"])),
        "⟨result: Ok(⟨alphabet: \"éλ🙂\" ∥ train: [0, 2, 1, 0, 2, 1, 0, 2, 1] ∥ validation: [2]⟩)⟩"
    );
    assert_eq!(
        run("prepare", json!(["é🙂λé🙂λé🙂λ🙂中"])),
        "⟨result: Err(UnseenValidation(1))⟩"
    );
    assert_eq!(
        run("prepare", json!(["a\r\nba\r\nba\n"])),
        "⟨result: Ok(⟨alphabet: \"\\n\\rab\" ∥ train: [2, 1, 0, 3, 2, 1, 0, 3, 2] ∥ validation: [0]⟩)⟩"
    );
    for (prompt, expected) in [
        ("λéλ", "Ok([1, 0, 1])"),
        ("λe\u{301}", "Err(UnseenPrompt(1))"),
        ("", "Err(EmptyPrompt())"),
    ] {
        assert_eq!(
            run("encodePrompt", json!(["éλ🙂", prompt])),
            format!("⟨result: {expected}⟩")
        );
    }
    assert_eq!(
        run("verifiedCorpus", json!([[206, 187, 255]])),
        "⟨result: Err(WrongEdition())⟩"
    );
}

#[test]
fn batch_rejects_invalid_starts_before_slicing_and_handles_one_possible_start() {
    let short: Vec<i64> = (0..64).collect();
    let train: Vec<i64> = (0..65).collect();
    let root = json!({"generator": "philox4x32-10/1", "seed": 42, "path": []});
    for (entry, data, expected) in [
        (
            "batchFromOffsets",
            json!([short, [0, 0, 0, 0]]),
            "ShortTraining()",
        ),
        (
            "batchFromOffsets",
            json!([train, [0, 0, 0]]),
            "WrongRowCount()",
        ),
        (
            "batchFromOffsets",
            json!([train, [0, 1, -1, 0]]),
            "InvalidOffset(1)",
        ),
        (
            "batchFromOffsets",
            json!([train, [-1, 0, 0, 0]]),
            "InvalidOffset(-1)",
        ),
        ("batchAt", json!([short, root, 0]), "ShortTraining()"),
        ("batchAt", json!([train, root, -1]), "NegativeStep()"),
    ] {
        assert_eq!(run(entry, data), format!("⟨result: Err({expected})⟩"));
    }
    let row = format!(
        "⟨tokens: {:?} ∥ labels: {:?} ∥ positions: {:?}⟩",
        &train[..64],
        &train[1..],
        &train[..64]
    );
    let rows = [row.as_str(); 4].join(", ");
    let expected = format!("⟨result: Ok(⟨offsets: [0, 0, 0, 0] ∥ rows: [{rows}]⟩)⟩");
    assert_eq!(
        run("batchFromOffsets", json!([train, [0, 0, 0, 0]])),
        expected
    );
    assert_eq!(run("batchAt", json!([train, root, i64::MAX])), expected);
}

#[test]
fn bounded_corpus_loading_distinguishes_read_errors_from_edition_errors() {
    let linked = Project::load("examples/shakespeare.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = VirtualProvider::default()
        .with_file("short", "not the pinned edition")
        .with_file("denied", "not accessible")
        .with_file_bytes("oversize", vec![b'a'; 1_115_395]);
    let grants = EffectGrants::default()
        .read("short")
        .read("missing")
        .read("oversize");
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let root = json!({"generator": "philox4x32-10/1", "seed": 42, "path": []});
    for (name, error) in [
        ("short", "WrongEdition()"),
        ("missing", "Read(NotFound)"),
        ("oversize", "Read(LimitExceeded)"),
        ("denied", "Read(Denied)"),
    ] {
        let input = json!([name, "ROMEO:\n", root, 0]).to_string();
        let (output, _) = plan.run(&input, false, &mut bindings).unwrap();
        assert_eq!(output, format!("⟨result: Err({error})⟩"));
    }
}
