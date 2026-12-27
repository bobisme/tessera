//! A program in `tessera run`, a stock build and packaged builds as they ship,
//! all on one preloaded clock. It moves only when a program waits, and by 3 ns
//! with each reading of the wall clock, which stands for work.
#![allow(dead_code)] // Each test file uses a part of this.
#[path = "fake_clock.rs"]
pub mod fake_clock;
#[path = "packaged.rs"]
pub mod packaged;

use fake_clock::FakeClock;
use packaged::{Packaged, call, distribution::llvm_helper, limited, text};
use serde_json::Value;
use std::{
    fs,
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

/// How far the monotonic clock moves with each reading. The engines read it a
/// different number of times, so it stands still, or fails at the second one.
pub const STILL: &str = "5 0 0";
pub const BACKWARDS: &str = "5 0 -1";
/// Good until it has moved by 7 ns, and then back at the beginning for ever.
#[allow(dead_code)] // Only `native_brackets.rs` needs it.
pub const BREAKS: &str = "5 0 0 7";
/// Near the end of the range of an instant, each reading counts.
pub const MOVING: &str = "5 0 1";

/// A second signal within 100 ms counts as a repeat of the first. In programs
/// with several signals, all times are in units of this many nanoseconds.
pub const SLOW: i64 = 101_000_000;

/// The program with its times in units of [`SLOW`].
pub fn slowly(source: &str) -> String {
    let slow = format!("clock.milliseconds({} * ", SLOW / 1_000_000);
    assert!(source.contains("clock.nanoseconds("));
    source.replace("clock.nanoseconds(", &slow)
}

pub struct Shipped {
    pub source: PathBuf,
    /// The backend and the executable.
    pub builds: Vec<(&'static str, PathBuf)>,
    clock: FakeClock,
    root: PathBuf,
    /// Compare how long a program waits, and not in how many pieces. `run`
    /// also stops at the end of a wait that an outer owner is in.
    pub merged: bool,
    /// A nanosecond, or [`SLOW`].
    pub unit: i64,
}

pub struct Seen {
    pub ok: bool,
    /// Whether SIGTERM ended the program.
    pub stopped: bool,
    /// Whether the program read the monotonic clock, which it does only here.
    pub read: bool,
    /// Sleeps with their nanoseconds, and lines written, in order.
    pub log: String,
    pub stdout: String,
    pub stderr: String,
}

impl Seen {
    /// How long all sleeps took. This needs [`Shipped::merged`].
    pub fn slept(&self) -> i64 {
        let sleeps = self.log.split('w').filter(|nanos| !nanos.is_empty());
        sleeps.map(|nanos| nanos.parse::<i64>().unwrap()).sum()
    }

    /// The last line, which shows the result.
    pub fn stdout_result(&self) -> String {
        self.stdout.lines().last().unwrap_or_default().to_owned()
    }
}

impl Shipped {
    /// One of each native backend, and a stock build if `TESSERA_TEST_RUST` is set.
    pub fn new(packaged: &Packaged, name: &str, body: &str) -> Self {
        let stock = packaged::rust_backend::asked();
        let backends = stock.into_iter().chain(llvm_helper::backends());
        Self::with(packaged, name, body, backends.collect())
    }

    /// Native builds alone, where other tests run a stock build.
    pub fn native(packaged: &Packaged, name: &str, body: &str) -> Self {
        Self::with(packaged, name, body, llvm_helper::backends())
    }

    /// A stock build alone, for what native builds do not support.
    pub fn stock(packaged: &Packaged, name: &str, body: &str) -> Self {
        Self::with(packaged, name, body, vec!["rust"])
    }

    fn with(packaged: &Packaged, name: &str, body: &str, backends: Vec<&'static str>) -> Self {
        let mut program = packaged.program(name, body);
        program.effects = true;
        let build = |backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            (backend, binary)
        };
        let builds = packaged::spread(&backends, backends.len(), |backend| build(*backend));
        let source = program.source.clone();
        let root = source.with_extension("clock");
        fs::create_dir(&root).unwrap();
        Self {
            clock: FakeClock::new(&root),
            source,
            builds,
            root,
            merged: false,
            unit: 1,
        }
    }

    fn on(
        &self,
        start: &str,
        mut command: Command,
        input: &str,
        flags: &[&str],
        signals: &[i64],
    ) -> Seen {
        static RUNS: AtomicUsize = AtomicUsize::new(0);
        let run = RUNS.fetch_add(1, Relaxed);
        let clock = self.clock.beside(&format!("{run}.log"));
        command.args(flags);
        clock.set(&mut command, "7 0");
        command
            .env("FAKE_MONOTONIC", start)
            .env("FAKE_WORK", (3 * self.unit).to_string())
            .current_dir(&self.root);
        if !signals.is_empty() {
            let nanos = |signal: &i64| (signal * self.unit).to_string();
            let signals: Vec<_> = signals.iter().map(nanos).collect();
            command.env("FAKE_SIGNAL", signals.join(" "));
        }
        let output = call(&mut command, input);
        // Two programs that never end would look equal. See `limited`.
        let status = output.status;
        let killed = status.signal() == Some(libc::SIGKILL);
        assert!(status.code() != Some(124) && !killed, "no end: {command:?}");
        let log = clock.take_log();
        let read = log.contains('m');
        let mut log = log.replace(['m', 'r'], "");
        if self.merged {
            log = merged(&log);
        } else if start == MOVING {
            log.clear(); // How long a sleep takes depends on the readings.
        }
        Seen {
            ok: output.status.success(),
            stopped: output.status.signal() == Some(libc::SIGTERM),
            read,
            log: log.trim_end_matches('w').to_owned(),
            stdout: text(&output.stdout).to_owned(),
            stderr: text(&output.stderr).to_owned(),
        }
    }

    /// Let a command that the caller runs itself use the same clock.
    #[allow(dead_code)] // Not every test does.
    pub fn set_clock(&self, command: &mut Command) {
        self.clock.set(command, "7 0");
        command.env("FAKE_MONOTONIC", STILL);
        command.env("FAKE_WORK", (3 * self.unit).to_string());
    }

    /// What each build does if SIGTERM comes at each of these times, in units.
    pub fn runs(&self, input: &str, signals: &[i64]) -> Vec<(&'static str, Seen)> {
        let run = |(backend, binary): &(&'static str, PathBuf)| {
            let seen = self.on(STILL, limited(binary), input, &GRANTS, signals);
            (*backend, seen)
        };
        self.builds.iter().map(run).collect()
    }

    /// Compare every build with `tessera run`, and return what that did.
    pub fn compare(&self, start: &str, input: &str, flags: &[&str]) -> Seen {
        self.compare_with(start, input, flags, &[])
    }

    /// The same if SIGTERM comes at each of these times, in units.
    pub fn compare_stopped(&self, input: &str, signals: &[i64]) -> Seen {
        self.compare_with(STILL, input, &GRANTS, signals)
    }

    pub fn compare_with(&self, start: &str, input: &str, flags: &[&str], signals: &[i64]) -> Seen {
        let json = flags.contains(&"--json");
        let mut reference = limited(Path::new(env!("CARGO_BIN_EXE_tessera")));
        reference.arg("run").arg(&self.source).arg("-");
        let run = self.on(start, reference, input, flags, signals);
        for (backend, binary) in &self.builds {
            let seen = self.on(start, limited(binary), input, flags, signals);
            let at = format!(
                "{:?} {backend} {input} {start} {flags:?} {signals:?}",
                self.source
            );
            assert_eq!(
                (seen.ok, seen.stopped, seen.read, &seen.stdout, &seen.log),
                (run.ok, run.stopped, run.read, &run.stdout, &run.log),
                "{at}\n{}\n{}",
                seen.stderr,
                run.stderr
            );
            if *backend != "rust" {
                assert_eq!(seen.stderr, run.stderr, "{at}");
            } else if json && !run.ok {
                // Stock text names lines, and stock always names the operation
                // that waits when the clock fails (bn-382g0).
                let [mut seen, mut run] = [&seen, &run].map(|seen| parse(&seen.stderr));
                let message = run["message"].as_str().unwrap();
                if message.contains("regressed") || run["operation"].is_null() {
                    seen["operation"].take();
                    run["operation"].take();
                }
                // Stock does not read the clock when a child calls `sleepUntil`,
                // so it reports the next wait here (bn-382g0).
                if start == BACKWARDS && self.source.ends_with("until-in-a-child.tes") {
                    assert_eq!(seen["class"], run["class"], "{at}");
                    continue;
                }
                assert_eq!(seen, run, "{at}");
            }
        }
        run
    }
}

/// Add up sleeps with nothing between them.
fn merged(log: &str) -> String {
    let pieces = log.split_inclusive('w').map(|piece| {
        let (sleeps, line) = match piece.strip_suffix('w') {
            Some(sleeps) => (sleeps, "w"),
            None => (piece, ""),
        };
        let total: i64 = (sleeps.split('s').skip(1))
            .map(|nanos| nanos.parse::<i64>().unwrap())
            .sum();
        format!("{total}{line}")
    });
    pieces.collect()
}

pub fn parse(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or_else(|error| panic!("{error}: {json}"))
}

/// What a program needs that sleeps, reads clocks and prints.
pub const GRANTS: [&str; 4] = ["--stdout", "--timer", "--clock-monotonic", "--clock-wall"];
