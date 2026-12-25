use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tessera::modules::{EffectBindings, EffectGrants, Project, VirtualProvider};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

type Sale = (i64, &'static str, bool);
type Note = (i64, Option<&'static str>);

fn option_text(note: Option<&str>) -> String {
    match note {
        Some(text) => format!("Some({text:?})"),
        None => "None".into(),
    }
}

fn reference_report(sales: &[Sale], notes: &[Note]) -> String {
    let mut selected = Vec::new();
    let mut inner = Vec::new();
    let mut outer = Vec::new();
    let mut totals: Vec<(i64, String)> = Vec::new();
    for &(key, label, active) in sales {
        if !active {
            continue;
        }
        selected.push((key, label));

        // A nested-loop reference deliberately does not use the library's index.
        let outer_start = outer.len();
        for &(other_key, note) in notes {
            if key == other_key {
                let note = option_text(note);
                inner.push(format!("({key}, {label:?}, {note})"));
                outer.push(format!("({key}, {label:?}, Some({note}))"));
            }
        }
        if outer.len() == outer_start {
            outer.push(format!("({key}, {label:?}, None)"));
        }

        if let Some((_, total)) = totals.iter_mut().find(|(prior, _)| *prior == key) {
            total.push('/');
            total.push_str(label);
        } else {
            totals.push((key, format!("/{label}")));
        }
    }
    format!(
        "⟨result: ⟨selected: {selected:?} ∥ inner: [{}] ∥ outer: [{}] ∥ totals: {totals:?}⟩⟩",
        inner.join(", "),
        outer.join(", ")
    )
}

#[test]
fn projection_selection_joins_and_group_folds_match_reference() {
    let linked = Project::load(Path::new(FIXTURES).join("relational-table.tes"))
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut unfused = linked.ordered_plan().unwrap().unwrap();
    unfused.disable_data_optimizations();
    let explanation = plan.explain();
    assert!(explanation.contains("selection pushed into ordered predicate scan"));
    assert!(explanation.contains("prefer dense Int index: minimum 1, width 7"));
    assert!(explanation.contains("rows ≤ L × R"));
    assert!(explanation.contains("rows ≤ L × max(1, R)"));
    assert!(!unfused.explain().contains("prefer dense"));
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);

    let sales_cases: &[&[Sale]] = &[
        &[],
        &[(3, "skip", false)],
        &[(2, "first", true)],
        &[
            (2, "first", true),
            (8, "skip", false),
            (-1, "missing", true),
            (2, "next", true),
            (1, "last", true),
            (2, "next", true),
        ],
        &[(1, "last", true), (2, "next", true), (2, "first", true)],
    ];
    let note_cases: &[&[Note]] = &[
        &[],
        &[(7, Some("unmatched"))],
        &[(2, None)],
        &[
            (2, None),
            (1, Some("one")),
            (2, Some("two")),
            (2, Some("two")),
            (7, Some("unmatched")),
        ],
        &[(2, Some("two")), (1, Some("one")), (2, None)],
    ];
    for sales in sales_cases {
        for notes in note_cases {
            let sales_json: Vec<Value> = sales
                .iter()
                .map(|(key, label, active)| json!({"key": key, "label": label, "active": active}))
                .collect();
            let notes_json: Vec<Value> = notes
                .iter()
                .map(|(key, note)| json!({"key": key, "text": note.map(|text| json!({"some": text}))}))
                .collect();
            let input = json!([sales_json, notes_json]).to_string();
            let (actual, _) = plan.run(&input, false, &mut bindings).unwrap();
            assert_eq!(actual, unfused.run(&input, false, &mut bindings).unwrap().0);
            assert_eq!(actual.trim(), reference_report(sales, notes), "{input}");
        }
    }
}

#[test]
fn predicate_pushdown_preserves_first_failure_and_leaves_shared_or_aligned_masks() {
    let fixture = Path::new(FIXTURES).join("table-optimization-guards.tes");
    let entry = |name: &str| {
        Project::load(&fixture)
            .unwrap()
            .link_entry_with_failure(Some(name), false)
            .unwrap()
    };
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    for (name, optimized) in [("main", true), ("shared", false), ("projected", false)] {
        let linked = entry(name);
        let plan = linked.ordered_plan().unwrap().unwrap();
        let mut disabled = linked.ordered_plan().unwrap().unwrap();
        disabled.disable_data_optimizations();
        let mut strict = linked.ordered_plan().unwrap().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains("selection pushed"));
        assert_eq!(
            plan.explain().contains("selection pushed"),
            optimized,
            "{name}"
        );
        let output = plan.run("[[-1,2,4]]", false, &mut bindings).unwrap();
        assert_eq!(
            disabled.run("[[-1,2,4]]", false, &mut bindings).unwrap(),
            output
        );
        assert_eq!(
            strict.run("[[-1,2,4]]", false, &mut bindings).unwrap(),
            output
        );
        if name == "shared" {
            continue;
        }
        for (input, operation) in [
            ("[[1,0,9223372036854775807]]", "quotient"),
            (
                "[[1,9223372036854775807,0]]",
                if optimized { "add" } else { "quotient" },
            ),
        ] {
            let failure = plan.run(input, false, &mut bindings).unwrap_err();
            assert_eq!(failure.operation.as_deref(), Some(operation));
            assert_eq!(
                failure,
                disabled.run(input, false, &mut bindings).unwrap_err()
            );
            assert_eq!(
                failure,
                strict.run(input, false, &mut bindings).unwrap_err()
            );
        }
    }
}

