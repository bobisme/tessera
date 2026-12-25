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
};

/// How far the monotonic clock moves with each reading. The engines read it a
/// different number of times, so it stands still, or fails at the second one.
pub const STILL: &str = "5 0 0";
pub const BACKWARDS: &str = "5 0 -1";
/// Near the end of the range of an instant, each reading counts.
pub const MOVING: &str = "5 0 1";

pub struct Shipped {
    source: PathBuf,
    /// The backend and the executable.
    builds: Vec<(&'static str, PathBuf)>,
    clock: FakeClock,
    root: PathBuf,
    /// Compare how long a program waits, and not in how many pieces. `run`
    /// also stops at the end of a wait that an outer owner is in.
    pub merged: bool,
    /// When SIGTERM comes, in nanoseconds.
    pub signal: Option<i64>,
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
    /// The last line, which shows the result.
    pub fn stdout_result(&self) -> String {
        self.stdout.lines().last().unwrap_or_default().to_owned()
    }
}

impl Shipped {
    /// A stock build and one of each native backend.
    pub fn new(packaged: &Packaged, name: &str, body: &str) -> Self {
        let backends = ["rust"].into_iter().chain(llvm_helper::backends());
        Self::with(packaged, name, body, backends.collect())
    }

    /// Native builds alone, where other tests run a stock build.
    pub fn native(packaged: &Packaged, name: &str, body: &str) -> Self {
        Self::with(packaged, name, body, llvm_helper::backends())
    }

    fn with(packaged: &Packaged, name: &str, body: &str, backends: Vec<&'static str>) -> Self {
        let mut program = packaged.program(name, body);
        program.effects = true;
        let build = |backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            (backend, binary)
        };
        let builds: Vec<_> = backends.into_iter().map(build).collect();
        let source = program.source.clone();
        let root = source.with_extension("clock");
        fs::create_dir(&root).unwrap();
        Self {
            clock: FakeClock::new(&root),
            source,
            builds,
            root,
            merged: false,
            signal: None,
        }
    }

    fn on(&self, start: &str, mut command: Command, input: &str, flags: &[&str]) -> Seen {
        command.args(flags);
        self.clock.set(&mut command, "7 0");
        command
            .env("FAKE_MONOTONIC", start)
            .env("FAKE_WORK", "3")
            .current_dir(&self.root);
        if let Some(signal) = self.signal {
            command.env("FAKE_SIGNAL", signal.to_string());
        }
        let output = call(&mut command, input);
        // Two programs that never end would look equal. See `limited`.
        assert_ne!(output.status.code(), Some(124), "no end: {command:?}");
        let log = self.clock.log();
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

    /// Compare every build with `tessera run`, and return what that did.
    pub fn compare(&self, start: &str, input: &str, flags: &[&str]) -> Seen {
        let json = flags.contains(&"--json");
        let mut reference = limited(Path::new(env!("CARGO_BIN_EXE_tessera")));
        reference.arg("run").arg(&self.source).arg("-");
        let run = self.on(start, reference, input, flags);
        for (backend, binary) in &self.builds {
            let seen = self.on(start, limited(binary), input, flags);
            let at = format!(
                "{:?} {backend} {input} {start} {flags:?} {:?}",
                self.source, self.signal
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
