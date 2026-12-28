//! Ctrl-C, SIGTERM and SIGHUP end serve loops, and cancel a program that holds
//! something, so that it is released, in `tessera run`, in stock builds and in
//! packaged ones.
//! `task_serve.rs` and `task_cancellation.rs` stop many more programs, on an
//! exact clock.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

#[path = "support/engines.rs"]
mod engines;
#[path = "support/rust_backend.rs"]
mod rust_backend;
#[cfg(feature = "native-cranelift")]
#[path = "support/same_clock.rs"]
mod same_clock;

use engines::{Engines, STOPPED};
#[cfg(feature = "native-cranelift")]
use std::collections::BTreeSet;
use std::{
    fs,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::{fd::FromRawFd as _, unix::process::ExitStatusExt as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

const PROGRAM: &str = r#"use std.task
use std.task (Failed, Cancelled, Interrupted, Terminated, Disconnected, Requested)
use std.time as clock
use std.io (printOrFail as print, readText)
use std.math (remainder)

rest(ms: Int) → Unit ← clock.sleep(clock.milliseconds(ms))

undo(ms, name, outcome) ←
  _ ← match outcome
    Ok(_) → print(f"{name} ok")
    Err(Failed) → print(f"{name} failed")
    Err(Cancelled) → print(f"{name} cancelled")
  _ ← rest(ms)
  print(f"{name} released")

work(ms: Int, name: String) → Int ←
  _ ← print(f"{name} works")
  _ ← rest(ms)
  1

hold(name: String, unit: Unit) → Int ← task.bracket(name, work(60000), undo(20))

sides(name: String) → Int ←
  both ← task.both(hold("left"), hold("right"), ["io.stdout", "time.timer"])
  both.0

"#;

/// `busy` holds nothing, and works for much longer than any test.
const MAIN: &str = r#"
busy(name: String) → Int ←
  _ ← print(f"{name} works")
  iterate(n ↦ remainder(n * n + 1, 1000003), 100000000000, 1)

until(name: String) → Int ←
  _ ← print(f"{name} works")
  _ ← clock.sleepUntil(clock.after(clock.monotonicNow(), clock.seconds(60)))
  1

next(ms, name, unit) ←
  _ ← print(f"{name} waits")
  rest(ms)

handle(ms, name, item) ←
  _ ← print(f"{name} begins")
  _ ← rest(ms)
  print(f"{name} ends")

leave(name, reason) ← match reason
  Interrupted → print(f"{name} interrupted")
  Terminated → print(f"{name} terminated")
  Disconnected → print(f"{name} disconnected")
  Requested → print(f"{name} requested")

served(idle: Int, ms: Int, name: String) → Int ←
  _ ← task.serve(next(idle, name), handle(ms, name), leave(name))
  1

main(case: Int) → Int ←
  if case = 0 then busy("nothing")
  else if case = 1 then hold("a", ())
  else if case = 2 then task.bracket("outer", sides, undo(20))
  else if case = 3 then task.bracket("slow", work(60000), undo(60000))
  else if case = 5 then task.bracket("loop", served(20, 300), undo(20))
  else if case = 6 then served(60000, 0, "idle")
  else if case = 7 then task.bracket("long", served(0, 60000), undo(20))
  else if case = 8 then task.bracket("steady", served(0, 600), undo(20))
  else if case = 9 then task.bracket("until", until, undo(20))
  else task.bracket("short", work(300), undo(20))
"#;

/// A signal after this time is another request, although a busy machine may have
/// delivered the one before late.
const LATER: Duration = Duration::from_millis(700);

fn source(dir: &Path, main: &str) -> PathBuf {
    let path = dir.join("main.tes");
    fs::write(&path, format!("{PROGRAM}{main}")).unwrap();
    path
}

/// `MAIN` in each packaged build.
#[cfg(feature = "native-cranelift")]
fn packaged_builds() -> (same_clock::packaged::Packaged, Vec<PathBuf>) {
    use same_clock::packaged::{self, Packaged};
    let packaged = Packaged::new();
    let mut program = packaged.program("main", &format!("{PROGRAM}{MAIN}"));
    program.effects = true;
    let build = |backend| {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        binary
    };
    let binaries = packaged::backends().into_iter().map(build).collect();
    (packaged, binaries)
}

/// A program that runs until it is sent a signal.
struct Running {
    child: Child,
    stdout: BufReader<ChildStdout>,
    text: String,
    start: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    fn new(command: &mut Command, input: &str) -> Self {
        let mut child = command
            .args(["--stdout", "--timer", "--clock-monotonic"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        Self::started(child)
    }

    fn started(mut child: Child) -> Self {
        Self {
            stdout: BufReader::new(child.stdout.take().unwrap()),
            child,
            text: String::new(),
            start: Instant::now(),
        }
    }

    fn wait_for(&mut self, line: &str) {
        while !self.text.ends_with(&format!("{line}\n")) {
            let count = self.stdout.read_line(&mut self.text).unwrap();
            assert_ne!(count, 0, "no {line:?} in {:?}", self.text);
        }
    }

    /// Read at least `count` lines of `SWITCHING`, up to one at which two tasks
    /// hold something.
    #[cfg(feature = "native-cranelift")]
    fn wait_until_held(&mut self, count: usize) {
        let mut open = 0;
        for line in 1.. {
            let from = self.text.len();
            let read = self.stdout.read_line(&mut self.text).unwrap();
            assert_ne!(read, 0, "never two at a time: {:?}", self.text);
            match self.text.as_bytes()[from] {
                b'+' => open += 1,
                b'-' => open -= 1,
                _ => {}
            }
            if line >= count && open > 1 {
                return;
            }
        }
    }

    fn send(&self, signal: i32) {
        let pid = self.child.id().try_into().unwrap();
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    }

    /// The only child of the process that was started here.
    fn inner(&self) -> i32 {
        let pid = self.child.id();
        let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
        children.unwrap().trim().parse().unwrap()
    }

    /// What the program printed, and the signal that ended it.
    fn end(self) -> (String, Option<i32>) {
        let (text, status) = self.status();
        (text, status.signal())
    }

    fn status(mut self) -> (String, ExitStatus) {
        self.stdout.read_to_string(&mut self.text).unwrap();
        let status = self.child.wait().unwrap();
        let elapsed = self.start.elapsed();
        // The programs would wait for 60 s.
        assert!(elapsed < Duration::from_secs(40), "a wait did not end");
        (self.text.trim_end().replace('\n', " / "), status)
    }
}

/// Send signals to `MAIN`, which `command` starts.
fn check_signals(command: impl Fn() -> Command) {
    let start = |case: &str, line| {
        let mut running = Running::new(&mut command(), case);
        running.wait_for(line);
        running
    };
    let ended = |text: &str, signal| (text.to_owned(), Some(signal));

    // Nothing is held, so the program ends at once.
    let program = start("0", "nothing works");
    program.send(libc::SIGTERM);
    assert_eq!(program.end(), ended("nothing works", libc::SIGTERM));

    // `timeout` sends its signal twice. That is one request.
    let mut program = start("1", "a works");
    program.send(libc::SIGINT);
    program.wait_for("a cancelled");
    program.send(libc::SIGINT);
    let released = "a works / a cancelled / a released";
    assert_eq!(program.end(), ended(released, libc::SIGINT));

    let program = start("2", "right works");
    program.send(libc::SIGHUP);
    let (text, signal) = program.end();
    assert_eq!(signal, Some(libc::SIGHUP));
    for name in ["left", "right", "outer"] {
        assert_eq!(text.matches(&format!("{name} released")).count(), 1);
    }
    assert!(text.ends_with(" / outer cancelled / outer released"));

    // A signal also ends a wait for a deadline.
    let program = start("9", "until works");
    program.send(libc::SIGTERM);
    let released = "until works / until cancelled / until released";
    assert_eq!(program.end(), ended(released, libc::SIGTERM));

    // Another signal later does not wait for the release.
    let mut program = start("3", "slow works");
    program.send(libc::SIGTERM);
    program.wait_for("slow cancelled");
    std::thread::sleep(LATER);
    program.send(libc::SIGINT);
    let unreleased = "slow works / slow cancelled";
    assert_eq!(program.end(), ended(unreleased, libc::SIGINT));

    // `nohup` starts a program with SIGHUP ignored.
    let inner = command();
    let mut nohup = Command::new("nohup");
    nohup.arg(inner.get_program()).args(inner.get_args());
    let mut program = Running::new(&mut nohup, "4");
    program.wait_for("short works");
    program.send(libc::SIGHUP);
    let whole = "short works / short ok / short released / ⟨result: 1⟩";
    assert_eq!(program.end(), (whole.to_owned(), None));

    // A serve loop finishes its work, and the program ends normally.
    let program = start("5", "loop begins");
    program.send(libc::SIGINT);
    program.send(libc::SIGINT); // Too soon to be another request.
    let finished = "loop waits / loop begins / loop ends / loop interrupted / \
                    loop ok / loop released / ⟨result: 1⟩";
    assert_eq!(program.end(), (finished.to_owned(), None));

    let program = start("6", "idle waits");
    std::thread::sleep(Duration::from_millis(50)); // Now it sleeps.
    program.send(libc::SIGHUP);
    let finished = "idle waits / idle disconnected / ⟨result: 1⟩";
    assert_eq!(program.end(), (finished.to_owned(), None));

    // Another signal later cancels the work.
    let program = start("7", "long begins");
    program.send(libc::SIGTERM);
    std::thread::sleep(LATER);
    program.send(libc::SIGTERM);
    let released = "long waits / long begins / long cancelled / long released";
    assert_eq!(program.end(), ended(released, libc::SIGTERM));
}

#[test]
fn signals_stop_tessera_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = source(dir.path(), MAIN);
    check_signals(|| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command.arg("run").arg(&path).arg("-");
        command
    });
}

#[test]
fn signals_stop_a_stock_build() {
    let Some(rust) = rust_backend::asked() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("main");
    let build = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["build", "--backend", rust])
        .arg(source(dir.path(), MAIN))
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    check_signals(|| Command::new(&binary));
}

#[cfg(feature = "native-cranelift")]
#[test]
fn signals_stop_packaged_builds() {
    let (_packaged, binaries) = packaged_builds();
    for binary in &binaries {
        check_signals(|| {
            let mut command = Command::new(binary);
            command.arg("-");
            command
        });
    }
}

/// Tasks open and close brackets all the time. Wherever the signal comes, each
/// thing that a task holds is released once, and nothing else is printed. The
/// program says what it holds, and the signal comes after one of these lines, so
/// a slow machine changes nothing. Where exactly it comes is still chance.
/// Therefore this goes on until it has cancelled several tasks often enough.
#[cfg(feature = "native-cranelift")]
#[test]
fn a_signal_at_any_moment_releases_everything_once() {
    const SWITCHING: &str = r#"
turns(n: Int) → Int ← iterate(turn, n, 0)
turn(n: Int) → Int ←
  _ ← task.yield()
  n + 1
use1(i, name) ←
  _ ← print(f"+{name}")
  _ ← turns(remainder(i, 5))
  if remainder(i, 3) = 0 then clock.sleep(clock.nanoseconds(20000)) else ()
free(name, outcome) ←
  _ ← turns(2)
  _ ← match outcome
    Err(Cancelled) → print(f"!{name}")
    _ → ()
  print(f"-{name}")
round(name: String, n: Int, i: Int) → Int ←
  _ ← task.bracket(f"{name}{i}", use1(i), free)
  n + 1
rounds(name: String) → Int ← fold(round(name), 0, range(0, 3000))
main(n: Int) → Seq Int ← task.mapConcurrent(4, rounds, ["a", "b", "c", "d"], ["io.stdout", "time.timer"])
"#;
    use same_clock::packaged::{self, Packaged};
    let packaged = Packaged::new();
    let text = format!("use std.seq (range)\n{PROGRAM}{SWITCHING}");
    let mut program = packaged.program("switching", &text);
    program.effects = true;
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run").arg(&program.source);
    let mut commands = vec![run];
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        commands.push(Command::new(binary));
    }
    for (index, command) in commands.iter_mut().enumerate() {
        command.arg("-").stderr(Stdio::piped());
        let mut held = 0;
        let least = if index == 0 { 10 } else { 60 };
        for moment in 0.. {
            if moment >= least && held > 5 {
                break;
            }
            assert!(moment < 20 * least, "{command:?}: {held}");
            let mut program = Running::new(command_like(command).stderr(Stdio::piped()), "1");
            program.wait_until_held(1 + moment * 7 % 400);
            let signal = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP][moment % 3];
            program.send(signal);
            let mut errors = program.child.stderr.take().unwrap();
            let (text, ended) = program.end();
            assert_eq!(ended, Some(signal), "{command:?} {moment}: {text}");
            let mut message = String::new();
            errors.read_to_string(&mut message).unwrap();
            assert_eq!(message, "", "{command:?} {moment}");
            let (mut open, mut cancelled) = (BTreeSet::new(), BTreeSet::new());
            for line in text.split(" / ") {
                let (sign, name) = line.split_at(1);
                match sign {
                    "+" => assert!(open.insert(name), "{line}"),
                    "!" => assert!(open.contains(name) && cancelled.insert(name), "{line}"),
                    _ => assert!(open.remove(name), "{line}"),
                }
            }
            assert!(open.is_empty(), "{command:?} {moment}: {open:?}");
            held += usize::from(cancelled.len() > 1);
        }
    }
}

