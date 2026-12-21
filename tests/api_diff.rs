use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn package(root: &Path, name: &str, version: &str, deps: &str, source: &str) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("tessera.toml"),
        format!("[package]\nname='{name}'\nversion='{version}'\n[dependencies]\n{deps}\n"),
    )
    .unwrap();
    fs::write(dir.join("src/lib.tes"), source).unwrap();
}

fn diff(root: &Path, args: &[&str]) -> Vec<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .arg("api-diff")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!report.to_string().contains(root.to_str().unwrap()));
    report["changes"].as_array().unwrap().clone()
}

#[test]
fn removing_a_suspension_constraint_changes_the_public_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "pub identity(x) : Int → Int\n  noSuspend\n  ← x\n";
    package(root, "old", "1.0.0", "", source);
    package(
        root,
        "new",
        "1.0.1",
        "",
        &source.replace("  noSuspend\n", ""),
    );
    let changes = diff(root, &["old", "new"]);
    assert!(
        changes
            .iter()
            .any(|c| c["aspect"] == "no_suspend" && c["risk"] == "potentially_breaking")
    );
}

#[test]
fn ignores_version_labels_docs_and_formatting_but_checks_expanded_types() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "pub type Pair ← ⟨x: F32 ∥ y: F32⟩\npub identity(p) : Pair → Pair ← p\n";
    package(root, "old", "1.0.0", "", source);
    package(
        root,
        "new",
        "2.0.0",
        "",
        &format!("## A pair.\n{}", source.replace("x: ", "x:  ")),
    );
    assert!(diff(root, &["old", "new"]).is_empty());
    package(
        root,
        "new",
        "1.0.0",
        "",
        &source.replace("x: F32 ∥ y: F32", "y: Real ∥ x: Real"),
    );
    let changes = diff(root, &["old", "new"]);
    for name in ["Pair", "identity"] {
        for aspect in ["field_order", "precision", "signature"] {
            assert!(
                changes
                    .iter()
                    .any(|c| c["name"] == name && c["aspect"] == aspect),
                "{changes:?}"
            );
        }
    }
}

#[test]
fn reviews_codec_versions_and_nested_wire_fields_through_reexports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let model = "\
pub type Fields ← ⟨last: Int ∥ first: Bool⟩
pub type Row ← ⟨id: Int ∥ fields: Fields⟩
  codec 1
";
    let write_model = |name: &str, package_version, source: &str| {
        package(
            root,
            name,
            package_version,
            "",
            "pub use model (Row as Event)\n",
        );
        fs::write(root.join(name).join("src/model.tes"), source).unwrap();
    };
    write_model("old", "1.0.0", model);
    write_model(
        "new",
        "2.0.0",
        &format!(
            "## Shifted declarations.\n{}",
            model.replace("Fields", "Members")
        ),
    );
    assert!(diff(root, &["old", "new"]).is_empty());

    write_model("new", "1.0.0", &model.replace("codec 1", "codec 2"));
    package(
        root,
        "app",
        "1.0.0",
        "dep={path='../old'}",
        "use dep (Event as Incoming)\nread(x) : Incoming → Incoming ← x\n",
    );
    let changes = diff(root, &["old", "new", "--consumer", "app"]);
    assert_eq!(changes.len(), 1, "{changes:?}");
    let change = &changes[0];
    assert_eq!(change["name"], "Event");
    assert_eq!(change["aspect"], "codec_version");
    assert_eq!(change["risk"], "potentially_breaking");
    assert_eq!(change["before"], serde_json::json!(["1"]));
    assert_eq!(change["after"], serde_json::json!(["2"]));
    assert!(change["sites"].as_array().unwrap().iter().any(|site| {
        site["kind"] == "reference" && site["file"] == "src/lib.tes" && site["line"] == 2
    }));

    for fields in ["first: Bool ∥ last: Int", "tail: Int ∥ first: Bool"] {
        write_model(
            "new",
            "1.0.0",
            &model.replace("last: Int ∥ first: Bool", fields),
        );
        let changes = diff(root, &["old", "new"]);
        let change = changes
            .iter()
            .find(|c| c["aspect"] == "codec_layout")
            .unwrap();
        assert_eq!(change["name"], "Event");
        assert_eq!(change["risk"], "potentially_breaking");
        assert_eq!(
            change["before"],
            serde_json::json!(["⟨id: Int ∥ fields: ⟨last: Int ∥ first: Bool⟩⟩"])
        );
        assert_eq!(
            change["after"],
            serde_json::json!([format!("⟨id: Int ∥ fields: ⟨{fields}⟩⟩")])
        );
        assert!(!changes.iter().any(|c| c["aspect"] == "codec_version"));
    }

    write_model("new", "1.0.0", &model.replace("  codec 1\n", ""));
    for (from, to, risk, absent) in [
        ("old", "new", "potentially_breaking", "after"),
        ("new", "old", "added", "before"),
    ] {
        let changes = diff(root, &[from, to]);
        assert_eq!(changes.len(), 3, "{changes:?}");
        for change in changes {
            assert_eq!(change["name"], "Event");
            assert_eq!(change["risk"], risk);
            assert_eq!(change[absent], serde_json::json!([]));
        }
    }
}