#[test]
fn invalid_keys_and_stale_masks_are_rejected_even_without_rows() {
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("app");
    for (fixture, expected) in [
        ("table-key-mismatch.tes", "join expects the same key type"),
        ("table-null-key.tes", "Option Int is not a hashable key"),
        ("table-stale-mask.tes", "origin mismatch"),
        ("table-stale-join-mask.tes", "origin mismatch"),
    ] {
        for (command, options) in [
            ("type", &[][..]),
            ("check", &["--no-lean"][..]),
            ("run", &[][..]),
            ("build", &["--backend", "rust"][..]),
        ] {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_tessera"));
            cli.arg(command)
                .arg(Path::new(FIXTURES).join("backends").join(fixture))
                .args(options);
            if command == "build" {
                cli.arg("-o").arg(&binary);
            }
            let output = cli.output().unwrap();
            assert!(!output.status.success(), "{command}: {fixture}");
            assert!(!binary.exists());
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains(expected), "{command}: {fixture}: {error}");
        }
    }
}

/// Workers use the same optimizations as serial code, except that they never
/// start more workers.
#[test]
fn optimizations_inside_workers_match_reference() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(
        &file,
        r#"use std.segmented as segmented
use std.text as text

places() : () → Seq Int ← [0, 1, 2, 3]
large(width) : Int → Seq I64 ← [9223372036854775805, toI64(width)]
nested(width) : Int → Seq (Seq I64) ← [map(toI64, slice(0, width, places())), large(width)]

one(source, width) : String × Int → Result (Int, String, Seq I64) text.Error ←
  lines ← text.split(source, ",")?
  found ← map(line ↦ text.find(line, "b") ≠ None(), lines)
  picked ← map(i ↦ source[i], slice(0, width, places()))
  groups ← segmented.fromNested(nested(width))
  Ok((length(filter(found, lines)), fromRunes(picked), segmented.reduce((a, b) ↦ a + b, 0, groups)))

main(sources, width) : Seq String × Int → Seq (Result (Int, String, Seq I64) text.Error) ←
  parMap(source ↦ one(source, width), sources)
"#,
    )
    .unwrap();
    let linked = Project::load(&file)
        .and_then(|p| p.link_entry(Some("main"), false))
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut plain = linked.scalar_plan().unwrap();
    plain.disable_data_optimizations();
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    for (input, works) in [
        (r#"[["abc,b,,xb", "zzzz", "βb,c"], 2]"#, true),
        (r#"[["abc,b", "zz", "bbbb"], 2]"#, true),
        // The second item is too short, and later the sum overflows.
        (r#"[["abcd", "b", "bbbb"], 2]"#, false),
        (r#"[["abcd", "bbbb"], 3]"#, false),
    ] {
        let fast = plan.run(input, false, &mut bindings);
        assert_eq!(fast.is_ok(), works, "{input}: {fast:?}");
        let slow = plain.run(input, false, &mut bindings);
        assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "{input}");
    }
}