#[cfg(feature = "native-cranelift")]
fn command_like(command: &Command) -> Command {
    let mut same = Command::new(command.get_program());
    same.args(command.get_args());
    same
}

/// Warnings are part of another launcher form unless a program handles signals.
#[cfg(feature = "native-cranelift")]
#[test]
fn a_program_with_warnings_handles_signals() {
    use same_clock::packaged::{self, Packaged, start};
    const WARNED: &str = r#"
main(n: Int) → (F64, Int) ←
  x ← Err("a")
  a ← toF64(n) + 0.5
  (a, hold("a", ()))
"#;
    let packaged = Packaged::new();
    let mut program = packaged.program("warned", &format!("{PROGRAM}{WARNED}"));
    program.effects = true;
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run").arg(&program.source);
    let mut commands = vec![run];
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        commands.push(Command::new(binary));
    }
    let ends = commands.iter_mut().map(|command| {
        let mut child = start(command.args(["-", "--stdout", "--timer"]));
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"9007199254740993").unwrap();
        drop(stdin);
        let mut first = [0; 8];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut first)
            .unwrap();
        assert_eq!(&first, b"a works\n");
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
        let output = child.wait_with_output().unwrap();
        let texts = [output.stdout, output.stderr].map(|text| String::from_utf8(text).unwrap());
        (output.status.signal(), texts)
    });
    let ends: Vec<_> = ends.collect();
    assert_eq!(ends[0].0, Some(libc::SIGTERM), "{ends:?}");
    assert_eq!(ends[0].1[0], "a cancelled\na released\n");
    assert!(ends.iter().all(|end| *end == ends[0]), "{ends:#?}");
}

