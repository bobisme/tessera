use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use tessera::{
    composite::Program,
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
};

fn cli(root: &Path, args: &[&str], input: &str) -> std::process::Output {
    run(
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(root)
            .args(args),
        input,
    )
}

fn run(command: &mut Command, input: &str) -> std::process::Output {
    let mut child = command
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

#[test]
fn linked_applications_reach_the_interpreter_and_cpu_build() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("projection.tes"),
        include_str!("fixtures/array-helpers/projection.tes"),
    )
    .unwrap();
    for (kernel, source, input, expected) in [
        (
            "scalars",
            include_str!("fixtures/application/scalars.tes"),
            "4",
            "⟨result: 523⟩",
        ),
        (
            "vectors",
            include_str!("fixtures/application/vectors.tes"),
            "9 2 8 1 4",
            "⟨implicit: [1, 2, 4], direct: [1, 2, 4], partial: [1, 2, 4], total: 29⟩",
        ),
        (
            "arrays",
            include_str!("fixtures/application/arrays.tes"),
            "1 0 0 1 2 3 1 2 3 4 5 6",
            "⟨direct: [[7, 11], [16, 23]], partial: [[7, 11], [16, 23]], piped: [[7, 11], [16, 23]]⟩",
        ),
    ] {
        fs::write(root.join("main.tes"), source).unwrap();
        for args in [&["run", "main.tes"][..], &["inspect", "main.tes"][..]] {
            let output = cli(root, args, input);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains(expected),
                "{output:?}"
            );
        }
        if kernel == "arrays" {
            let output = cli(root, &["plan", "main.tes"], "");
            assert!(output.status.success(), "{output:?}");
            let plan = String::from_utf8(output.stdout).unwrap();
            assert_eq!(
                plan.matches("CPU forward shares call 1").count(),
                2,
                "{plan}"
            );
        }
        let output = cli(root, &["build", "main.tes", "-o", kernel], "");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = run(&mut Command::new(root.join(kernel)), input);
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(expected),
            "{output:?}"
        );
    }
}

#[test]
fn nominal_helpers_ascribe_partial_actuals_and_nullary_results() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    let source = "type Choice ← Empty | Both(Int, Int)
make(a, b) : Int × Int → Choice ← b → Both(a)
empty() : () → Choice ← Empty
main(x) : Int → ⟨picked: Choice ∥ default: Choice⟩ ←
  withFirst ← make(7)
  ⟨picked: x → withFirst ∥ default: empty()⟩";
    fs::write(&path, source).unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "42");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "⟨picked: Both(7, 42), default: Empty()⟩"
    );

    fs::write(&path, source.replace("make(7)", "make(\"wrong\")")).unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "42");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected Int, got String"), "{stderr}");
}

#[test]
fn nullary_effects_run_only_when_explicitly_invoked() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, include_str!("fixtures/application/effects.tes")).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let program = linked.ordered_plan().unwrap().unwrap();
    let mut world = VirtualProvider::default();
    let grants = EffectGrants::default().stdout();
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    assert_eq!(
        program.run("", false, &mut bindings).unwrap().0,
        "⟨result: ()⟩"
    );
    assert_eq!(world.stdout(), "captured\nonce\n");
}

#[test]
fn partial_actuals_are_strict_and_direct_and_piped_order_differ() {
    let run = |body: &str| {
        Program::parse(&format!(
            "main : Int → Int\nfirst(a,b) ← a\nmain(x) ← {body}"
        ))
        .unwrap()
        .run_scalars("0", false)
        .unwrap_err()
        .declaration
        .unwrap()
        .line
    };
    assert_eq!(run("first(\n  quotient(1,x),\n  quotient(2,x))"), 4);
    assert_eq!(run("(quotient(2,x))\n  → first(quotient(1,x))"), 3);
    assert_eq!(run("\n  _ ← first(quotient(1,x))\n  42"), 4);
}

#[test]
fn rejects_extra_missing_and_ambiguous_actuals() {
    for (source, expected) in [
        (
            "f : Int → Int\npairUp(a,b) ← a + b\nf(x) ← pairUp(x, x, unknown)",
            "line 3, byte 23: pairUp: extra argument 3",
        ),
        (
            "f : Int → Int\npairUp(a,b) ← a + b\nf(x) ← pairUp(x)",
            "expects 2 arguments, got 1",
        ),
        (
            "f : Int → Int\nidentity(y) ← y\napply(g, x) ← g(x)\nf ← apply(identity, 1)",
            "ambiguous implicit input to identity",
        ),
        (
            "f : Int → Int\nidentity(y) ← y\nadd(a, b) ← a + b\nf ← add(1)",
            "ambiguous implicit input to add",
        ),
        (
            "f : Int → Int\nzero() ← 0\nf ← zero",
            "call zero() explicitly",
        ),
        (
            "f : Int → Int\nzero() ← 0\nf(x) ← x → zero",
            "extra argument 1",
        ),
    ] {
        let error = Program::parse(source).err().expect(source).to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn linked_extra_argument_points_to_the_original_byte() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let body = "main(x) : Int → Int ← add(x, x, x)";
    fs::write(&entry, format!("add(a,b) ← a + b\n{body}\n")).unwrap();
    let output = cli(dir.path(), &["run", "main.tes"], "1");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let column = body.rfind('x').unwrap() + 1;
    assert!(
        stderr.contains(&format!("main.tes:line 2, byte {column}:")),
        "{stderr}"
    );
    assert!(stderr.contains("extra argument 3"), "{stderr}");
}
