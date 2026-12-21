use serde_json::{Value, json};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
use tessera::modules::{EffectBindings, EffectGrants, Project, VirtualProvider};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(source: &str, input: Value) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(fixture(source))
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{input}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}

fn error(start: usize, end: usize, code: &str, expected: &str, committed: bool) -> String {
    format!(
        "Err(⟨span: ⟨start: {start} ∥ end: {end}⟩ ∥ code: {code:?} ∥ expected: [{expected}] ∥ committed: {committed}⟩)"
    )
}

#[test]
fn stream_fixture_links_and_runs_in_process() {
    let linked = Project::load(fixture("backends/parse-stream.tes"))
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let (output, _) = plan
        .run("[[[110,111,195],[],[169]]]", false, &mut bindings)
        .unwrap();
    assert_eq!(
        output,
        "⟨result: Ok(⟨value: ([110, 111], [⟨value: [195, 169] ∥ span: ⟨start: 2 ∥ end: 4⟩⟩]) ∥ span: ⟨start: 0 ∥ end: 4⟩⟩)⟩",
    );
}

#[test]
fn typed_values_and_absolute_spans_survive_every_split() {
    let source = "backends/parse-stream.tes";
    let input = "yeséé".as_bytes();
    let expected = "⟨result: Ok(⟨value: ([121, 101, 115], [⟨value: [195, 169] ∥ span: ⟨start: 3 ∥ end: 5⟩⟩, ⟨value: [195, 169] ∥ span: ⟨start: 5 ∥ end: 7⟩⟩]) ∥ span: ⟨start: 0 ∥ end: 7⟩⟩)⟩";
    for split in 0..=input.len() {
        let (left, right) = input.split_at(split);
        assert_eq!(
            run(source, json!([[left, [], right]])),
            expected,
            "split at {split}"
        );
    }
    assert_eq!(
        run(source, json!([input.chunks(1).collect::<Vec<_>>()])),
        expected
    );
    assert!(run(source, json!([["noé".as_bytes()]])).starts_with(
        "⟨result: Ok(⟨value: ([110, 111], [⟨value: [195, 169] ∥ span: ⟨start: 2 ∥ end: 4⟩⟩])"
    ));
    let at_limit = format!("no{}", "é".repeat(8));
    assert!(run(source, json!([[at_limit.as_bytes()]])).contains("end: 18⟩⟩)⟩"));
    let above_limit = format!("{at_limit}é");
    assert_eq!(
        run(source, json!([[above_limit.as_bytes()]])),
        format!(
            "⟨result: {}⟩",
            error(18, 19, "mismatch", r#""end of input""#, true)
        ),
    );
}

#[test]
fn mismatches_distinguish_attempts_commitment_and_eof() {
    let source = "backends/parse-stream.tes";
    for (input, expected) in [
        (
            b"?".as_slice(),
            error(0, 1, "mismatch", r#""yes", "no""#, false),
        ),
        (b"ye?", error(2, 3, "mismatch", r#""yes""#, true)),
        (b"ye", error(2, 2, "unexpectedEnd", r#""yes""#, true)),
        (b"no", error(2, 2, "unexpectedEnd", r#""é""#, true)),
        (b"no\xc3", error(3, 3, "unexpectedEnd", r#""é""#, true)),
        (b"no\xc3?", error(3, 4, "mismatch", r#""é""#, true)),
        (
            "noé!".as_bytes(),
            error(4, 5, "mismatch", r#""end of input""#, true),
        ),
    ] {
        for split in 0..=input.len() {
            let (left, right) = input.split_at(split);
            assert_eq!(
                run(source, json!([[left, [], right]])),
                format!("⟨result: {expected}⟩"),
                "input {input:?} split at {split}",
            );
        }
    }
}

#[test]
fn lookahead_keeps_the_byte_and_terminal_sessions_are_stable() {
    let source = "parse-lookahead.tes";
    let matched =
        "Ok(⟨value: ⟨value: 55 ∥ span: ⟨start: 0 ∥ end: 0⟩⟩ ∥ span: ⟨start: 0 ∥ end: 1⟩⟩)";
    assert_eq!(
        run(source, json!([[], [55]])),
        format!("⟨before: None, after: {matched}⟩"),
    );
    assert_eq!(
        run(source, json!([[55], [120]])),
        format!("⟨before: Some({matched}), after: {matched}⟩"),
    );
    assert_eq!(
        run(source, json!([[], []])),
        format!(
            "⟨before: None, after: {}⟩",
            error(0, 0, "unexpectedEnd", r#""digit""#, false)
        ),
    );
}

#[test]
fn repetition_can_restart_on_lookahead_without_losing_the_byte() {
    let input = json!([[[97], [], [55, 56]]]);
    assert_eq!(
        run("parse-repeat-lookahead.tes", input),
        "⟨result: Ok(⟨value: [⟨value: 55 ∥ span: ⟨start: 0 ∥ end: 1⟩⟩, ⟨value: 55 ∥ span: ⟨start: 1 ∥ end: 2⟩⟩] ∥ span: ⟨start: 0 ∥ end: 2⟩⟩)⟩",
    );
}

#[test]
fn empty_repetition_fails_without_waiting_for_a_byte_to_advance() {
    let source = "backends/parse-no-progress.tes";
    for chunk in [json!([]), json!([55])] {
        assert_eq!(
            run(source, json!([chunk, 0, 9])),
            format!("⟨result: {}⟩", error(0, 0, "noProgress", "", true)),
        );
    }
    assert_eq!(
        run(source, json!([[55], 2, 1])),
        format!("⟨result: {}⟩", error(0, 0, "invalidBounds", "", true)),
    );
    assert_eq!(
        run(source, json!([[55], 0, 0])),
        "⟨result: Ok(⟨value: [] ∥ span: ⟨start: 0 ∥ end: 0⟩⟩)⟩",
    );
}

#[test]
fn alternatives_reject_incompatible_result_types() {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("type")
        .arg(fixture("backends/parse-type-error.tes"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostic.contains("Int") && diagnostic.contains("String"),
        "{diagnostic}"
    );
}

#[test]
fn fixed_frames_match_reference_and_generated_round_trips() {
    let linked = Project::load(fixture("backends/parse-frame.tes"))
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);

    // Generate binary payloads and vary each segment independently, including
    // the empty document. Check every point of truncation and literal mutation.
    for prefix in [b"".as_slice(), b"\xc3\xa9"] {
        for suffix in [b"".as_slice(), b"\0\xff"] {
            for width in [0, 1, 2, 17] {
                let payload: Vec<u8> = (0..width).map(|n| (255 - n * 71) as u8).collect();
                let wire = [prefix, &payload, suffix].concat();
                let format = json!({"prefix": prefix, "payloadWidth": width, "suffix": suffix});
                let limit = wire.len() + 1;
                let check = |bindings: &mut EffectBindings<'_>, source: &[u8], parsed: String| {
                    let input = json!([format, limit, payload, source]).to_string();
                    let (report, _) = plan.run(&input, false, bindings).unwrap();
                    assert_eq!(
                        report,
                        format!(
                            "⟨wire: Ok({wire:?}), fused: {parsed}, reference: {parsed}, obligation: Ok(true)⟩"
                        ),
                        "{input}"
                    );
                };
                check(
                    &mut bindings,
                    &wire,
                    format!(
                        "Ok(⟨value: {payload:?} ∥ span: ⟨start: 0 ∥ end: {}⟩⟩)",
                        wire.len()
                    ),
                );
                for at in 0..wire.len() {
                    let label = if at < prefix.len() {
                        r#""prefix""#
                    } else if at < prefix.len() + payload.len() {
                        r#""payload byte""#
                    } else {
                        r#""suffix""#
                    };
                    check(
                        &mut bindings,
                        &wire[..at],
                        error(at, at, "unexpectedEnd", label, at > 0),
                    );
                    if label != r#""payload byte""# {
                        let mut changed = wire.clone();
                        changed[at] ^= 1;
                        check(
                            &mut bindings,
                            &changed,
                            error(at, at + 1, "mismatch", label, at > 0),
                        );
                    }
                }
                let mut trailing = wire.clone();
                trailing.push(0);
                check(
                    &mut bindings,
                    &trailing,
                    error(
                        wire.len(),
                        limit,
                        "mismatch",
                        r#""end of input""#,
                        !wire.is_empty(),
                    ),
                );
            }
        }
    }
}

#[test]
fn fixed_frame_limits_and_error_priority_are_checked() {
    let source = "backends/parse-frame-invalid.tes";
    let bad_payload = error(0, 0, "invalidPayloadLength", "", true);
    let wire = [60, 91, 0, 255, 93, 62];
    for (input, parsed, obligation) in [
        (
            json!([[60, 91, 0, 255, 93, 33], [255], 6]),
            error(5, 6, "mismatch", r#""suffix""#, true),
            bad_payload.clone(),
        ),
        (
            json!([[33, 91, 0, 255, 93, 62, 0], [255], 6]),
            error(6, 7, "capacityExceeded", "", true),
            bad_payload,
        ),
        (
            json!([wire, [0, 255], 5]),
            error(0, 0, "capacityExceeded", "", true),
            error(0, 0, "capacityExceeded", "", true),
        ),
        (
            json!([wire, [0, 255], -1]),
            error(0, 0, "invalidCapacity", "", true),
            error(0, 0, "invalidCapacity", "", true),
        ),
    ] {
        assert_eq!(
            run(source, input),
            format!("⟨fused: {parsed}, reference: {parsed}, obligation: {obligation}⟩")
        );
    }
    for (width, limit, code) in [
        (-1, -1, "invalidCapacity"),
        (-1, 0, "invalidBounds"),
        (i64::MAX, i64::MAX, "capacityExceeded"),
    ] {
        let outcome = error(0, 0, code, "", true);
        assert_eq!(
            run(
                "backends/parse-frame.tes",
                json!([{"prefix": [60], "payloadWidth": width, "suffix": [62]}, limit, [], []]),
            ),
            format!(
                "⟨wire: {outcome}, fused: {outcome}, reference: {outcome}, obligation: {outcome}⟩"
            )
        );
    }
    let parse_error = error(0, 0, "unexpectedEnd", r#""payload byte""#, false);
    let print_error = error(0, 0, "invalidPayloadLength", "", true);
    assert_eq!(
        run(
            "backends/parse-frame.tes",
            json!([{"prefix": [], "payloadWidth": i64::MAX, "suffix": []}, i64::MAX, [], []]),
        ),
        format!(
            "⟨wire: {print_error}, fused: {parse_error}, reference: {parse_error}, obligation: {print_error}⟩"
        )
    );
}