#[test]
fn finds_wildcard_collision_and_renamed_call_at_consumer_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(root, "old", "1.0.0", "", "pub total(xs) ← sum xs\n");
    package(root, "new", "1.0.0", "", "pub local(xs) ← length xs\n");
    package(
        root,
        "app",
        "1.0.0",
        "dep={path='../old'}",
        "use dep (*)\nuse dep (total as measure)\nlocal(xs) ← measure xs\n",
    );
    let changes = diff(root, &["old", "new", "--consumer", "app"]);
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["risk"], "potentially_breaking");
    assert_eq!(changes[0]["sites"][0]["kind"], "wildcard_collision");
    assert_eq!(changes[0]["sites"][0]["line"], 1);
    assert_eq!(changes[1]["aspect"], "removed");
    assert!(
        changes[1]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["line"] == 3 && s["kind"] == "reference")
    );
}

#[test]
fn tracks_promises_and_authority_without_claiming_proof() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = "pub f(xs)\n  spec\n    requires length xs > 0\n    ensures result nondecreasing\n  ← sort xs\npub emit(x) ← x\n";
    let new = "use std.io (printOrFail as print)\npub f(xs)\n  spec\n    ensures result nondecreasing\n    ensures result permutation-of xs\n  ← sort xs\npub emit(x) ← print(x)\n";
    package(root, "old", "1.0.0", "", old);
    package(root, "new", "1.0.0", "", new);
    let changes = diff(root, &["old", "new"]);
    for aspect in ["requires", "ensures"] {
        assert!(
            changes
                .iter()
                .any(|c| c["aspect"] == aspect && c["evidence_required"] == true),
            "{changes:?}"
        );
    }
    assert!(
        changes
            .iter()
            .any(|c| c["aspect"] == "effects" && c["risk"] == "potentially_breaking")
    );
}

