//! `std.random.systemSeed`, its errors as values, and `seedKey` in packaged
//! builds, against `tessera run`. A library in front of the system chooses the
//! seeds.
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
    collections::BTreeSet,
    fs,
    path::Path,
    process::{Command, Output, Stdio},
};

/// Eight bytes are a seed; others ask for sixteen or none. `SEED` has a letter
/// for each request, and `NUMBER` the first seed, which then counts up.
const SOURCE: &str = r#"
#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
ssize_t getrandom(void *bytes, size_t n, unsigned flags) {
    static size_t at;
    static uint64_t next;
    const char *plan = getenv("SEED"), *number = getenv("NUMBER");
    if (n == 0 && plan && *plan == 'n') { errno = ENOSYS; return -1; }
    if (n == 0 && plan && *plan == 's') { errno = EPERM; return -1; }
    if (n > 8 || n == 0 || !number) return syscall(SYS_getrandom, bytes, n, flags);
    switch (plan && at < strlen(plan) ? plan[at++] : '.') {
    case 'e': errno = EIO; return -1;
    case 'i': errno = EINTR; return -1;
    }
    uint64_t seed = strtoull(number, 0, 10) + next++;
    memcpy(bytes, &seed, n);
    return n;
}
"#;

struct Seeds {
    packaged: Packaged,
    library: std::path::PathBuf,
}

impl Seeds {
    fn new() -> Self {
        let packaged = Packaged::new();
        let library = packaged.preload("seeds", SOURCE);
        Self { packaged, library }
    }

    fn program(&self, name: &str, source: &str) -> Engines {
        Engines::new(&self.packaged, name, source)
    }

    /// Compare the text and the JSON of reports. Return what `run` printed.
    fn compare(&self, program: &Engines, plan: &str, number: &str, flags: &[&str]) -> String {
        let outputs = [&[][..], &["--json"]].map(|json| {
            program.compare_on(&[flags, json].concat(), |command| {
                self.source(command, plan, number);
                packaged::call(command, "")
            })
        });
        let shown = |output: &Output| text(&output.stdout).to_owned() + text(&output.stderr);
        shown(&outputs[0])
    }

    fn source(&self, command: &mut Command, plan: &str, number: &str) {
        command.env("LD_PRELOAD", &self.library);
        command.env("SEED", plan).env("NUMBER", number);
    }
}

const FLAG: &[&str] = &["--random-system"];

