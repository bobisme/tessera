#[path = "support/builds.rs"]
mod builds;

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/opaque_variants"
);

fn cli(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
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
    let output = child.wait_with_output().unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

#[test]
fn parameterized_types_cross_reexports_and_keep_constructor_validation() {
    let dir = Path::new(FIXTURES);
    for (input, result) in [
        ("1", "Ok(1)"),
        ("65535", "Ok(65535)"),
        ("0", "Err(\"port out of range\")"),
        ("65536", "Err(\"port out of range\")"),
    ] {
        let output = cli(dir, &["run", "main.tes"], input).unwrap();
        assert_eq!(
            output.trim(),
            format!(
                "⟨result: (125, 25, 9, Some(\"hello\"), (Some(7), Some(\"seven\"), None), {result})⟩"
            )
        );
    }
    cli(dir, &["check", "main.tes", "--no-lean"], "").unwrap();
    let exports = cli(dir, &["exports", "api.tes", "--expanded"], "").unwrap();
    assert!(exports.contains("opaque type Cash[currency]"), "{exports}");
    assert!(
        !exports.contains("CheckedPort") && !exports.contains("Cents"),
        "{exports}"
    );
    let output = cli(dir, &["inspect", "main.tes"], "1").unwrap_err();
    assert!(output.contains("inspection is unavailable"), "{output}");
    cli(
        dir,
        &["fmt", "--check", "domains.tes", "api.tes", "main.tes"],
        "",
    )
    .unwrap();
}

#[test]
fn phantom_arguments_are_invariant_and_opaque_cases_remain_private() {
    let dir = Path::new(FIXTURES);
    for (file, expected) in [
        (
            "mixed_currency.tes",
            &[
                "from argument 1 type argument 1",
                "argument 2 type argument 1",
                "USD",
                "EUR",
            ][..],
        ),
        ("committed_as_open.tes", &["expected Open", "got Committed"]),
        ("private_constructor.tes", &["CheckedPort", "private"]),
    ] {
        for subcommand in ["type", "run"] {
            let error = cli(dir, &[subcommand, file], "").unwrap_err();
            assert!(
                expected.iter().all(|fragment| error.contains(fragment)),
                "{file}: {error}"
            );
        }
    }
}

#[test]
fn bad_type_applications_and_ambiguous_constructors_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    for (source, expected) in [
        (
            "pub opaque type Box[a] ← Wrap(Type b)\nmain() → Int ← 1\n",
            "invalid constructor payload type",
        ),
        (
            "pub opaque type Box[a] ← Wrap(Type a)\nmain() → Box ← Wrap(1)\n",
            "expected scalar output type",
        ),
        (
            "pub opaque type Box[a] ← Wrap(Type a)\nmain() → Box[Int, Bool] ← Wrap(1)\n",
            "expected scalar output type",
        ),
        (
            "pub opaque type Coin[a] ← Mint(Int)\nmain() → Int ←\n  _ ← Mint(1)\n  1\n",
            "cannot infer type parameter 'a'",
        ),
        (
            "pub opaque type Box[a] ← Wrap(Type a)\nmain() → Box[Int] ← Wrap(true)\n",
            "expected Int, got Bool",
        ),
        (
            "pub opaque type Box[a] ← Wrap(Type a)\nmake(x: Int) → Box[Int] ← Wrap(x)\nmain() → Box[Bool] ← make(1)\n",
            "inferred result: Box[Int]",
        ),
    ] {
        std::fs::write(dir.path().join("main.tes"), source).unwrap();
        let error = cli(dir.path(), &["type", "main.tes"], "").unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn native_build_preserves_the_opaque_display_of_a_phantom_variant() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.tes"),
        "pub opaque type Coin[currency] ← Cents(Int)\n\
         main(n: Int) → Coin[Bool] ← Cents(n)\n",
    )
    .unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "7").unwrap();
    assert_eq!(output.trim(), "⟨result: <opaque Coin>⟩");
    for backend in builds::backends() {
        cli(
            dir.path(),
            &["build", "--backend", backend, "main.tes", "-o", backend],
            "",
        )
        .unwrap();
        let mut child = Command::new(dir.path().join(backend))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"7").unwrap();
        let native = child.wait_with_output().unwrap();
        assert!(native.status.success());
        assert_eq!(native.stdout, output.as_bytes());
    }
}
