//! `std.env.get` in packaged builds, against `tessera run`.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;
#[path = "support/run_and_builds.rs"]
mod run_and_builds;

use packaged::{Packaged, text};
use run_and_builds::Engines;
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt as _,
    process::{Command, Output},
};

/// Says which of the four results a lookup had.
const SHOWN: &str = "use std.env (get)
use std.cli (decode)
text(v) ← match decode(v)
  Ok(t) → f\"[{t}]\"
  Err(e) → f\"decode {e}\"
shown(r) ← match r
  Ok(Some(v)) → text(v)
  Ok(None) → \"none\"
  Err(e) → f\"{e}\"
";

fn with<'a>(name: &'a str, value: Option<&'a [u8]>) -> impl Fn(&mut Command) -> Output + 'a {
    move |command| {
        match value {
            Some(value) => command.env(name, OsStr::from_bytes(value)),
            None => command.env_remove(name),
        };
        packaged::call(command, "")
    }
}

#[test]
fn values_and_names_are_those_of_run() {
    let packaged = Packaged::new();
    let source = format!("{SHOWN}main(name: String) → String ← shown(get(name))\n");
    let program = Engines::new(&packaged, "get", &source);
    let input = packaged.dir.path().join("name");
    let file = input.to_str().unwrap();
    let long = vec![b'x'; 100_000];
    for (name, flags, value, expected) in [
        ("TT", &["--env=TT"][..], Some("v é".as_bytes()), "[v é]"),
        ("TT", &["--env=TT"], Some(b""), "[]"),
        ("TT", &["--env=TT"], None, "none"),
        ("TT", &["--env=TT"], Some(b"a\nb=c\t"), "[a\\nb=c\\t]"),
        ("TT", &["--env=TT"], Some(b"a\xffb"), "decode InvalidText"),
        (
            "TT",
            &["--env=TT"],
            Some(b"\xed\xa0\x80"),
            "decode InvalidText",
        ),
        ("TT", &["--env=TT"], Some(&long), "[xxx"),
        ("TT", &["--env=UU", "--env=TT"], Some(b"two"), "[two]"),
        ("TT", &["--env=UU"], Some(b"v"), "Denied"),
        ("TT", &["--env=TTT", "--env=T"], Some(b"v"), "Denied"),
        ("tt", &["--env=TT"], Some(b"v"), "Denied"),
        ("", &["--env=TT"], Some(b"v"), "Denied"),
        ("TT=v", &["--env=TT"], Some(b"v"), "Denied"),
        ("TT\\u0000", &["--env=TT"], Some(b"v"), "Denied"),
        ("Tλ", &["--env=Tλ"], Some(b"v"), "none"),
    ] {
        fs::write(&input, format!("[\"{name}\"]")).unwrap();
        for json in [&[][..], &["--json"]] {
            let args = [&[file][..], flags, json].concat();
            let output = program.compare_on(&args, with("TT", value));
            let shown = text(&output.stdout);
            assert!(shown.contains(expected), "{name} {flags:?}: {output:?}");
        }
    }
}

#[test]
fn a_launch_is_refused_as_in_run() {
    let packaged = Packaged::new();
    let source = format!("{SHOWN}main(name: String) → String ← shown(get(name))\n");
    let program = Engines::new(&packaged, "get", &source);
    let pure = Engines::new(
        &packaged,
        "other",
        "use std.io (print)\nmain(name: String) → Result Unit IOError ← print(name)\n",
    );
    let input = packaged.dir.path().join("name");
    fs::write(&input, "[\"TT\"]").unwrap();
    let file = input.to_str().unwrap();
    for (flags, expected) in [
        (&[][..], "no provider bound for env.get"),
        (&["--stdout"], "no provider bound for env.get"),
        (&["--env="], "--env=NAME requires a valid environment name"),
        (
            &["--env=A=B"],
            "--env=NAME requires a valid environment name",
        ),
        (&["--env=TT", "--env=TT"], "duplicate flag --env=TT"),
        (&["--env=UU", "--env=TT"], ""),
    ] {
        let args = [&[file][..], flags].concat();
        let output = program.compare_on(&args, with("TT", Some(b"v")));
        assert!(
            text(&output.stderr).contains(expected),
            "{flags:?}: {output:?}"
        );
        assert_eq!(output.status.success(), expected.is_empty(), "{flags:?}");
    }
    // A grant that nothing needs.
    let output = pure.compare(&[file, "--env=TT", "--stdout"], b"");
    assert!(output.status.success(), "{output:?}");
}