/// The kernel ignores default actions for the first process of a container.
#[test]
fn signals_end_the_first_process_of_a_container() {
    let dir = tempfile::tempdir().unwrap();
    let path = source(dir.path(), MAIN);
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run").arg(&path);
    #[allow(unused_mut)] // Without the feature, there are no packaged builds.
    let mut programs = vec![run];
    #[cfg(feature = "native-cranelift")]
    let (_packaged, binaries) = packaged_builds();
    #[cfg(feature = "native-cranelift")]
    programs.extend(binaries.iter().map(Command::new));
    let start = |inner: &Command, case: &str, line| {
        let mut command = Command::new("unshare");
        command.args(["--user", "--map-root-user", "--pid", "--fork"]);
        command.arg(inner.get_program()).args(inner.get_args());
        let mut program = Running::new(command.arg("-"), case);
        program.wait_for(line);
        program
    };
    for (case, line, released) in [
        ("0", "nothing works", "nothing works"),
        ("1", "a works", "a works / a cancelled / a released"),
    ] {
        for inner in &programs {
            let program = start(inner, case, line);
            assert_eq!(unsafe { libc::kill(program.inner(), libc::SIGTERM) }, 0);
            let (text, status) = program.status();
            assert_eq!((text.as_str(), status.code()), (released, Some(143)));
        }
    }
}

