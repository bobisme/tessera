//! `F64` is the only name of the binary64 type (bn-3w3gm). The old names are
//! refused with their replacement, and data written with them is still read.
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tessera::{
    durable::{Schema, State},
    modules::Project,
};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn real_is_refused_as_a_type_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("input"), "1").unwrap();
    for source in [
        "main(xs) : Vec Int n → Real ← sum xs ÷ length xs\n",
        "main(xs) : Array Real [n] → Array Real [n] ← xs\n",
        "main(x) : Int → Real ← x ÷ 2\n",
        "main(x: Int) → Seq (Option Real) ← []\n",
        "pub type Reading ← ⟨value: Real⟩\n  codec 1\nmain(x) : Int → Int ← x\n",
        "type Real ← ⟨value: Int⟩\nmain(x) : Int → Int ← x\n",
    ] {
        fs::write(dir.join("main.tes"), source).unwrap();
        for args in [&["run", "main.tes", "input"][..], &["check", "main.tes"]] {
            let (ok, out, error) = tessera(dir, args);
            assert!(
                !ok && format!("{out}{error}").contains(
                    "use F64 instead of Real; the name Real is reserved for exact real numbers in specs"
                ),
                "{args:?} {source}\n{out}{error}"
            );
        }
    }
    // `run` leaves tests out, and `test` refuses this.
    fs::write(
        dir.join("main.tes"),
        "f(x) : Int → Int ← x\nproperty \"p\"\n  for y : Real\n    assert y = y\n",
    )
    .unwrap();
    let (ok, out, error) = tessera(dir, &["test", "main.tes"]);
    assert!(
        !ok && format!("{out}{error}").contains("use F64 instead of Real"),
        "{out}{error}"
    );
    // A label is not a type.
    fs::write(
        dir.join("main.tes"),
        "main(x) : Int → ⟨Real: F64⟩ ← ⟨Real: toF64(x)⟩\n",
    )
    .unwrap();
    let (ok, out, error) = tessera(dir, &["run", "main.tes", "input"]);
    assert!(ok && out.contains("Real: 1"), "{out}{error}");
}

#[test]
fn old_function_names_are_refused_with_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("input"), "1").unwrap();
    for (source, new) in [
        ("main(x) : Int → F64 ← toReal(x)\n", "'toF64'"),
        (
            "use std.text (parseReal)\nmain(x) : Int → Int ← x\n",
            "'parseF64'",
        ),
        (
            "use std.text as t\nmain(x) : Int → Bool ← t.parseReal(\"1\") = None\n",
            "'parseF64'",
        ),
        (
            "use std.random (uniformReal)\nmain(x) : Int → Int ← x\n",
            "'uniformF64'",
        ),
        (
            "use std.random (uniformRealAt)\nmain(x) : Int → Int ← x\n",
            "'uniformF64At'",
        ),
        (
            "use std.math (moduloReal)\nmain(x) : Int → Int ← x\n",
            "'moduloF64'",
        ),
        (
            "use std.math (remainderReal)\nmain(x) : Int → Int ← x\n",
            "'remainderF64'",
        ),
        (
            "use std.json (decimalReal)\nmain(x) : Int → Int ← x\n",
            "'decimalF64'",
        ),
    ] {
        fs::write(dir.join("main.tes"), source).unwrap();
        let (ok, out, error) = tessera(dir, &["run", "main.tes", "input"]);
        assert!(!ok && error.contains(new), "{source}\n{out}{error}");
    }
}

#[test]
fn migrate_rewrites_an_old_package() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let app = dir.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(app.join("tests")).unwrap();
    let write = |file: &str, text: &str| fs::write(app.join(file), text).unwrap();
    write(
        "tessera.toml",
        "[package]\nname = \"app\"\nversion = \"1.0.0\"\n",
    );
    write(
        "src/lib.tes",
        "use std.text as text\n\n# A Real from parseReal.\npub half(x: Int) → Real ← toReal(x) ÷ 2.0\n\npub read(s: String) → Bool ← text.parseReal(s) = Ok(toReal(1))\n",
    );
    write(
        "tests/checks.tes",
        "use package (half, read)\n\ntest \"Real\"\n  assert half(3) = 1.5\n  assert read(\"1\")\n",
    );
    let args = ["migrate", "app", "--to", "1"];
    let (ok, patch, error) = tessera(dir, &args);
    assert!(ok, "{error}");
    fs::write(dir.join("edition.patch"), &patch).unwrap();
    let (ok, _, error) = tessera(
        dir,
        &["migrate", "app", "--to", "1", "--verify", "edition.patch"],
    );
    assert!(ok, "{error}");
    let applied = Command::new("git")
        .current_dir(&app)
        .args(["apply", "../edition.patch"])
        .output()
        .unwrap();
    assert!(applied.status.success(), "{applied:?}\n{patch}");
    let library = fs::read_to_string(app.join("src/lib.tes")).unwrap();
    assert!(
        library.contains("# A Real from parseReal.")
            && library.contains("half(x: Int) → F64 ← toF64(x) ÷ 2.0")
            && library.contains("Bool ← text.parseF64(s) = Ok(toF64(1))"),
        "{library}"
    );
    let (ok, out, error) = tessera(dir, &["test", "app"]);
    assert!(ok, "{out}{error}");

    // Its own Real is not binary64, so nothing is guessed.
    write(
        "src/lib.tes",
        "type Kind ← Real | Whole\npub f(x: Int) → Bool ← x = 1\n",
    );
    write(
        "tests/checks.tes",
        "use package (f)\ntest \"f\"\n  assert f(1)\n",
    );
    let (ok, out, error) = tessera(dir, &args);
    assert!(
        !ok && out.is_empty() && error.contains("use F64 instead of Real"),
        "{out}{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_trace_from_before_the_rename_is_read() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.json");
    let text = include_str!("fixtures/trace-before-f64.json");
    assert!(text.contains(r#""ty":"real""#));
    fs::write(&path, text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let (ok, out, error) = tessera(dir.path(), &["trace", "check", "old.json"]);
    assert!(
        ok && out.contains("\"complete\": true") && out.contains("\"observed_events\": 4"),
        "{out}{error}"
    );
}

#[test]
fn a_frame_schema_from_before_the_rename_reads_the_same_bits() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "use std.time (sleep, nanoseconds)\n\nmain(x) : F64 → F64 ←\n  kept ← x × 2.0\n  pause ← sleep(nanoseconds(5))\n  kept + 1.0\n",
    )
    .unwrap();
    let plan = Project::load(entry)
        .unwrap()
        .link()
        .unwrap()
        .scalar_plan()
        .unwrap()
        .durable_plan("w", 1)
        .unwrap();
    let schema = plan.schema();
    let new = serde_json::to_string(schema).unwrap();
    assert!(new.contains(r#"{"type":"f64"}"#), "{new}");
    let old = new.replace(r#"{"type":"f64"}"#, r#"{"type":"real"}"#);
    let identity = format!(
        "{}:{}",
        tessera::durable::FORMAT,
        blake3::hash(old.as_bytes()).to_hex()
    );
    let before = Schema::from_compiled_manifest(old.as_bytes(), &identity).unwrap();
    let slots = schema.continuations()["pause"]
        .fields()
        .keys()
        .map(|name| (name.clone(), json!(0.1)))
        .collect();
    let state = State {
        suspension: "pause".into(),
        slots,
    };
    let frame = before.encode(&state).unwrap();
    assert_eq!(before.decode(&frame).unwrap(), state);
    // A frame of the old build is not read by the new one without a migration.
    assert!(schema.decode(&frame).is_err());
}