/// The right of a package, of a task and of the task above it. A package can
/// grant other names than the launch.
#[test]
fn a_missing_right_is_denied_as_in_run() {
    let packaged = Packaged::new();
    let body = format!(
        "{SHOWN}use std.task as task
kid(name, unit) : String × Unit → String ← shown(get(name))
below(name, unit) : String × Unit → String ← task.both(kid(name), unit ↦ 1, [\"env.get\"]).0
main(case) : Int → String ←
  if case = 0 then shown(get(\"TT\"))
  else if case = 1 then task.both(kid(\"TT\"), unit ↦ 1, []).0
  else if case = 2 then task.both(kid(\"TT\"), unit ↦ 1, [\"io.stdout\", \"env.get\"]).0
  else if case = 3 then task.both(below(\"TT\"), unit ↦ 1, [\"env.get\"]).0
  else shown(get(\"UU\"))
"
    );
    let input = packaged.dir.path().join("case");
    let file = input.to_str().unwrap();
    let package = packaged.dir.path().join("small");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("src/main.tes"), &body).unwrap();
    let head = "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"1\"\n";
    // The cases that find the value.
    for (name, grants, finds) in [
        ("free", "", &[0, 2, 3, 4][..]),
        ("nothing", "\n[grants]\nstdout = true\n", &[]),
        ("other", "\n[grants]\nenv = [\"UU\"]\n", &[4]),
        ("one", "\n[grants]\nenv = [\"TT\"]\n", &[0, 2, 3]),
        // No name with `=` can be granted, and its parts are other names.
        ("odd", "\n[grants]\nenv = [\"TT=UU\", \"\"]\n", &[]),
        ("two", "\n[grants]\nenv = [\"UU\", \"TT\"]\n", &[0, 2, 3, 4]),
    ] {
        fs::write(package.join("tessera.toml"), format!("{head}{grants}")).unwrap();
        let mut program = packaged.program(name, &body);
        program.source = package.join("src/main.tes");
        program.effects = true;
        let program = Engines::build(&packaged, &program);
        for case in 0..5 {
            fs::write(&input, case.to_string()).unwrap();
            let output = program.compare_on(&[file, "--env=TT", "--env=UU"], |command| {
                packaged::call(command.env("TT", "v").env("UU", "v"), "")
            });
            let shown = text(&output.stdout);
            let expected = if finds.contains(&case) {
                "[v]"
            } else {
                "Denied"
            };
            assert!(shown.contains(expected), "{name} {case}: {output:?}");
        }
    }
}

/// Every package with `[grants]` must grant the name, in whatever order they come.
#[test]
fn each_package_must_grant_the_name() {
    let packaged = Packaged::new();
    let input = packaged.dir.path().join("name");
    let file = input.to_str().unwrap();
    let write = |package: &str, manifest: &str, file: &str, source: &str| {
        let package = packaged.dir.path().join(package);
        fs::create_dir_all(package.join("src")).unwrap();
        let head = format!(
            "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"1\"\n",
            package.file_name().unwrap().display()
        );
        fs::write(package.join("tessera.toml"), head + manifest).unwrap();
        fs::write(package.join("src").join(file), source).unwrap();
        package.join("src").join(file)
    };
    let lib = "use std.env\npub look(name: String) → Result (Option NativeString) IOError ← env.get(name)\n";
    write(
        "names",
        "\n[grants]\nenv = [\"BOTH\", \"LIB\"]\n",
        "lib.tes",
        lib,
    );
    let body = SHOWN.replace("use std.env (get)", "use names (look)\nuse std.env (get)");
    let body =
        format!("{body}main(name: String) → Seq String ← [shown(look(name)), shown(get(name))]\n");
    let depends = "\n[dependencies]\nnames = { path = \"../names\" }\n";
    let grants = "\n[grants]\nenv = [\"APP\", \"BOTH\"]\n";
    for (name, manifest, found) in [
        ("app", format!("{depends}{grants}"), &["BOTH"][..]),
        ("free", depends.to_owned(), &["BOTH", "LIB"]),
    ] {
        let mut program = packaged.program(name, &body);
        program.source = write(name, &manifest, "main.tes", &body);
        let allowed = program.source.ancestors().nth(2).unwrap();
        let allowed = allowed.join("tessera.permissions.toml");
        fs::write(allowed, "[names]\nuses = [\"env\"]\n").unwrap();
        program.effects = true;
        let program = Engines::build(&packaged, &program);
        for wanted in ["BOTH", "LIB", "APP", "NONE"] {
            fs::write(&input, format!("[\"{wanted}\"]")).unwrap();
            let flags = ["--env=BOTH", "--env=LIB", "--env=APP", "--env=NONE"];
            let args = [&[file][..], &flags].concat();
            let output = program.compare_on(&args, with(wanted, Some(b"v")));
            let shown = text(&output.stdout);
            let expected = if found.contains(&wanted) {
                "[v]"
            } else {
                "Denied"
            };
            assert_eq!(
                shown.matches(expected).count(),
                2,
                "{name} {wanted}: {output:?}"
            );
        }
    }
}

/// Two results are equal if both are absent, or have one value or error.
#[test]
fn results_compare_as_in_run() {
    let packaged = Packaged::new();
    let source = "use std.env (get)
main(unit: Int) → Seq Bool ←
  a ← get(\"TT\")
  b ← get(\"UU\")
  c ← get(\"\")
  d ← get(\"VV\")
  [a = a, a = b, a = c, b = b, b = c, c = d, d = a]
";
    let program = Engines::new(&packaged, "same", source);
    let input = packaged.dir.path().join("unit");
    fs::write(&input, "0").unwrap();
    for value in [None, Some(&b""[..]), Some(b"v"), Some(b"\xff")] {
        for flags in [&["--env=TT"][..], &["--env=UU"], &["--env=TT", "--env=UU"]] {
            let args = [&[input.to_str().unwrap()][..], flags].concat();
            let output = program.compare_on(&args, |command| {
                command.env_remove("UU").env_remove("VV");
                with("TT", value)(command)
            });
            assert!(output.status.success(), "{output:?}");
        }
    }
}

/// A value that is not UTF-8 names the file with the same bytes.
#[test]
fn a_value_keeps_its_bytes_as_a_path() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "path",
        "use std.env (get)
use std.path (fromNative)
use std.fs
main() → Result Int IOError ←
  match get(\"TT\")?
    Some(name) → fs.tryReadBytes(fromNative(name), 9) → size
    None → Ok(-1)
size(r) ←
  bytes ← r?
  Ok(length(bytes))
",
    );
    let name = OsStr::from_bytes(b"odd\xff\xfe");
    fs::write(packaged.dir.path().join(name), "four").unwrap();
    for (value, expected) in [
        (Some(&b"odd\xff\xfe"[..]), "Ok(4)"),
        (Some(b"odd\xff"), "Denied"),
        (None, "Ok(-1)"),
    ] {
        let output = program.compare_on(&[], |command| {
            command.arg(format!("--fs-root={}", packaged.dir.path().display()));
            let mut flag = b"--read=".to_vec();
            flag.extend(name.as_bytes());
            command.arg(OsStr::from_bytes(&flag)).arg("--env=TT");
            with("TT", value)(command)
        });
        let shown = text(&output.stdout).to_owned() + text(&output.stderr);
        assert!(shown.contains(expected), "{value:?}: {output:?}");
    }
}

/// Whatever allocation is refused, the program ends with a report or by itself.
#[test]
fn a_refused_allocation_is_reported() {
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let program = Engines::new(
        &packaged,
        "refused",
        "use std.env (get)
use std.io (printOrFail)
main() → String ←
  _ ← printOrFail(\"armed\")
  match get(\"TT\")
    Ok(Some(_)) → \"some\"
    Ok(None) → \"none\"
    Err(e) → f\"{e}\"
",
    );
    for (backend, binary) in &program.builds {
        let mut found = 0;
        for refused in 0..30 {
            let output = Command::new(binary)
                .args(["--env=TT", "--stdout"])
                .env("LD_PRELOAD", &library)
                .env("REFUSE", refused.to_string())
                .env("TT", "x".repeat(20_000))
                .output()
                .unwrap();
            match output.status.code() {
                // The runtime itself needed this memory.
                None => {}
                Some(0) if text(&output.stdout).contains("\"some\"") => found += 1,
                Some(1) if !output.stderr.is_empty() => {}
                _ => panic!("{backend} {refused}: {output:?}"),
            }
        }
        assert!((1..30).contains(&found), "{backend}: {found}");
    }
}

/// Looking up many times keeps nothing, found or not.
#[test]
fn what_is_found_is_released() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "many",
        "use std.env (get)
use std.seq (range)
one(name) ← match get(name)
  Ok(Some(_)) → 1
  Ok(None) → 10
  Err(_) → 100
turn(total, i) ← total + one(\"TT\") + one(\"UU\") + one(\"VV\")
main(n: Int) → Int ← fold(turn, 0, range(0, n))
",
    );
    let input = packaged.dir.path().join("turns");
    fs::write(&input, "3000").unwrap();
    for (backend, binary) in &program.builds {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "ulimit -v 65536 && exec \"$0\" \"$@\""]);
        command
            .arg(binary)
            .arg(&input)
            .args(["--env=TT", "--env=UU"]);
        command.env("TT", "x".repeat(100_000)).env_remove("UU");
        let output = command.output().unwrap();
        let shown = text(&output.stdout);
        assert_eq!(shown, "⟨result: 333000⟩\n", "{backend}: {output:?}");
    }
}