/// The end of standard input would look like an empty text.
#[test]
fn a_signal_ends_a_wait_for_standard_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = source(
        dir.path(),
        r#"
ask(name: String) → Int ←
  _ ← print(f"{name} asks")
  answer ← readText(100)
  _ ← print(f"{name} read {isOk(answer)}")
  1
main(case: Int) → Int ← task.bracket("a", ask, undo(20))
"#,
    );
    let input = dir.path().join("input");
    fs::write(&input, "1").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&path)
        .arg(&input)
        .args(["--stdin", "--stdout", "--timer"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let open = child.stdin.take();
    let mut program = Running::started(child);
    program.wait_for("a asks");
    std::thread::sleep(Duration::from_millis(50)); // Now it reads.
    program.send(libc::SIGTERM);
    let released = "a asks / a cancelled / a released";
    assert_eq!(program.end(), (released.to_owned(), Some(libc::SIGTERM)));
    drop(open);
}

#[test]
fn ctrl_c_in_a_terminal_says_what_the_program_does() {
    let dir = tempfile::tempdir().unwrap();
    let path = source(dir.path(), MAIN);
    let cleaning = "\r\ncleaning up; press Ctrl-C again to quit now\r\n";
    let finishing = "\r\nfinishing current work; press Ctrl-C again to cancel it\r\n";
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run").arg(&path);
    let (one, two) = ([cleaning], [finishing, cleaning]);
    #[allow(unused_mut)] // As above.
    let mut programs = vec![(run, "7", "long begins", &two[..])];
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run").arg(&path);
    programs.push((run, "1", "a works", &one));
    #[cfg(feature = "native-cranelift")]
    let (_packaged, binaries) = packaged_builds();
    #[cfg(feature = "native-cranelift")]
    for binary in &binaries {
        programs.push((Command::new(binary), "1", "a works", &one));
    }
    for (mut command, case, line, messages) in programs {
        let (mut terminal, mut stderr) = (-1, -1);
        let opened = unsafe {
            libc::openpty(
                &mut terminal,
                &mut stderr,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(opened, 0);
        let mut terminal = unsafe { fs::File::from_raw_fd(terminal) };
        command.arg("-");
        command.stderr(unsafe { Stdio::from_raw_fd(stderr) });
        let mut program = Running::new(&mut command, case);
        program.wait_for(line);
        for message in messages {
            program.send(libc::SIGINT);
            let mut shown = vec![0; message.len()];
            terminal.read_exact(&mut shown).unwrap();
            assert_eq!(&String::from_utf8_lossy(&shown), message);
            std::thread::sleep(LATER);
        }
        assert_eq!(program.end().1, Some(libc::SIGINT));
    }
}

/// A key that is held down sends Ctrl-C many times a second. That must not go
/// through all the stages. A busy machine can delay one of the signals so much
/// that it counts, so one good attempt of three is enough.
#[test]
fn a_stream_of_signals_is_one_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = source(dir.path(), MAIN);
    let attempt = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command.arg("run").arg(&path).arg("-");
        let mut program = Running::new(&mut command, "8");
        program.wait_for("steady begins");
        for _ in 0..50 {
            program.send(libc::SIGINT);
            std::thread::sleep(Duration::from_millis(5));
        }
        program.end()
    };
    let finished = "steady waits / steady begins / steady ends / steady interrupted / \
                    steady ok / steady released / ⟨result: 1⟩";
    let expected = (finished.to_owned(), None);
    assert!((0..3).any(|_| attempt() == expected));
}

/// The first `clock.wallNow()` ends after 3 ns; see `WORK` in
/// `support/engines.rs`. This is a moment during that work.
const AT_WORK: i64 = 2;

/// Every engine does this if SIGTERM comes at `stop`, in nanoseconds.
#[track_caller]
fn check_stop(stop: i64, main: &str, stdout: &str, result: Result<&str, &str>) {
    let engines = Engines::build(&format!("{PROGRAM}{main}"));
    let run = Engines::run_until(&engines.plan(), "", &[stop]);
    let stock = engines.stock_until("", &[stop]);
    for (engine, outcome) in [("run", run), ("stock", stock)] {
        let text = outcome.stdout.trim_end().replace('\n', " / ");
        assert_eq!(text, stdout, "{engine}");
        let result = result.map(str::to_owned).map_err(str::to_owned);
        assert_eq!(outcome.result, result, "{engine}");
    }
    #[cfg(feature = "native-cranelift")]
    {
        use same_clock::{Shipped, packaged::Packaged};
        let packaged = Packaged::new();
        let source = format!("{PROGRAM}{main}");
        let program = Shipped::native(&packaged, "stopped", &source);
        let run = program.compare_stopped("", &[stop]);
        assert_eq!(run.stopped, result == Err(STOPPED));
        let lines = run.stdout.lines().take(stdout.split(" / ").count());
        assert_eq!(lines.collect::<Vec<_>>().join(" / "), stdout);
    }
}

/// Otherwise a signal could come between acquiring something and its bracket.
#[test]
fn a_signal_cancels_at_a_wait_and_not_before() {
    check_stop(
        AT_WORK,
        r#"
nested(name: String) → Int ←
  _ ← clock.wallNow()
  _ ← print("acquire b")
  hold("b", ())
main() → Int ← task.bracket("a", nested, undo(20))
"#,
        "acquire b / b works / b cancelled / b released / a cancelled / a released",
        Err(STOPPED),
    );
}

#[test]
fn a_program_that_ends_without_another_wait_ends_normally() {
    check_stop(
        AT_WORK,
        r#"
busy(name: String) → Int ←
  _ ← clock.wallNow()
  7
close(name, outcome) ← print(f"{name} released {isOk(outcome)}")
main() → Int ← task.bracket("a", busy, close)
"#,
        "a released true",
        Ok("⟨result: 7⟩"),
    );
}

/// `b` was due before `a` was cancelled.
#[test]
fn a_task_whose_sleep_ends_with_the_signal_comes_first() {
    check_stop(
        5_000_000,
        r#"
nap(name: String, ms: Int, unit: Unit) → Int ← task.bracket(name, work(ms), undo(1))
main() → Int ←
  both ← task.both(nap("a", 9), nap("b", 5), ["io.stdout", "time.timer"])
  both.0
"#,
        "a works / b works / b cancelled / a cancelled / a released / b released",
        Err(STOPPED),
    );
}

/// The limit of a group cancels its item. The signal comes while that releases,
/// as the owner of a scope, so only the item sees it. The owner of the group
/// then takes no further step.
#[test]
fn a_signal_in_the_last_release_of_a_group_ends_the_program() {
    for after in [
        "print(\"after\")",
        "print(f\"{quotient(1, length(name))}\")",
    ] {
        let main = r#"
slowly(name, outcome) ←
  _ ← task.scope(unit ↦ clock.sleep(clock.nanoseconds(70)))
  print("released")
late(unit) ← task.bracket("a", name ↦ clock.sleep(clock.nanoseconds(90)), slowly)
main() → Unit ←
  end ← clock.after(clock.monotonicNow(), clock.nanoseconds(10))
  _ ← task.bothUntil(late, unit ↦ (), ["io.stdout", "time.timer"], end)
  name ← ""
  AFTER
"#;
        let main = main.replace("AFTER", after);
        check_stop(20, &main, "released", Err(STOPPED));
    }
}

#[test]
fn a_yield_outside_a_scope_is_a_wait() {
    check_stop(
        AT_WORK,
        r#"
long(name: String) → Int ←
  _ ← clock.wallNow()
  _ ← print("worked")
  _ ← task.yield()
  _ ← print("went on")
  7
main() → Int ← task.bracket("a", long, undo(20))
"#,
        "worked / a cancelled / a released",
        Err(STOPPED),
    );
}

/// A deadline and the signal both come while `slow` works. The signal
/// cancels everything, so the join must not return first.
#[test]
fn a_signal_comes_before_a_deadline_that_has_passed() {
    check_stop(
        AT_WORK,
        r#"
slow(unit) ←
  _ ← clock.wallNow()
  _ ← rest(5)
  1
child(unit: Unit) → Int ← task.scope(slow)
limited(unit) ←
  ticket ← task.spawn(child, ["time.timer", "time.wall"])
  got ← task.joinUntil(ticket, clock.after(clock.monotonicNow(), clock.nanoseconds(1)))
  _ ← print("went on")
  got
body(name) ← task.scope(limited).timedOut
main() → Bool ← task.bracket("a", body, undo(20))
"#,
        "a cancelled / a released",
        Err(STOPPED),
    );
}

/// The release waits for `older`, which is asleep. The signal ends that sleep
/// and the wait of `other`, but not the release.
#[test]
fn a_signal_during_a_release_reaches_older_tasks() {
    check_stop(
        5_000_000,
        r#"
nap(unit) ← work(9000, "older")
listen(receiver, unit) ←
  _ ← task.receive(receiver)
  1
empty(tickets) ← 0
close(tickets, outcome) ←
  a ← task.join(tickets.0)
  b ← task.join(tickets.1)
  _ ← rest(20)
  print(f"released, none: {a = None()} {b = None()}")
inner(unit) ←
  link ← task.channel(1, 0)
  older ← task.spawn(nap, ["io.stdout", "time.timer"])
  other ← task.spawn(listen(link.receiver), [])
  task.bracket((older, other), empty, close)
main() → Int ← task.scope(inner)
"#,
        "older works / released, none: true true",
        Err(STOPPED),
    );
}

/// The sleep in the release is over when `older` is cancelled.
#[test]
fn a_release_goes_on_before_the_older_task_that_it_cancels() {
    check_stop(
        AT_WORK,
        r#"
slow(ticket) ←
  _ ← clock.wallNow()
  _ ← task.yield()
  1
close(ticket, outcome) ←
  _ ← rest(0)
  _ ← print("release goes on")
  _ ← task.join(ticket)
  print("released")
inner(unit) ←
  ticket ← task.spawn(hold("older"), ["io.stdout", "time.timer"])
  _ ← task.yield()
  task.bracket(ticket, slow, close)
main() → Int ← task.scope(inner)
"#,
        "older works / release goes on / older cancelled / older released / released",
        Err(STOPPED),
    );
}

/// The writer is cancelled too. What it must finish belongs in a release.
#[test]
fn a_writer_with_a_bracket_finishes_what_is_queued() {
    check_stop(
        5_000_000,
        r#"
save(receiver) ←
  item ← task.receive(receiver)
  _ ← rest(10)
  print(f"wrote {item}")
write(receiver, unit) ←
  task.bracket(receiver, wait, drain)
wait(receiver) ←
  _ ← rest(9000)
  0
drain(receiver, outcome) ←
  _ ← save(receiver)
  _ ← save(receiver)
  end ← task.receive(receiver)
  print(f"queue ended: {end = None()}")
serve(sender, writer) ←
  _ ← discard(task.send(sender, 1))
  _ ← discard(task.send(sender, 2))
  rest(9000)
finish(sender, writer, outcome) ←
  _ ← print("close the queue")
  _ ← task.closeSend(sender)
  _ ← task.join(writer)
  print("writer has ended")
inner(unit) ←
  link ← task.channel(2, 0)
  writer ← task.spawn(write(link.receiver), ["io.stdout", "time.timer"])
  _ ← task.bracket(writer, serve(link.sender), finish(link.sender))
  1
main() → Int ← task.scope(inner)
"#,
        "close the queue / wrote Some(1) / wrote Some(2) / queue ended: true / writer has ended",
        Err(STOPPED),
    );
}

/// A join with a limit looks at its ticket when the signal cancels that task.
#[test]
fn a_timed_join_in_a_release_returns_when_the_older_task_has_ended() {
    check_stop(
        5_000_000,
        r#"
empty(ticket) ← 0
close(ticket, outcome) ←
  start ← clock.monotonicNow()
  got ← task.joinUntil(ticket, clock.after(start, clock.milliseconds(3000)))
  took ← clock.asNanoseconds(clock.since(clock.monotonicNow(), start))
  print(f"timed out {got.timedOut} after {took} ns")
inner(unit) ←
  ticket ← task.spawn(hold("older"), ["io.stdout", "time.timer"])
  task.bracket(ticket, empty, close)
main() → Int ← task.scope(inner)
"#,
        "older works / older cancelled / older released / timed out false after 25000000 ns",
        Err(STOPPED),
    );
}

/// The workers never end, and one runs on top of the release that sleeps.
#[test]
fn endless_workers_do_not_hold_up_a_release() {
    check_stop(
        25_000_000,
        r#"
request(unit: Unit) → Int ←
  _ ← rest(10)
  1
handle(n: Int) → Int ← n + task.scope(request)
serve(unit: Unit) → Int ← iterate(handle, 1000000000, 0)
inner(unit) ←
  _ ← task.spawn(serve, ["time.timer"])
  _ ← task.spawn(serve, ["time.timer"])
  task.bracket("a", work(9000), undo(20))
main() → Int ← task.scope(inner)
"#,
        "a works / a cancelled / a released",
        Err(STOPPED),
    );
}

/// The older task waits in a scope of its own, on top of the join. The signal
/// ends that wait first, so the join gets its answer just in time.
#[test]
fn a_signal_comes_before_the_limit_of_a_join_at_the_same_moment() {
    check_stop(
        5_000_000,
        r#"
asleep(unit: Unit) → Int ←
  _ ← rest(9000)
  1
nested(unit: Unit) → Int ← task.scope(asleep)
empty(ticket) ← 0
close(ticket, outcome) ←
  limit ← clock.after(clock.monotonicNow(), clock.milliseconds(5))
  got ← task.joinUntil(ticket, limit)
  print(f"none {got.value = None()}, timed out {got.timedOut}, tied {got.tied}")
inner(unit) ←
  ticket ← task.spawn(nested, ["time.timer"])
  task.bracket(ticket, empty, close)
main() → Int ← task.scope(inner)
"#,
        "none true, timed out false, tied true",
        Err(STOPPED),
    );
}

/// A signal that has come does not disturb the waits of a task that a release
/// starts.
#[test]
fn a_release_can_wait_for_a_task_that_it_starts_after_the_signal() {
    check_stop(
        5_000_000,
        r#"
helper(unit: Unit) → Int ←
  _ ← rest(20)
  _ ← print("helper done")
  1
both(unit: Unit) → Int ←
  ticket ← task.spawn(helper, ["io.stdout", "time.timer"])
  _ ← task.join(ticket)
  1
close(name, outcome) ←
  _ ← task.scope(both)
  print(f"{name} released")
main() → Int ← task.bracket("a", work(9000), close)
"#,
        "a works / helper done / a released",
        Err(STOPPED),
    );
}