#[test]
fn tracks_added_and_removed_cases_in_resolved_consumer_matches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = "pub type Decision ← Accept(Int) | Decline\n";
    package(root, "old", "1.0.0", "", old);
    package(root, "other", "1.0.0", "", old);
    package(
        root,
        "new",
        "2.0.0",
        "",
        "pub type Decision ← Accept(Int) | Pending(Bool)\n",
    );
    package(
        root,
        "app",
        "1.0.0",
        "dep={path='../old'}\nother={path='../other'}",
        "\
use bridge (Approval as Choice, Yes as Used, No)
use other as unrelated
strict(x) : Choice → Int ←
  match (true, x)
    (_, Used(n)) → n
    (_, No) → 0
fallback(x) : Choice → Int ← match x
  Used(n) if n > 0 → n
  No → 0
  _ → -1
unrelatedMatch(x) : unrelated.Decision → Int ←
  match x
    unrelated.Accept(n) → n
    unrelated.Decline → 0
",
    );
    fs::write(
        root.join("app/src/bridge.tes"),
        "pub use dep (Decision as Approval, Accept as Yes, Decline as No)\n",
    )
    .unwrap();
    let changes = diff(root, &["old", "new", "--consumer", "app"]);
    let decision = changes
        .iter()
        .find(|c| c["name"] == "Decision" && c["aspect"] == "cases")
        .unwrap();
    let match_sites = decision["sites"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["kind"].as_str().unwrap().starts_with("match_"))
        .map(|s| {
            (
                s["file"].as_str().unwrap(),
                s["line"].as_u64().unwrap(),
                s["byte_column"].as_u64().unwrap(),
                s["kind"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        match_sites,
        [
            ("src/lib.tes", 4, 3, "match_non_exhaustive"),
            ("src/lib.tes", 6, 5, "match_removed_case"),
            ("src/lib.tes", 9, 3, "match_removed_case"),
        ]
    );
    assert!(
        changes
            .iter()
            .any(|c| c["name"] == "Decline" && c["aspect"] == "removed")
    );
    assert!(
        changes
            .iter()
            .any(|c| c["name"] == "Pending" && c["aspect"] == "added")
    );
}

#[test]
fn compares_resolved_constructor_payloads_and_keeps_opaque_cases_private() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = "\
pub type Cell ← Cell(Int)
pub type Link ← Cell
pub type Tree ← Node(Seq Link) | Empty
pub opaque type Token ← HiddenToken(Int)
";
    let new = "\
pub type Cell ← Cell( Int )
pub type Link ← Cell
pub type Tree ← Node( Seq Cell ) | Empty
pub opaque type Token ← OtherSecret(Bool)
";
    package(root, "old", "1.0.0", "", old);
    package(root, "new", "2.0.0", "", new);
    assert!(diff(root, &["old", "new"]).is_empty());
    package(
        root,
        "new",
        "2.0.0",
        "",
        &new.replace("Node( Seq Cell )", "Node( Bool )"),
    );
    let changes = diff(root, &["old", "new"]);
    for (name, aspect) in [("Tree", "cases"), ("Node", "payload")] {
        assert!(
            changes
                .iter()
                .any(|c| c["name"] == name && c["aspect"] == aspect)
        );
    }
    assert!(changes.iter().all(|c| c["name"] != "Token"));
}

#[test]
fn reports_an_arm_that_case_removal_makes_unreachable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(root, "old", "1.0.0", "", "pub type Flag ← On | Off\n");
    package(root, "new", "2.0.0", "", "pub type Flag ← On()\n");
    package(
        root,
        "app",
        "1.0.0",
        "dep={path='../old'}",
        "\
use dep (Flag, On)
classify(x) : Flag → Int ←
  match x
    On → 1
    _ → 0
",
    );
    let changes = diff(root, &["old", "new", "--consumer", "app"]);
    let flag = changes
        .iter()
        .find(|c| c["name"] == "Flag" && c["aspect"] == "cases")
        .unwrap();
    assert!(flag["sites"].as_array().unwrap().iter().any(|site| {
        site["kind"] == "match_unreachable_arm" && site["line"] == 5 && site["byte_column"] == 5
    }));
}

#[test]
fn compares_the_constructor_behind_a_reexport() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (package_name, case) in [("old", "Accept"), ("new", "Decline")] {
        package(
            root,
            package_name,
            "1.0.0",
            "",
            &format!("pub use decision ({case} as Default)\n"),
        );
        fs::write(
            root.join(package_name).join("src/decision.tes"),
            "pub type Decision ← Accept(Int) | Decline(Int)\n",
        )
        .unwrap();
    }
    let changes = diff(root, &["old", "new"]);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["name"], "Default");
    assert_eq!(changes[0]["aspect"], "case");
    assert_eq!(changes[0]["before"], serde_json::json!(["Accept"]));
    assert_eq!(changes[0]["after"], serde_json::json!(["Decline"]));
}
