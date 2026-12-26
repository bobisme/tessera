//! `std.io.readText` and `readBytes` in packaged builds, against `tessera run`.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, limited, text};
use std::{
    fs::{self, File},
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::process::{CommandExt as _, ExitStatusExt as _},
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

/// A program for `tessera run` and in each native build.
struct Engines {
    source: PathBuf,
    builds: Vec<(&'static str, PathBuf)>,
}

impl Engines {
    fn new(packaged: &Packaged, name: &str, source: &str) -> Self {
        let mut program = packaged.program(name, source);
        program.effects = true;
        let build = |backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            (backend, binary)
        };
        Self {
            builds: packaged::backends().into_iter().map(build).collect(),
            source: program.source.clone(),
        }
    }

    /// The commands without their input and flags, that of `run` first.
    fn commands(&self) -> Vec<(&'static str, Command)> {
        let mut run = limited(Path::new(TESSERA));
        run.arg("run").arg(&self.source);
        let builds = self.builds.iter();
        let builds = builds.map(|(backend, binary)| (*backend, limited(binary)));
        [("run", run)].into_iter().chain(builds).collect()
    }

    /// Compare what each engine does with this input. Return what `run` did.
    fn compare(&self, args: &[&str], input: &[u8]) -> Output {
        self.compare_on(args, |command| {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // A program that refuses its launch does not read this.
            let _ = child.stdin.take().unwrap().write_all(input);
            child.wait_with_output().unwrap()
        })
    }

    fn compare_on(&self, args: &[&str], call: impl Fn(&mut Command) -> Output) -> Output {
        let mut expected: Option<Output> = None;
        for (engine, mut command) in self.commands() {
            command.args(args).env("CUDA_VISIBLE_DEVICES", "");
            let seen = call(&mut command);
            let Some(expected) = &expected else {
                expected = Some(seen);
                continue;
            };
            let at = format!("{:?} {engine} {args:?}", self.source);
            assert_eq!(text(&seen.stdout), text(&expected.stdout), "{at}: {seen:?}");
            assert_eq!(text(&seen.stderr), text(&expected.stderr), "{at}");
            assert_eq!(seen.status, expected.status, "{at}");
        }
        expected.unwrap()
    }
}

const TEXT: &str =
    "use std.io (readText)\nmain(limit) : Int → Result String IOError ← readText(limit)\n";
const BYTES: &str =
    "use std.io (readBytes)\nmain(limit) : Int → Result Bytes IOError ← readBytes(limit)\n";

#[test]
fn limits_and_encoding_are_those_of_run() {
    let packaged = Packaged::new();
    let programs = [("text", TEXT), ("bytes", BYTES)];
    let programs = programs.map(|(name, source)| Engines::new(&packaged, name, source));
    let input = packaged.dir.path().join("limit");
    let file = input.to_str().unwrap();
    // Longer than a piece of 8 KiB, with a character across its end.
    let long = [&vec![b'x'; 8191][..], "€".as_bytes()].concat();
    let mut seen = std::collections::BTreeSet::new();
    for (bytes, limits) in [
        (&b""[..], &[0, 1, -1][..]),
        (b"abc", &[-1, 0, 2, 3, 4, i64::MAX, i64::MIN]),
        (b"a\r\nb\rc\n\n", &[99]),
        ("λ".as_bytes(), &[1, 2]),
        ("a\u{301}é€😀".as_bytes(), &[2, 3, 5, 9, 12, 99]),
        (b"ab\xffcd", &[1, 2, 3, 99]),
        (b"ab\xc3", &[2, 3, 99]),
        (b"\xf0\x9f\x98", &[1, 3, 9]),
        (b"\xed\xa0\x80", &[9]),
        (b"nul\0nul", &[9]),
        (&long, &[8190, 8191, 8192, 8193, 8194, 99999]),
    ] {
        for limit in limits {
            fs::write(&input, limit.to_string()).unwrap();
            for program in &programs {
                program.compare(&[file, "--stdin"], bytes);
                let output = program.compare(&[file, "--stdin", "--json"], bytes);
                let error = text(&output.stderr);
                let error = error.split("Err(").nth(1).unwrap_or("none");
                seen.insert(error.split([')', '(']).next().unwrap().to_owned());
            }
        }
    }
    let kinds = ["InvalidLimit", "InvalidUtf8", "LimitExceeded", "none"];
    assert!(seen.iter().eq(kinds.iter()), "{seen:?}");
}

/// Every flag and place of the arguments, and which mistake is reported first.
#[test]
fn a_launch_is_refused_as_in_run() {
    let packaged = Packaged::new();
    let with = Engines::new(&packaged, "with", TEXT);
    let without = Engines::new(
        &packaged,
        "without",
        "use std.io (readText)\nmain() : () → Result String IOError ← readText(9)\n",
    );
    let unused = Engines::new(
        &packaged,
        "unused",
        "use std.io (print)\nmain(n) : Int → Result Unit IOError ← print(f\"{n}\")\n",
    );
    let input = packaged.dir.path().join("nine");
    fs::write(&input, "9").unwrap();
    let file = input.to_str().unwrap();
    let missing = packaged.dir.path().join("missing");
    let (gone, root) = (
        missing.to_str().unwrap(),
        format!("--fs-root={}", missing.display()),
    );
    let shown = |output: &Output| text(&output.stderr).to_owned() + text(&output.stdout);
    for (args, expected) in [
        (&[file, "--stdin"][..], "Ok(\"abc\")"),
        (&["--stdin"], "need a file as INPUT"),
        (&["-", "--stdin"], "need a file as INPUT"),
        (&["-", "--stdin", "--json"], "need a file as INPUT"),
        (&["-", &root, "--stdin"], "need a file as INPUT"),
        (&[file, &root, "--stdin"], "--fs-root="),
        (&[file], "no provider bound for io.stdin"),
        (&[gone], "no provider bound for io.stdin"),
        (&[gone, "--stdin"], "missing: No such file"),
        (&[file, "--stdin", "--stdin"], "duplicate flag --stdin"),
    ] {
        let output = with.compare(args, b"abc");
        assert!(shown(&output).contains(expected), "{args:?}: {output:?}");
    }
    let empty = packaged.dir.path().join("empty");
    fs::write(&empty, "").unwrap();
    let empty = empty.to_str().unwrap();
    for args in [&["--stdin"][..], &["-", "--stdin"], &[empty, "--stdin"]] {
        let output = without.compare(args, b"abc");
        assert_eq!(text(&output.stdout), "⟨result: Ok(\"abc\")⟩\n");
    }
    without.compare(&[], b"abc");
    without.compare(&[file, "--stdin"], b"abc");
    // A program that does not read it accepts the flag, with the same rule.
    unused.compare(&[file, "--stdin", "--stdout"], b"abc");
    let output = unused.compare(&["-", "--stdin", "--stdout"], b"5");
    assert!(shown(&output).contains("need a file as INPUT"));
    unused.compare(&["-", "--stdout"], b"5");
}

/// Each launch with some of the providers reports the first step that has none.
/// The three programs need them in different orders, also in a branch and in a
/// function that is not reached.
#[test]
fn every_set_of_missing_providers_is_reported_as_in_run() {
    const HEAD: &str = "use std.io (readText, printOrFail, printError)
use std.fs as fs
use std.cli as cli
use std.time as clock
now(unit) ← clock.after(clock.monotonicNow(), clock.seconds(0))
late(unit) : Unit → Unit ← clock.sleepUntil(now(()))
";
    let packaged = Packaged::new();
    let input = packaged.dir.path().join("empty");
    fs::write(&input, "").unwrap();
    let root = format!("--fs-root={}", packaged.dir.path().display());
    let flags = [
        &["--stdin"][..],
        &["--stdout"],
        &["--stderr"],
        &["--args"],
        &[&root, "--read=empty"],
        &["--clock-monotonic", "--timer"],
    ];
    let programs = [
        "main() : () → Unit ←
  a ← readText(9)
  _ ← printOrFail(\"b\")
  _ ← discard(printError(\"c\"))
  _ ← discard(cli.args())
  _ ← discard(fs.tryReadBytes(\"empty\", 1))
  late(())
",
        "main() : () → Unit ←
  _ ← late(())
  _ ← discard(fs.tryReadBytes(\"empty\", 1))
  _ ← discard(cli.args())
  _ ← discard(printError(\"c\"))
  _ ← printOrFail(\"b\")
  discard(readText(9))
",
        "odd(n) ← if n > 5 then readText(n) else Ok(\"few\")
main() : () → Unit ←
  _ ← discard(cli.args())
  _ ← discard(odd(length(\"abc\")))
  _ ← if length(\"a\") > 3 then late(()) else ()
  _ ← match fs.tryReadBytes(\"empty\", 1)
    Ok(_) → printOrFail(\"read\")
    Err(_) → discard(printError(\"not\"))
  ()
",
    ];
    let programs: Vec<_> = (programs.iter().enumerate())
        .map(|(n, body)| Engines::new(&packaged, &format!("p{n}"), &format!("{HEAD}{body}")))
        .collect();
    let file = input.to_str().unwrap();
    packaged::each(&programs, |program| {
        let mut started = 0;
        for set in 0..1 << flags.len() {
            let given = (flags.iter().enumerate()).filter(|(at, _)| set >> at & 1 != 0);
            let given = given.flat_map(|(_, flags)| flags.iter().copied());
            let args: Vec<_> = [file].into_iter().chain(given).collect();
            let output = program.compare(&args, b"in");
            program.compare(&[&args[..], &["--json"]].concat(), b"in");
            started += usize::from(output.status.success());
        }
        assert_eq!(started, 1, "only the launch with all of them starts");
    });
}

/// Two reads in turn: what is left after a refused read, and the end.
#[test]
fn a_later_read_goes_on_where_the_last_one_ended() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "twice",
        "use std.io (readText, readBytes)
main(a, b) : Int × Int → (Result String IOError, Result Bytes IOError, Result String IOError) ←
  first ← readText(a)
  second ← readBytes(b)
  (first, second, readText(1))
",
    );
    let input = packaged.dir.path().join("limits");
    let bytes: Vec<u8> = (0..20_000).map(|n| b'a' + (n % 26) as u8).collect();
    for (limits, len) in [
        ("[2, 9]", 7),
        ("[7, 9]", 7),
        ("[0, 0]", 3),
        ("[8191, 9]", 8195),
        ("[8192, 9]", 8196),
        ("[9000, 9]", 9001),
        ("[9000, 9]", 9010),
        ("[-1, 3]", 3),
    ] {
        fs::write(&input, limits).unwrap();
        program.compare(&[input.to_str().unwrap(), "--stdin"], &bytes[..len]);
    }
}

/// Input that comes in pieces, with a pause at each place. The reader sees a
/// character in two parts.
#[test]
fn input_can_come_in_pieces() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "pieces",
        "use std.io (readText)\nmain() : () → Result String IOError ← readText(12)\n",
    );
    let bytes = "aé€😀".as_bytes();
    let cuts: Vec<_> = (1..bytes.len()).collect();
    packaged::each(&cuts, |&cut| {
        let output = program.compare_on(&["--stdin"], |command| {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            for piece in [&bytes[..cut], &bytes[cut..]] {
                stdin.write_all(piece).unwrap();
                std::thread::sleep(Duration::from_millis(60));
            }
            drop(stdin);
            child.wait_with_output().unwrap()
        });
        assert_eq!(text(&output.stdout), "⟨result: Ok(\"aé€😀\")⟩\n", "{cut}");
    });
}

/// A closed descriptor, one that does not block, a directory, a file that is
/// only written, a file, and a file that was read in part.
#[test]
fn odd_descriptors_give_the_same_errors() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "odd",
        "use std.io (readText)\nmain() : () → Result String IOError ← readText(12)\n",
    );
    let root = packaged.dir.path();
    let path = root.join("six");
    fs::write(&path, "sixsix").unwrap();
    let granted = format!("--fs-root={}", root.display());
    let run = |stdin: &dyn Fn(&mut Command)| {
        // The root is opened first, and must not become standard input.
        let output = program.compare_on(&["--stdin", &granted], |command| {
            stdin(command);
            command.output().unwrap()
        });
        text(&output.stdout).to_owned() + text(&output.stderr)
    };
    let closed = run(&|command| {
        // SAFETY: `close` may be called between `fork` and `exec`.
        unsafe {
            command.pre_exec(|| {
                libc::close(0);
                Ok(())
            })
        };
    });
    // Rust opens /dev/null there before `main`.
    assert!(closed.contains("Ok(\"\")"), "{closed}");
    let mut ends = [0; 2];
    // SAFETY: `ends` has room for both descriptors, which are then owned.
    let [empty, _writer] = unsafe {
        assert_eq!(
            libc::pipe2(ends.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC),
            0
        );
        ends.map(|end| OwnedFd::from_raw_fd(end))
    };
    let waiting = run(&|command| {
        command.stdin(empty.try_clone().unwrap());
    });
    assert!(waiting.contains("Err(NoProgress)"), "{waiting}");
    let directory = run(&|command| {
        command.stdin(File::open(root).unwrap());
    });
    assert!(directory.contains("Err(Unavailable)"), "{directory}");
    let written = run(&|command| {
        command.stdin(File::options().write(true).open(&path).unwrap());
    });
    assert!(written.contains("Err(Unavailable)"), "{written}");
    let file = run(&|command| {
        command.stdin(File::open(&path).unwrap());
    });
    assert!(file.contains("Ok(\"sixsix\")"), "{file}");
    let rest = run(&|command| {
        let mut file = File::open(&path).unwrap();
        file.read_exact(&mut [0; 3]).unwrap();
        command.stdin(file);
    });
    assert!(rest.contains("Ok(\"six\")"), "{rest}");
}

/// The right of a package, of a task and of the task above it.
#[test]
fn a_missing_right_is_denied_as_in_run() {
    let packaged = Packaged::new();
    let body = "use std.task as task
use std.io (readText)
got(r) ← match r
  Ok(t) → t
  Err(e) → f\"{e}\"
kid(limit, unit) : Int × Unit → String ← got(readText(limit))
below(limit, unit) : Int × Unit → String ← task.both(kid(limit), unit ↦ 1, [\"io.stdin\"]).0
main(case) : Int → String ←
  if case = 0 then got(readText(9))
  else if case = 1 then task.both(kid(9), unit ↦ 1, []).0
  else if case = 2 then task.both(kid(-1), unit ↦ 1, []).0
  else if case = 3 then task.both(kid(9), unit ↦ 1, [\"io.stdout\", \"io.stdin\"]).0
  else if case = 4 then task.both(below(9), unit ↦ 1, [\"io.stdin\"]).0
  else task.scope(unit ↦ getOr(task.join(task.spawn(kid(-1), [\"io.stdin\"])), \"none\"))
";
    let input = packaged.dir.path().join("case");
    let file = input.to_str().unwrap();
    let alone = Engines::new(&packaged, "rights", body);
    let package = packaged.dir.path().join("small");
    fs::create_dir_all(package.join("src")).unwrap();
    let manifest =
        "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"1\"\n\n[grants]\n";
    for (granted, manifest) in [
        (false, format!("{manifest}stdout = true\n")),
        (true, format!("{manifest}stdin = true\n")),
    ] {
        fs::write(package.join("tessera.toml"), manifest).unwrap();
        fs::write(package.join("src/main.tes"), body).unwrap();
        let mut program = packaged.program(if granted { "granted" } else { "refused" }, body);
        program.source = package.join("src/main.tes");
        program.effects = true;
        let builds = packaged::backends().into_iter().map(|backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{backend}: {built:?}");
            (backend, binary)
        });
        let program = Engines {
            builds: builds.collect(),
            source: program.source.clone(),
        };
        for case in 0..6 {
            fs::write(&input, case.to_string()).unwrap();
            let output = program.compare(&[file, "--stdin"], b"in");
            let denied = text(&output.stdout).contains("Denied");
            assert_eq!(
                denied,
                !granted || matches!(case, 1 | 2),
                "{case}: {output:?}"
            );
        }
    }
    for case in 0..6 {
        fs::write(&input, case.to_string()).unwrap();
        alone.compare(&[file, "--stdin"], b"in");
    }
}

/// What an engine printed and when, and how it ended. Input is held open and a
/// signal comes as `events` say.
struct Timeline {
    lines: Vec<(Duration, String)>,
    end: (Option<i32>, Option<i32>),
}

enum Event {
    Write(&'static [u8]),
    Close,
    Signal(i32),
}

/// Milliseconds after the program has said that it reads.
fn timeline(mut command: Command, events: &[(u64, Event)]) -> Timeline {
    command.args(["--stdin", "--stdout", "--timer", "--clock-monotonic"]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    stdout.read_line(&mut first).unwrap();
    assert_eq!(first, "reads\n");
    let start = Instant::now();
    let reader = std::thread::spawn(move || {
        let lines = stdout.lines().map(|line| (start.elapsed(), line.unwrap()));
        lines.collect::<Vec<_>>()
    });
    for (at, event) in events {
        std::thread::sleep(Duration::from_millis(*at).saturating_sub(start.elapsed()));
        match event {
            // The program may have ended.
            Event::Write(bytes) => drop(stdin.as_mut().unwrap().write_all(bytes)),
            Event::Close => stdin = None,
            // `limited` passes it on, as `timeout` does, to its own child.
            Event::Signal(signal) => {
                let target = inner(child.id() as i32);
                // SAFETY: this only sends a signal.
                unsafe { libc::kill(target, *signal) };
            }
        }
    }
    let status = child.wait().unwrap();
    drop(stdin);
    let lines = reader.join().unwrap();
    // `timeout` ends by the signal of its child, or with 128 and its number.
    let code = status.code();
    Timeline {
        lines,
        end: (code, status.signal()),
    }
}

/// The program that `timeout` started.
fn inner(outer: i32) -> i32 {
    let children = format!("/proc/{outer}/task/{outer}/children");
    let text = fs::read_to_string(children).unwrap_or_default();
    text.split_whitespace()
        .next()
        .map_or(outer, |pid| pid.parse().unwrap())
}

#[test]
fn a_blocked_read_holds_up_tasks_and_ends_with_the_signals_of_run() {
    const HEAD: &str = r#"use std.task as task
use std.task (Failed, Cancelled)
use std.io (readText, printOrFail as print)
use std.time as clock
rest(n) : Int → Unit ← clock.sleep(clock.milliseconds(n))
got(r) : Result String IOError → String ← match r
  Ok(t) → f"got {t}"
  Err(e) → f"{e}"
reads(unit) : Unit → Int ←
  _ ← print("reads")
  _ ← print(got(readText(99)))
  1
ticks(unit) : Unit → Int ←
  _ ← rest(100)
  _ ← print("tick")
  2
how(o) ← match o
  Ok(_) → "ok"
  Err(Failed) → "failed"
  Err(Cancelled) → "cancelled"
undo(n, o) ← print(f"release {how(o)}")
work(n) : Int → Unit ← print("work")
end(r) ← print("shutdown")
soon(unit) ← clock.after(clock.monotonicNow(), clock.milliseconds(100))
unit(n) : Int → Unit ← ()
"#;
    const RIGHTS: &str = r#"["io.stdin", "io.stdout", "time.timer", "time.monotonic"]"#;
    use Event::{Close, Signal, Write};
    use libc::{SIGINT, SIGTERM};
    let packaged = Packaged::new();
    /// A name, the program, what happens when, and what it prints after that.
    type Case = (
        &'static str,
        &'static str,
        Vec<(u64, Event)>,
        &'static [&'static str],
    );
    let cases: Vec<Case> = vec![
        (
            "beside",
            "main() : () → (Int, Int) ← task.both(ticks, reads, RI)",
            vec![(200, Write(b"x")), (400, Close)],
            &["got x", "tick", "⟨result: (2, 1)⟩"],
        ),
        (
            "deadline",
            "main() : () → String ← match task.bothUntil(reads, unit ↦ 1, RI, soon(()))\n  Some(_) → \"in time\"\n  None → \"late\"",
            vec![(400, Close)],
            &["got ", "⟨result: \"late\"⟩"],
        ),
        (
            "plain",
            "main() : () → Int ← reads(())",
            vec![(200, Signal(SIGTERM)), (600, Close)],
            &[],
        ),
        (
            "bracket",
            "main() : () → Int ← task.bracket(1, n ↦ reads(()), undo)",
            vec![(100, Write(b"part")), (200, Signal(SIGTERM)), (600, Close)],
            &["release cancelled"],
        ),
        (
            "interrupted",
            "main() : () → Int ← task.bracket(1, n ↦ reads(()), undo)",
            vec![(200, Signal(SIGINT)), (600, Close)],
            &["release cancelled"],
        ),
        (
            "finished",
            "main() : () → Int ← task.bracket(1, n ↦ reads(()), undo)",
            vec![(100, Write(b"all")), (200, Close)],
            &["got all", "release ok", "⟨result: 1⟩"],
        ),
        (
            "in-a-release",
            "main() : () → Int ← task.bracket(1, n ↦ n, (n, o) ↦ unit(reads(())))",
            vec![(200, Signal(SIGTERM)), (500, Write(b"y")), (600, Close)],
            &["got y"],
        ),
        (
            "in-next",
            "main() : () → Unit ← task.serve(reads, work, end)",
            vec![(200, Signal(SIGTERM)), (600, Close)],
            &["shutdown", "⟨result: ()⟩"],
        ),
        (
            "task-in-next",
            "main() : () → Unit ← task.serve(unit ↦ task.both(ticks, reads, RI).1, work, end)",
            vec![(300, Signal(SIGTERM)), (600, Close)],
            &["shutdown", "⟨result: ()⟩"],
        ),
        (
            "in-work",
            "main() : () → Unit ← task.serve(unit ↦ 1, n ↦ unit(reads(())), end)",
            vec![(200, Signal(SIGTERM)), (500, Write(b"z")), (600, Close)],
            &["got z", "shutdown", "⟨result: ()⟩"],
        ),
        (
            "in-work-twice",
            "main() : () → Unit ← task.serve(unit ↦ 1, n ↦ unit(reads(())), end)",
            vec![(200, Signal(SIGTERM)), (500, Signal(SIGTERM)), (900, Close)],
            &[],
        ),
    ];
    packaged::each(&cases, |(name, body, events, expected)| {
        let body = body.replace("RI", RIGHTS);
        let program = Engines::new(&packaged, name, &format!("{HEAD}{body}\n"));
        let mut run: Option<Timeline> = None;
        for (engine, command) in program.commands() {
            let seen = timeline(command, events);
            let lines: Vec<_> = seen.lines.iter().map(|(_, line)| line.as_str()).collect();
            assert_eq!(&lines, expected, "{name} {engine}");
            let (last, _) = events.last().unwrap();
            let when = |line: &Timeline| line.lines.last().map(|(at, _)| *at);
            if let Some(run) = &run {
                assert_eq!(seen.end, run.end, "{name} {engine}");
                // Both end with the same event: before the input does, or by it.
                let early = |line| when(line).map(|at| at < Duration::from_millis(*last));
                assert_eq!(
                    early(&seen),
                    early(run),
                    "{name} {engine}: {:?}",
                    seen.lines
                );
            } else {
                run = Some(seen);
            }
        }
    });
}

/// Sends SIGTERM at the end of the read of standard input with this number.
const SIGNAL: &str = r#"
#define _GNU_SOURCE
#include <signal.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>
ssize_t read(int file, void *bytes, size_t n) {
    static int reads;
    const char *at = getenv("SIGNAL_AT");
    ssize_t done = syscall(SYS_read, file, bytes, n);
    if (file == 0 && at && ++reads == atoi(at)) raise(SIGTERM);
    return done;
}
"#;

/// A signal just as a read ends. If that was the last one, the loop still gets
/// the text and works on it. A bracket does not: its task is cancelled.
#[test]
fn a_signal_at_the_end_of_a_read_loses_no_result() {
    const HEAD: &str = "use std.task as task
use std.io (readText, printOrFail as print)
got(r) : Result String IOError → String ← match r
  Ok(t) → f\"got {t}\"
  Err(e) → f\"{e}\"
next(unit) : Unit → String ← got(readText(99))
";
    let packaged = Packaged::new();
    let library = packaged.preload("signal", SIGNAL);
    for (name, body, ends) in [
        (
            "loop",
            "main() : () → Unit ← task.serve(next, t ↦ print(f\"work {t}\"), r ↦ print(\"shutdown\"))\n",
            [
                "shutdown\n⟨result: ()⟩\n",
                "work got abc\nshutdown\n⟨result: ()⟩\n",
            ],
        ),
        (
            "bracket",
            "main() : () → String ← task.bracket(1, n ↦ next(()), (n, o) ↦ print(\"released\"))\n",
            ["released\n", "released\n"],
        ),
    ] {
        let program = Engines::new(&packaged, name, &format!("{HEAD}{body}"));
        // The first read has the text, and the second finds the end.
        for (at, end) in [("1", ends[0]), ("2", ends[1])] {
            for (engine, mut command) in program.commands() {
                command.args(["--stdin", "--stdout"]);
                // Not in the shell and in `timeout`, which read nothing here.
                command.env("LD_PRELOAD", &library).env("SIGNAL_AT", at);
                let output = packaged::call(&mut command, "abc");
                assert_eq!(
                    text(&output.stdout),
                    end,
                    "{name} {engine} {at}: {output:?}"
                );
            }
        }
    }
}

/// Every read of standard input fails with the error `READ_ERROR`.
const FAILING: &str = r#"
#define _GNU_SOURCE
#include <errno.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>
ssize_t read(int file, void *bytes, size_t n) {
    const char *error = getenv("READ_ERROR");
    if (file == 0 && error) {
        errno = atoi(error);
        return -1;
    }
    return syscall(SYS_read, file, bytes, n);
}
"#;

#[test]
fn errors_of_the_system_are_those_of_run() {
    let packaged = Packaged::new();
    let library = packaged.preload("failing", FAILING);
    let program = Engines::new(
        &packaged,
        "failing",
        "use std.io (readText)\nmain() : () → Result String IOError ← readText(9)\n",
    );
    for (error, expected) in [
        (libc::EACCES, "Denied"),
        (libc::EPERM, "Denied"),
        (libc::EIO, "Unavailable"),
        (libc::EAGAIN, "NoProgress"),
        // Sixteen in a row.
        (libc::EINTR, "Interrupted"),
    ] {
        let output = program.compare_on(&["--stdin"], |command| {
            command.env("LD_PRELOAD", &library);
            packaged::call(command.env("READ_ERROR", error.to_string()), "abc")
        });
        let expected = format!("entry returned Err({expected})\n");
        assert_eq!(text(&output.stderr), expected);
    }
}

/// Sends SIGTERM when a read finds the end of the input. When the program then
/// ends itself, says how many large blocks it still has.
const KEPT: &str = r#"
#define _GNU_SOURCE
#include <malloc.h>
#include <signal.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <unistd.h>
static int sent;
int raise(int signal) {
    if (sent) {
        char line[64];
        int n = snprintf(line, sizeof line, "large blocks: %zu\n", mallinfo2().hblks);
        syscall(SYS_write, 2, line, n);
    }
    return syscall(SYS_tgkill, getpid(), gettid(), signal);
}
ssize_t read(int file, void *bytes, size_t n) {
    ssize_t done = syscall(SYS_read, file, bytes, n);
    if (file == 0 && done == 0 && !sent) {
        raise(SIGTERM);
        sent = 1;
    }
    return done;
}
"#;

/// A signal cancels the task just when it has read everything. Nothing takes the
/// text then, and it is released.
#[test]
fn a_cancelled_read_keeps_nothing() {
    let packaged = Packaged::new();
    let library = packaged.preload("kept", KEPT);
    let program = Engines::new(
        &packaged,
        "kept",
        "use std.task as task
use std.io (readText, printOrFail as print)
all(n) : Int → Int ← match readText(9999999)
  Ok(t) → length(t)
  Err(_) → 0
main() : () → Int ← task.bracket(1, all, (n, o) ↦ print(\"released\"))
",
    );
    let input = "x".repeat(1 << 20);
    for (backend, binary) in &program.builds {
        let mut command = Command::new(binary);
        command
            .args(["--stdin", "--stdout"])
            .env("LD_PRELOAD", &library);
        command.env("GLIBC_TUNABLES", "glibc.malloc.mmap_threshold=200000");
        let output = packaged::call(&mut command, &input);
        assert_eq!(output.status.signal(), Some(libc::SIGTERM), "{output:?}");
        assert_eq!(text(&output.stdout), "released\n", "{backend}");
        assert_eq!(text(&output.stderr), "large blocks: 0\n", "{backend}");
    }
}

/// A program that also has sockets gets another launcher. `tessera run` binds no
/// network, so the expected results stand here.
#[test]
fn a_program_with_sockets_reads_its_input() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "sockets",
        "use std.io (readText)
use std.http (get)
asks(url) : String → Result Int IOError ←
  answer ← get(url, 9)?
  Ok(length(answer.body))
main() : () → Result Int IOError ←
  url ← readText(20)?
  if url = \"\" then Ok(0) else asks(url)
",
    );
    for (flags, input, expected) in [
        (&["--network", "--stdin"][..], "", "⟨result: Ok(0)⟩\n"),
        (
            &["--network", "--stdin"],
            "http://127.0.0.1:9/",
            "entry returned Err(Denied)\n",
        ),
        (
            &["--network", "--stdin"],
            "longer than twenty bytes",
            "entry returned Err(LimitExceeded)\n",
        ),
        (&["--network"], "", "no provider bound for io.stdin\n"),
        (&["--stdin"], "", "no provider bound for net.connect\n"),
        (&[], "", "no provider bound for io.stdin\n"),
    ] {
        for (backend, binary) in &program.builds {
            let output = packaged::call(limited(binary).args(flags), input);
            let shown = text(&output.stdout).to_owned() + text(&output.stderr);
            assert_eq!(shown, expected, "{backend} {flags:?} {input}");
        }
    }
}

/// Such a read is no wait of the scheduler, so a task can do it while it has a
/// file open.
#[test]
fn a_task_reads_inside_its_own_file() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "inside",
        "use std.task as task
use std.fs as fs
use std.io (readText)
both(f) ←
  a ← fs.readUpTo(2, f)?
  t ← readText(9)?
  b ← fs.readUpTo(9, f)?
  Ok(f\"{length(a)} {t} {length(b)}\")
kid(unit) : Unit → Result String IOError ← fs.withFile(\"data\", ReadOnly, both)
main() : () → Result String IOError ← task.both(kid, unit ↦ 1, [\"fs.readFile\", \"io.stdin\"]).0
",
    );
    fs::write(packaged.dir.path().join("data"), "hello").unwrap();
    let root = format!("--fs-root={}", packaged.dir.path().display());
    let output = program.compare(&["--stdin", &root, "--read=data"], b"in");
    assert_eq!(text(&output.stdout), "⟨result: Ok(\"2 in 3\")⟩\n");
    program.compare(&["--stdin", &root, "--read=data"], b"longer than nine");
}

/// Whatever allocation is refused, the program ends with a report or by itself.
#[test]
fn a_refused_allocation_is_reported() {
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let program = Engines::new(
        &packaged,
        "refused",
        "use std.io (readText, printOrFail)
main() : () → String ←
  _ ← printOrFail(\"armed\")
  match readText(99999)
    Ok(t) → f\"{length(t)}\"
    Err(e) → f\"{e}\"
",
    );
    let input = packaged.dir.path().join("long");
    fs::write(&input, vec![b'x'; 20_000]).unwrap();
    for (backend, binary) in &program.builds {
        let mut unavailable = 0;
        for refused in 0..40 {
            let output = Command::new(binary)
                .args(["--stdin", "--stdout"])
                .stdin(File::open(&input).unwrap())
                .env("LD_PRELOAD", &library)
                .env("REFUSE", refused.to_string())
                .output()
                .unwrap();
            let shown = text(&output.stdout);
            match output.status.code() {
                // The runtime itself needed this memory.
                None => {}
                Some(0) if shown.contains("\"20000\"") => {}
                Some(0) if shown.contains("Unavailable") => unavailable += 1,
                Some(1) if !output.stderr.is_empty() => {}
                _ => panic!("{backend} {refused}: {output:?}"),
            }
        }
        assert!(unavailable > 0, "{backend}");
    }
}

/// Reading many times keeps nothing, also if the task that reads is cancelled.
#[test]
fn what_is_read_is_released() {
    let packaged = Packaged::new();
    let program = Engines::new(
        &packaged,
        "many",
        "use std.io (readBytes)
use std.seq (range)
turn(total, i) ← match readBytes(1000)
  Ok(b) → total + length(b)
  Err(_) → total + 1
main(n) : Int → Int ← fold(turn, 0, range(0, n))
",
    );
    let input = packaged.dir.path().join("turns");
    fs::write(&input, "3000").unwrap();
    let mut large = tempfile::tempfile().unwrap();
    large.write_all(&vec![7; 3000 * 1001 + 500]).unwrap();
    for (backend, binary) in &program.builds {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "ulimit -v 65536 && exec \"$0\" \"$@\""]);
        command.arg(binary).arg(&input).arg("--stdin");
        // SAFETY: this moves the offset of a file that this test owns.
        unsafe { libc::lseek(large.as_raw_fd(), 0, libc::SEEK_SET) };
        let output = command.stdin(large.try_clone().unwrap()).output().unwrap();
        assert_eq!(
            text(&output.stdout),
            "⟨result: 3000⟩\n",
            "{backend}: {output:?}"
        );
    }
}
