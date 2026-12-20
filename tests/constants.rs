use std::{fs, process::Command};
use tessera::modules::{Project, constants::TargetWidth::*};

#[test]
fn extent_is_lowered_in_the_executable_signature() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        dir.path().join("sizes.tes"),
        "pub twice(x) : Int → Int ← x × 2\n",
    )
    .unwrap();
    fs::write(&path,"use sizes (twice)\npub main(xs) : Vec Int extent(iterate(2, 64, twice)) → Int ← length xs\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("type")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("256"), "{text}");
    let input = dir.path().join("input");
    fs::write(&input, "0 ".repeat(256)).unwrap();
    let execution = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&path)
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        execution.status.success(),
        "{}",
        String::from_utf8_lossy(&execution.stderr)
    );
    assert!(String::from_utf8_lossy(&execution.stdout).contains("256"));
    let project = Project::interface(&path).unwrap();
    let eval = |expr, steps| project.required_extent(&project.workspace.entry, expr, Bits64, steps);
    assert_eq!(eval("4 × 64", 20).unwrap().value, 256);
    assert_eq!(eval("exactDiv(12,3)", 20).unwrap().value, 4);
    for expr in [
        "12 ÷ 5",
        "exactDiv(12,5)",
        "exactDiv(1,0)",
        "0 × n",
        "-1",
        "9223372036854775807 + 1",
    ] {
        assert!(eval(expr, 20).is_err(), "{expr}");
    }
    assert!(
        eval("iterate(100,1,twice)", 5)
            .unwrap_err()
            .contains("step limit")
    );
    assert!(
        project
            .required_extent(&project.workspace.entry, "4294967296", Bits32, 20)
            .is_err()
    );
    assert_eq!(eval("4294967296", 20).unwrap().value, 4294967296);
    let key = eval("twice(3)", 20).unwrap().cache_key;
    assert_ne!(key, eval("twice(3)", 21).unwrap().cache_key);
    assert_ne!(
        key,
        project
            .required_extent(&project.workspace.entry, "twice(3)", Bits32, 20)
            .unwrap()
            .cache_key
    );
    fs::write(
        dir.path().join("sizes.tes"),
        "pub twice(x) : Int → Int ← x + x\n",
    )
    .unwrap();
    let updated = Project::interface(&path).unwrap();
    assert_ne!(
        key,
        updated
            .required_extent(&updated.workspace.entry, "twice(3)", Bits64, 20)
            .unwrap()
            .cache_key
    );
}

#[test]
fn extent_errors_include_callers_and_forbid_effects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path,"twice(x) ← x × 2\nlarge() ← twice(9223372036854775807)\npub main(xs) : Vec Int extent(large()) → Int ← length xs").unwrap();
    let project = Project::interface(&path).unwrap();
    let err = project.link().err().unwrap();
    for part in ["main.tes:3:", "large", "twice", "overflow"] {
        assert!(err.contains(part), "{err}");
    }
    fs::write(&path,"use std.io (printOrFail as print)\nwrite(x) ← print(x)\npub main(xs) : Vec Int extent(write(1)) → Int ← length xs").unwrap();
    let project = Project::interface(&path).unwrap();
    let err = project.link().err().unwrap();
    assert!(err.contains("effectful"), "{err}");
    fs::write(&path,"width(x) ←\n  doubled ← x × 2\n  doubled + 1\npub main(xs) : Vec Int extent(width(4)) → Int ← length xs").unwrap();
    let project = Project::interface(&path).unwrap();
    assert!(project.link().unwrap().source.contains("Vec Int 9"));
}

#[test]
fn nominal_payload_extents_use_the_defining_modules_constants() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        dir.path().join("shapes.tes"),
        "width(n) ← n + 1\npub type Row ← Row(Vec Int extent(width(2)))",
    )
    .unwrap();
    let construct = |body| {
        fs::write(
            &path,
            format!("use shapes (Row as Record)\nwidth(n) ← n + 90\nmain() : () → Record ← {body}"),
        )
        .unwrap();
        Project::load(&path).unwrap().link().unwrap()
    };
    let result = construct("Record([1, 2, 3])")
        .composite_program()
        .unwrap()
        .run_scalars("", false)
        .unwrap();
    assert_eq!(result.0, "⟨result: Row([1, 2, 3])⟩");
    let error = construct("Record([1, 2])")
        .composite_program()
        .err()
        .unwrap();
    assert!(error.contains("expected 3"), "{error}");
}
