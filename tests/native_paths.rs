//! `std.path.join` and `display`, and `ioTextOk`, in packaged builds, against
//! `tessera run`.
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
    ffi::{OsStr, OsString},
    fs,
    os::unix::ffi::OsStrExt as _,
    process::Command,
};

/// Names of every kind, with each other as base and child.
const NAMES: [&[u8]; 18] = [
    b"",
    b"a",
    b"a/",
    b"/a",
    b"/",
    b"//b",
    b".",
    b"..",
    b"./b",
    b"a//b",
    "é".as_bytes(),
    b"\xff",
    b"\xff/",
    b"/\xff",
    b"\xc3",
    b"\xa9",
    b"a\xed\xa0\x80b",
    b"0061",
];

#[test]
fn joins_and_texts_are_those_of_run() {
    let packaged = Packaged::new();
    // The joined path is compared with the bytes that it must have.
    let source = "use std.cli (args)
use std.path (fromNative, join, display)
main() : () → Result (Seq String, Bool, Int) IOError ←
  w ← args()?
  [base, child, expected] ← map(fromNative, w)
  joined ← join(base, child)?
  shown ← display(joined)
  Ok(([display(base), display(child), shown], joined = expected, length(shown)))
"
    .replace(
        "[base, child, expected] ← map(fromNative, w)",
        "all ← map(fromNative, w)\n  base ← all[0]\n  child ← all[1]\n  expected ← all[2]",
    );
    let program = Engines::new(&packaged, "join", &source);
    let pairs: Vec<_> = (NAMES.iter())
        .flat_map(|base| NAMES.iter().map(move |child| (base, child)))
        .collect();
    packaged::each(&pairs, |&(&base, &child)| {
        let slash = !base.is_empty() && !base.ends_with(b"/");
        let expected = [base, if slash { &b"/"[..] } else { b"" }, child].concat();
        let output = program.compare_on(&["--args"], |command| {
            command.arg("--");
            command.args([base, child, &expected[..]].map(OsStr::from_bytes));
            packaged::call(command, "")
        });
        let shown = text(&output.stdout).to_owned() + text(&output.stderr);
        if child.starts_with(b"/") {
            assert_eq!(shown, "entry returned Err(RootedChild)\n");
        } else {
            assert!(shown.contains("], true, "), "{base:?} {child:?}: {shown}");
        }
    });
}

/// A String can hold what no argument can: a NUL, also where the text form of
/// other names has one.
#[test]
fn texts_with_a_nul_are_joined_as_in_run() {
    let packaged = Packaged::new();
    let source = "use std.path (fromText, join, display)
use std.cli (args)
shown(a, b) : String × String → String ← match join(fromText(a), fromText(b))
  Ok(p) → f\"{display(p)} {p = fromText(display(p))}\"
  Err(e) → f\"{e}\"
main(all) : Seq String → Seq (Seq String) ← map(a ↦ map(b ↦ shown(a, b), all), all)
";
    let program = Engines::new(&packaged, "nul", source);
    let input = packaged.dir.path().join("texts");
    fs::write(
        &input,
        r#"[["", "a", "\u0000", "\u000061", "\u0000ff", "\u0000zz", "a\u0000", "/\u0000", "€"]]"#,
    )
    .unwrap();
    for json in [&[][..], &["--json"]] {
        let args = [&[input.to_str().unwrap()][..], json].concat();
        let output = program.compare(&args, b"");
        assert!(output.status.success(), "{output:?}");
        // Text is UTF-8, so nothing is lost when it is shown.
        assert!(!text(&output.stdout).contains(" false"), "{output:?}");
    }
}