/// The whole range of 64 bits, as a value of the program and as its result.
#[test]
fn keys_are_those_of_run() {
    let seeds = Seeds::new();
    let whole = seeds.program(
        "whole",
        "use std.random (Key, RandomError, systemSeed)
main() : () → Result Key RandomError ← systemSeed()
",
    );
    let used = seeds.program(
        "used",
        "use std.random (Key, RandomError, systemSeed, seedKey, derive, uniformInt)
main() : () → (Seq Key, Seq Bool, Seq Int, Result Key RandomError) ←
  a ← systemSeed()
  b ← systemSeed()
  k ← seedKey(a)
  other ← match b
    Ok(k) → derive(derive(k, 7), \"label\")
    Err(_) → k
  ([k, other], [a = b, a = a, k = other, k = seedKey(a)],
    [uniformInt(k, -10, 1000000), uniformInt(other, 0, 9)], a)
",
    );
    for number in [
        "0",
        "1",
        "9223372036854775807",
        "9223372036854775808",
        "18446744073709551614",
    ] {
        let shown = seeds.compare(&whole, "", number, FLAG);
        assert!(shown.contains(&format!("\"seed\":{number},")), "{shown}");
        let shown = seeds.compare(&used, "", number, FLAG);
        assert!(shown.contains("[false, true, false, true]"), "{shown}");
    }
}

/// An error as a value: shown, compared, kept in lists, passed on and matched.
const VALUES: &str = "use std.random (Key, RandomError, systemSeed, derive)
type Kept ← Kept(RandomError, Int) | Other
twice(unit) : Unit → Result Key RandomError ←
  a ← systemSeed()?
  b ← systemSeed()?
  Ok(derive(b, 1))
kept(r) ← match r
  Ok(_) → Other
  Err(e) → Kept(e, 3)
text(r) ← match r
  Ok(_) → \"key\"
  Err(e) → f\"error {e}\"
main() : () → (Seq String, Seq (Result Key RandomError), Seq Bool, Seq Kept) ←
  a ← systemSeed()
  b ← systemSeed()
  c ← twice(())
  all ← [a, b, c]
  same ← map(r ↦ r = a, all)
  (map(text, all), all, [a = b, b = c, a = c, kept(a) = kept(b), same[1]], map(kept, all))
";

#[test]
fn errors_are_values_as_in_run() {
    let seeds = Seeds::new();
    let program = seeds.program("values", VALUES);
    let mut seen = BTreeSet::new();
    for plan in [
        "",
        "e",
        ".e",
        "ee",
        "..e",
        "...e",
        "eee",
        "i",
        "iiiiiiiiiiiiiiiiiiiie",
        "ie.",
    ] {
        seen.insert(seeds.compare(&program, plan, "5", FLAG));
    }
    assert!(seen.len() >= 5, "{seen:?}");
    assert!(seen.iter().any(|shown| shown.contains("error Unavailable")));
}

/// What a program that returns an error reports, also from inside an open file,
/// and beside an I/O error in an error set.
#[test]
fn returned_errors_are_reported_as_in_run() {
    let seeds = Seeds::new();
    let returned = seeds.program(
        "returned",
        "use std.random (Key, RandomError, systemSeed)
main() : () → Result Key RandomError ←
  k ← systemSeed()?
  Ok(k)
",
    );
    for (plan, expected) in [("e", "entry returned Err(Unavailable)"), ("", "Ok(")] {
        let shown = seeds.compare(&returned, plan, "5", FLAG);
        assert!(shown.contains(expected), "{shown}");
    }
    // Only an IOError in an error set says where it came from. `Both` has one,
    // and a RandomError beside it.
    let set = "use std.random (RandomError, systemSeed)
use std.io (print)
type Failed ← Seed(RandomError) | Io(IOError) | Both(RandomError, IOError)
type Late ← Late(String)
sealed(r) ← match r
  Ok(_) → Ok(1)
  Err(e) → Err(Seed(e))
printed(r) ← match r
  Ok(_) → Ok(1)
  Err(e) → Err(Io(e))
both(seed, out) ← match seed
  Ok(_) → printed(out)
  Err(e) → match out
    Ok(_) → Err(Seed(e))
    Err(o) → Err(Both(e, o))
main() : () → Result Int (ErrorSet (Failed, Late)) ← BODY
";
    for (name, body) in [
        (
            "turns",
            "\n  a ← sealed(systemSeed())?\n  b ← printed(print(\"out\"))?\n  if a + b > 5 then Err(Late(\"late\")) else Ok(a + b)",
        ),
        (
            "both",
            "\n  a ← both(systemSeed(), print(\"out\"))?\n  if a > 5 then Err(Late(\"late\")) else Ok(a)",
        ),
    ] {
        let program = seeds.program(name, &set.replace(" ← BODY", &format!(" ←{body}")));
        for (plan, closed) in [("e", false), ("", true), ("e", true), ("", false)] {
            for json in [&[][..], &["--json"]] {
                let flags = [FLAG, &["--stdout"], json].concat();
                let output = program.compare_on(&flags, |command| {
                    seeds.source(command, plan, "5");
                    if !closed {
                        return packaged::call(command, "");
                    }
                    // This is always full.
                    command.stdout(fs::File::create("/dev/full").unwrap());
                    command.stdin(Stdio::null()).stderr(Stdio::piped());
                    command.spawn().unwrap().wait_with_output().unwrap()
                });
                let fails = closed || plan == "e";
                assert_eq!(output.status.success(), !fails, "{name}: {output:?}");
            }
        }
    }
    let inside = seeds.program(
        "inside",
        "use std.random (systemSeed)
use std.fs as fs
both(f) ←
  a ← fs.readUpTo(1, f)?
  Ok(if isOk(systemSeed()) then length(a) else -1)
main() : () → Result Int IOError ← fs.withFile(\"data\", ReadOnly, both)
",
    );
    let root = seeds.packaged.dir.path().join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("data"), "abc").unwrap();
    let root = format!("--fs-root={}", root.display());
    for (plan, expected) in [("e", "Ok(-1)"), ("", "Ok(1)")] {
        let shown = seeds.compare(
            &inside,
            plan,
            "5",
            &[FLAG, &[&root, "--read=data"]].concat(),
        );
        assert!(shown.contains(expected), "{shown}");
    }
    // The error is made in the file, and the entry returns it.
    let out = seeds.program(
        "out",
        "use std.random (Key, RandomError, systemSeed)
use std.fs as fs
both(f) ← Ok(systemSeed())
main() : () → Result Key RandomError ← match fs.withFile(\"data\", ReadOnly, both)
  Ok(made) → made
  Err(_) → systemSeed()
",
    );
    for (plan, expected) in [
        ("e", "entry returned Err(Unavailable)"),
        ("", "\"seed\":5,"),
    ] {
        let shown = seeds.compare(&out, plan, "5", &[FLAG, &[&root, "--read=data"]].concat());
        assert!(shown.contains(expected), "{shown}");
    }
}

/// `seedKey` stops the program at its call, with the reason.
#[test]
fn a_seed_without_a_key_stops_as_in_run() {
    let seeds = Seeds::new();
    let source = "use std.random (systemSeed, seedKey, uniformInt, saveKey)
use std.task as task
drawn(r) ← uniformInt(seedKey(r), 0, 100)
kid(unit) : Unit → Int ← drawn(systemSeed())
main() : () → Int ← RIGHTS
";
    for (name, call, plan, expected) in [
        (
            "here",
            "drawn(systemSeed())",
            "e",
            "OS entropy unavailable for random.system",
        ),
        ("found", "drawn(systemSeed())", "", "result: "),
        (
            "denied",
            "task.both(kid, unit ↦ 1, []).0",
            "",
            "random.system denied",
        ),
        (
            "child",
            "task.both(kid, unit ↦ 1, [\"random.system\"]).0",
            "e",
            "OS entropy unavailable",
        ),
        (
            "granted",
            "task.both(kid, unit ↦ 1, [\"random.system\"]).0",
            "",
            "result: ",
        ),
    ] {
        let program = seeds.program(
            name,
            &source.replace("RIGHTS", call).replace(", saveKey", ""),
        );
        let shown = seeds.compare(&program, plan, "5", FLAG);
        assert!(shown.contains(expected), "{name}: {shown}");
    }
    // Without `systemSeed` there is always a key, with effects or without.
    let input = seeds.packaged.dir.path().join("key");
    fs::write(
        &input,
        "[{\"generator\":\"philox4x32-10/1\",\"seed\":3,\"path\":[]}]",
    )
    .unwrap();
    let pure = "use std.random (Key, RandomError, seedKey, uniformInt)
made(k) : Key → Result Key RandomError ← Ok(k)
main(k) : Key → Int ← uniformInt(seedKey(made(k)), 0, 1000)
";
    let program = seeds.packaged.program("pure", pure);
    let program = Engines::build(&seeds.packaged, &program);
    let output = program.compare(&[input.to_str().unwrap()], b"");
    assert!(output.status.success(), "{output:?}");
}

/// Programs with regular expressions have a launcher of their own. It needs each
/// operation of the host too.
#[test]
fn programs_with_regular_expressions_use_the_host() {
    let seeds = Seeds::new();
    let program = seeds.program(
        "search",
        "use std.random (Key, RandomError, systemSeed)
use std.regex (find, replace)
use std.io (readText)
use std.env (get)
use std.cli (decode)
use std.fs as fs
main() : () → Result (Seq String, Result Key RandomError) IOError ←
  text ← readText(99)?
  value ← get(\"TT\")?
  pattern ← match value
    Some(v) → decode(v)?
    None → \"[0-9]+\"
  _ ← fs.tryWriteText(\"new\", replace(text, pattern, \"#\"))?
  _ ← fs.tryRename(\"new\", \"found\")?
  written ← fs.tryReadText(\"found\")?
  first ← match find(text, pattern)
    Some(m) → m.text
    None → \"none\"
  Ok(([written, first], systemSeed()))
",
    );
    let root = seeds.packaged.dir.path().join("regex");
    fs::create_dir(&root).unwrap();
    let fs_root = format!("--fs-root={}", root.display());
    let grants = [
        "--stdin",
        "--env=TT",
        "--write=new",
        "--write=found",
        "--read=found",
    ];
    for (plan, value, expected) in [
        ("", None, "[\"a# b#\", \"12\"]"),
        ("e", Some("b."), "[\"a12 #\", \"b3\"]"),
        ("", Some("x"), "[\"a12 b3\", \"none\"]"),
        // Not a pattern.
        ("", Some("("), "invalid regular expression"),
    ] {
        for json in [&[][..], &["--json"]] {
            let flags = [FLAG, &[&fs_root], &grants, json].concat();
            let output = program.compare_on(&flags, |command| {
                let _ = fs::remove_file(root.join("found"));
                seeds.source(command, plan, "5");
                match value {
                    Some(value) => command.env("TT", value),
                    None => command.env_remove("TT"),
                };
                packaged::call(command, "a12 b3")
            });
            let shown = text(&output.stdout).to_owned() + text(&output.stderr);
            assert!(shown.contains(expected), "{value:?}: {shown}");
        }
    }
    // Without any flag, the first step that needs one is reported.
    let output = program.compare(&[], b"");
    assert!(text(&output.stderr).contains("no provider bound for io.stdin"));
}

/// The right of the launch, of a package and of a task.
#[test]
fn rights_are_those_of_run() {
    let seeds = Seeds::new();
    let body = "use std.random (systemSeed)
use std.io (print)
use std.task as task
one(unit) : Unit → String ← match systemSeed()
  Ok(_) → \"key\"
  Err(e) → f\"{e}\"
below(unit) : Unit → String ← task.both(one, unit ↦ 1, [\"random.system\"]).0
main() : () → Seq String ←
  _ ← print(\"first\")
  [one(()), task.both(one, unit ↦ 1, []).0, task.both(one, unit ↦ 1, [\"io.stdout\", \"random.system\"]).0,
    task.both(below, unit ↦ 1, [\"random.system\"]).0]
";
    let package = seeds.packaged.dir.path().join("small");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("src/main.tes"), body).unwrap();
    let head = "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"1\"\n";
    for (name, grants, expected) in [
        ("free", "", "[\"key\", \"Denied\", \"key\", \"key\"]"),
        (
            "refused",
            "\n[grants]\nstdout = true\n",
            "[\"Denied\", \"Denied\", \"Denied\", \"Denied\"]",
        ),
        (
            "granted",
            "\n[grants]\nstdout = true\nrandom_system = true\n",
            "[\"key\", \"Denied\", \"key\", \"key\"]",
        ),
    ] {
        fs::write(package.join("tessera.toml"), format!("{head}{grants}")).unwrap();
        let mut program = seeds.packaged.program(name, body);
        program.source = package.join("src/main.tes");
        program.effects = true;
        let program = Engines::build(&seeds.packaged, &program);
        let shown = seeds.compare(&program, "", "5", &[FLAG, &["--stdout"]].concat());
        assert!(shown.contains(expected), "{name}: {shown}");
        for (flags, expected) in [
            (&[][..], "no provider bound for io.stdout"),
            (FLAG, "no provider bound for io.stdout"),
            (&["--stdout"], "no provider bound for random.system"),
            (
                &["--random-system", "--random-system"],
                "duplicate flag --random-system",
            ),
        ] {
            let shown = seeds.compare(&program, "", "5", flags);
            assert!(shown.contains(expected), "{flags:?}: {shown}");
        }
    }
}

/// A kernel without the system call, or one that forbids it, still has a file.
/// Without any library in front, two seeds differ.
#[test]
fn real_seeds_differ() {
    let seeds = Seeds::new();
    let program = seeds.program(
        "real",
        "use std.random (Key, RandomError, systemSeed)
main() : () → Seq (Result Key RandomError) ← [systemSeed(), systemSeed()]
",
    );
    let mut seen = BTreeSet::new();
    let mut runs = 0;
    for plan in ["", "n", "s"] {
        for (engine, mut command) in program.commands() {
            command.args(FLAG).env_remove("NUMBER");
            if !plan.is_empty() {
                command.env("LD_PRELOAD", &seeds.library).env("SEED", plan);
            }
            let output = packaged::call(&mut command, "");
            let shown = text(&output.stdout).to_owned();
            assert_eq!(
                shown.matches("Ok(").count(),
                2,
                "{engine} {plan}: {output:?}"
            );
            let keys = shown.split("seed").skip(1);
            seen.extend(keys.map(|key| key.split(',').next().unwrap().to_owned()));
            runs += 2;
        }
    }
    assert_eq!(seen.len(), runs, "{seen:?}");
}

/// Whatever allocation is refused, the program ends with a report or by itself,
/// and many seeds and errors keep nothing.
#[test]
fn memory_is_refused_and_released() {
    let seeds = Seeds::new();
    let library = seeds
        .packaged
        .preload("refuse", include_str!("support/refuse.c"));
    let program = seeds.program(
        "refused",
        "use std.random (systemSeed)
use std.io (printOrFail)
main() : () → String ←
  _ ← printOrFail(\"armed\")
  f\"{isOk(systemSeed())}\"
",
    );
    let many = seeds.program(
        "many",
        "use std.random (systemSeed)
use std.seq (range)
turn(total, i) ← total + (if isOk(systemSeed()) then 1 else 2)
main() : () → Int ← fold(turn, 0, range(0, 200000))
",
    );
    for (backend, binary) in &program.builds {
        let mut found = 0;
        for refused in 0..20 {
            let output = Command::new(binary)
                .args(["--stdout", "--random-system"])
                .env("LD_PRELOAD", &library)
                .env("REFUSE", refused.to_string())
                .output()
                .unwrap();
            match output.status.code() {
                // The runtime itself needed this memory.
                None => {}
                Some(0) if text(&output.stdout).contains("true") => found += 1,
                Some(0) if text(&output.stdout).contains("false") => {}
                Some(1) if !output.stderr.is_empty() => {}
                _ => panic!("{backend} {refused}: {output:?}"),
            }
        }
        assert!(found > 0, "{backend}");
    }
    for (backend, binary) in &many.builds {
        let limited = |plan: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "ulimit -v 65536 && exec \"$0\" \"$@\""]);
            command.arg(Path::new(binary)).args(FLAG);
            seeds.source(&mut command, plan, "5");
            command.output().unwrap()
        };
        let output = limited("");
        assert_eq!(
            text(&output.stdout),
            "⟨result: 200000⟩\n",
            "{backend}: {output:?}"
        );
        let output = limited("eeeeeeeeee");
        assert_eq!(
            text(&output.stdout),
            "⟨result: 200010⟩\n",
            "{backend}: {output:?}"
        );
    }
}