/// A joined name reaches the file with the same bytes, by the same grant.
#[test]
fn joined_paths_name_files() {
    let packaged = Packaged::new();
    let source = "use std.cli (args)
use std.fs as fs
use std.path (fromText, fromNative, join, display)
main() : () → Result (Seq String) IOError ←
  w ← args()?
  path ← join(fromText(\"dir\"), fromNative(w[0]))?
  _ ← fs.tryWriteText(path, \"written\")?
  back ← fs.tryReadText(path)?
  lost ← match fs.tryReadText(fromText(display(path)))
    Ok(t) → t
    Err(e) → f\"{e}\"
  Ok([back, lost, display(path)])
";
    let program = Engines::new(&packaged, "files", source);
    let root = packaged.dir.path().join("root");
    fs::create_dir_all(root.join("dir")).unwrap();
    for (name, grant, expected) in [
        (
            &b"plain"[..],
            &b"dir/plain"[..],
            "[\"written\", \"written\", \"dir/plain\"]",
        ),
        (
            b"odd\xff",
            b"dir/odd\xff",
            "[\"written\", \"Denied\", \"dir/odd\u{fffd}\"]",
        ),
        (b"odd\xff", b"dir/odd", "Denied"),
        (b"../out", b"dir/../out", "Denied"),
    ] {
        let output = program.compare_on(&["--args"], |command| {
            let _ = fs::remove_file(root.join(OsStr::from_bytes(b"dir/odd\xff")));
            command.arg(format!("--fs-root={}", root.display()));
            for flag in ["--read=", "--write="] {
                let mut flag = OsString::from(flag);
                flag.push(OsStr::from_bytes(grant));
                command.arg(flag);
            }
            command.arg("--").arg(OsStr::from_bytes(name));
            packaged::call(command, "")
        });
        let shown = text(&output.stdout).to_owned() + text(&output.stderr);
        assert!(shown.contains(expected), "{name:?}: {shown}");
    }
}

/// No right and no flag is needed, also in a task without any, in a callback, in
/// a contract, in an error set and beside sockets or regular expressions.
#[test]
fn paths_need_no_right() {
    let packaged = Packaged::new();
    let programs = [
        (
            "task",
            "use std.task as task
use std.path (fromText, join, display)
kid(unit) : Unit → String ← match join(fromText(\"a\"), fromText(\"b\"))
  Ok(p) → display(p)
  Err(_) → \"no\"
main(n) : Int → (String, Int) ← task.both(kid, unit ↦ n, [])
",
        ),
        (
            "contract",
            "use std.path (fromText, display)
named(text)
  : String → Int
  spec
    requires display(fromText(text)) = text
  ← length(text)
main(n) : Int → Int ← named(\"é\")
",
        ),
        (
            "errors",
            "use std.path (fromText, join, display)
type Failed ← Failed(IOError)
type Late ← Late(String)
main(n) : Int → Result String (ErrorSet (Failed, Late)) ←
  p ← join(fromText(\"a\"), fromText(\"/b\")) → mapErr(Failed)?
  if n > 5 then Err(Late(\"late\")) else Ok(display(p))
",
        ),
        (
            "returned",
            "use std.path (fromText, join, display)
main(n) : Int → Result String IOError ←
  p ← join(fromText(\"a\"), fromText(\"/b\"))?
  Ok(display(p))
",
        ),
        (
            "search",
            "use std.path (fromText, join, display)
use std.regex (matches)
main(n) : Int → Bool ← match join(fromText(\"a\"), fromText(f\"{n}\"))
  Ok(p) → matches(display(p), \"^a/[0-9]+$\")
  Err(_) → matches(\"\", \"x\")
",
        ),
    ];
    let input = packaged.dir.path().join("three");
    fs::write(&input, "3").unwrap();
    for (name, source) in programs {
        let program = Engines::new(&packaged, name, source);
        for json in [&[][..], &["--json"]] {
            let args = [&[input.to_str().unwrap()][..], json].concat();
            let output = program.compare(&args, b"");
            let fails = matches!(name, "errors" | "returned");
            assert_eq!(output.status.success(), !fails, "{name}: {output:?}");
        }
    }
}

/// `ioTextOk(x)` is `Ok(x)`, in a program with effects and in one without.
#[test]
fn a_text_as_a_result_is_that_of_run() {
    let packaged = Packaged::new();
    let input = packaged.dir.path().join("text");
    let file = input.to_str().unwrap();
    for (name, effects, source) in [
        ("pure", false, "main(a) : String → (Result String IOError, Bool) ← (ioTextOk(a), ioTextOk(a) = Ok(a))\n"),
        ("result", false, "main(a) : String → Result String IOError ← ioTextOk(f\"{a}!\")\n"),
        ("branch", true, "use std.fs (tryReadText)
got(path) : String → Result String IOError ← if path = \"none\" then ioTextOk(\"skipped\") else tryReadText(path)
main(a) : String → Seq (Result String IOError) ← map(got, [\"none\", a, \"none\"])
"),
    ] {
        let mut program = packaged.program(name, source);
        program.effects = effects;
        program.stock = false;
        let program = Engines::build(&packaged, &program);
        for argument in ["", "é\\n", "none"] {
            fs::write(&input, format!("[\"{argument}\"]")).unwrap();
            let root = format!("--fs-root={}", packaged.dir.path().display());
            let mut flags = vec![file];
            flags.extend(effects.then_some(root.as_str()));
            let output = program.compare(&flags, b"");
            assert!(output.status.success(), "{name}: {output:?}");
        }
    }
}

/// Many paths keep nothing, and a refused allocation ends with a report or by
/// itself.
#[test]
fn memory_is_released_and_refused() {
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let source = "use std.path (fromText, join, display)
use std.io (printOrFail)
use std.seq (range)
one(name) : String → Int ← match join(fromText(name), fromText(name))
  Ok(p) → length(display(p))
  Err(_) → 1
turn(total, i) ← total + one(\"abc\") + one(\"/a\")
main(n) : Int → Int ←
  _ ← printOrFail(\"armed\")
  fold(turn, 0, range(0, n))
";
    let program = Engines::new(&packaged, "many", source);
    for (backend, binary) in &program.builds {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "ulimit -v 65536 && exec \"$0\" \"$@\""]);
        command.arg(binary).args(["-", "--stdout"]);
        let output = packaged::call(&mut command, "300000");
        let shown = text(&output.stdout);
        assert_eq!(shown, "armed\n⟨result: 2400000⟩\n", "{backend}: {output:?}");
        let mut whole = 0;
        for refused in 0..30 {
            let mut command = Command::new(binary);
            command.args(["-", "--stdout"]).env("LD_PRELOAD", &library);
            let output = packaged::call(command.env("REFUSE", refused.to_string()), "1");
            match output.status.code() {
                // The runtime itself needed this memory.
                None => {}
                Some(0) => {
                    assert_eq!(text(&output.stdout), "armed\n⟨result: 8⟩\n");
                    whole += 1;
                }
                Some(1) if !output.stderr.is_empty() => {}
                _ => panic!("{backend} {refused}: {output:?}"),
            }
        }
        assert!(whole > 0, "{backend}");
    }
}
