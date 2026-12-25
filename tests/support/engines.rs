//! `tessera run` and a stock Rust build of one program, both on a clock that
//! moves only when the program waits or does marked work.
#![allow(dead_code)] // Each test file uses a part of this.
use std::{
    fs,
    io::Write as _,
    os::unix::process::ExitStatusExt as _,
    path::PathBuf,
    process::{Command, Stdio},
};
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{
        Capability, Duration, EffectBindings, EffectGrants, EffectProvider, Instant, Interrupt,
        Linked, OrderedPlan, Project, ProviderError, ReadOutput, ReadRequest, Stop, StopReason,
        Timestamp, VirtualClock,
    },
};

/// Nanoseconds that reading the wall clock takes. It stands for work that
/// runs past a deadline without waiting.
const WORK: i64 = 3;

pub fn grants() -> EffectGrants {
    EffectGrants::default()
        .stdout()
        .stdin()
        .monotonic_clock()
        .timer()
}

/// The result of a run that SIGTERM cancelled, or ended at once.
pub const STOPPED: &str = "stopped by SIGTERM";

struct ExactProvider {
    clock: VirtualClock,
    stdout: String,
    /// When to send SIGTERM, latest first.
    signals: Vec<Instant>,
    stop: Stop,
    interrupt: Interrupt,
    ended: bool,
    start: Instant,
    /// When each line was printed.
    printed: Vec<i64>,
}

impl ExactProvider {
    /// Let time pass. Return early if a signal ends the wait.
    fn pass(&mut self, deadline: &Instant, wait: bool) -> Result<(), ProviderError> {
        while let Some(signal) = self.signals.last().cloned()
            && deadline.reached(&signal)?
        {
            self.signals.pop();
            let Some(stop) = self.stop.after_signal(StopReason::Terminated) else {
                self.ended = true;
                return Err(ended());
            };
            self.stop = stop;
            if wait && stop.ends_wait(self.interrupt) {
                return self.advance(&signal);
            }
        }
        self.advance(deadline)
    }

    fn advance(&mut self, to: &Instant) -> Result<(), ProviderError> {
        if !self.clock.monotonic_now().reached(to)? {
            self.clock.sleep_until(to)?;
        }
        Ok(())
    }

    fn after(&self, duration: Duration) -> Result<Instant, ProviderError> {
        Ok(self.clock.monotonic_now().checked_add(duration)?)
    }
}

/// The process has ended, so nothing more happens.
fn ended() -> ProviderError {
    let message = "the process has ended";
    ProviderError::Abort(ExecutionFailure::new(
        FailureClass::HostAbort,
        "signal",
        message,
    ))
}

impl EffectProvider for ExactProvider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(
            capability,
            Capability::Stdout
                | Capability::Stdin
                | Capability::MonotonicClock
                | Capability::WallClock
                | Capability::Timer
        )
    }

    /// Standard input ends after `WORK`. A signal before that comes when the
    /// last read has its result. Stock builds cannot read standard input.
    fn read_stdin(&mut self, _request: ReadRequest) -> Result<ReadOutput, ProviderError> {
        let end = self.after(Duration::from_nanos(WORK))?;
        self.pass(&end, false)?;
        Ok(ReadOutput::Text("item".into()))
    }

    fn halted(&self) -> bool {
        self.ended
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        if self.ended {
            return Err(ended());
        }
        let now = self.clock.monotonic_now().since(&self.start)?;
        self.printed.push(now.as_nanos());
        self.stdout += text;
        self.stdout.push('\n');
        Ok(())
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.clock.monotonic_now())
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        let end = self.after(Duration::from_nanos(WORK))?;
        self.pass(&end, false)?;
        Ok(self.clock.wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        let deadline = self.after(duration)?;
        self.pass(&deadline, true)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        self.pass(deadline, true)
    }

    fn interrupt_waits(&mut self, by: Interrupt) -> Stop {
        self.interrupt = by;
        self.stop
    }
}

/// `tessera run` and a stock build of the same program.
pub struct Engines {
    pub linked: Linked,
    binary: PathBuf,
    _dir: tempfile::TempDir,
}

pub struct Outcome {
    pub stdout: String,
    /// The result, or the message of the checked failure.
    pub result: Result<String, String>,
    /// When `tessera run` printed each line, in nanoseconds.
    pub printed: Vec<i64>,
}

impl Engines {
    pub fn build(source: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.tes");
        fs::write(&path, source).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let rust = dir.path().join("main.rs");
        let binary = dir.path().join("main");
        let artifact = linked.scalar_plan().unwrap().cpu_artifact().unwrap();
        fs::write(&rust, exact_clock(&artifact.rust)).unwrap();
        let compiled = Command::new("rustc")
            .args(["--edition", "2024", "-Awarnings"])
            .arg(&rust)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        Self {
            linked,
            binary,
            _dir: dir,
        }
    }

    pub fn plan(&self) -> OrderedPlan<'_> {
        self.linked.scalar_plan().unwrap()
    }

    pub fn run(plan: &OrderedPlan<'_>, input: &str) -> Outcome {
        Self::run_until(plan, input, &[])
    }

    /// Send SIGTERM at each of these times, in nanoseconds and in order.
    pub fn run_until(plan: &OrderedPlan<'_>, input: &str, signals: &[i64]) -> Outcome {
        let grants = grants().wall_clock();
        let clock = VirtualClock::new(Timestamp::from_unix_nanos(0));
        let start = clock.monotonic_now();
        let mut provider = ExactProvider {
            clock,
            stdout: String::new(),
            signals: signals
                .iter()
                .rev()
                .map(|&at| start.checked_add(Duration::from_nanos(at)).unwrap())
                .collect(),
            stop: Stop::Running,
            interrupt: Interrupt::Never,
            ended: false,
            start: start.clone(),
            printed: Vec::new(),
        };
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let result = plan
            .run_entry(input, false, &mut bindings)
            .map(|(value, _)| value)
            .map_err(|failure| match failure.operation.as_deref() {
                Some("task.cancelled") => STOPPED.into(),
                _ => failure.to_string(),
            });
        let result = if provider.ended {
            Err(STOPPED.into())
        } else {
            result
        };
        Outcome {
            stdout: provider.stdout,
            result,
            printed: provider.printed,
        }
    }

    pub fn stock(&self, input: &str) -> Outcome {
        self.stock_until(input, &[])
    }

    pub fn stock_until(&self, input: &str, signals: &[i64]) -> Outcome {
        let signals: Vec<_> = signals.iter().map(i64::to_string).collect();
        let mut child = Command::new(&self.binary)
            .env("SIGNALS", signals.join(","))
            .args(["--stdout", "--timer", "--clock-monotonic", "--clock-wall"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        let mut stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let result = if output.status.success() {
            // The result is the last line that the program prints.
            let start = stdout.trim_end().rfind('\n').map_or(0, |end| end + 1);
            Ok(stdout.split_off(start).trim_end().to_owned())
        } else if output.status.signal() == Some(libc::SIGTERM) {
            Err(STOPPED.into())
        } else {
            Err(without_lines(&stderr))
        };
        Outcome {
            stdout,
            result,
            printed: Vec::new(),
        }
    }
}

/// The production application and runtime, with only the clock replaced.
fn exact_clock(rust: &str) -> String {
    let clock = r#"mod modules {
#[derive(Default)]
struct ExactClock {
    domain: crate::time_values::ClockDomain,
    now: i64,
    signals: Option<Vec<i64>>,
}
impl ExactClock {
    fn monotonic_now(&mut self) -> Result<crate::time_values::Instant, crate::NativeFailure> {
        Ok(self.domain.instant(self.now))
    }
    fn sleep_until(&mut self, deadline: &crate::time_values::Instant) -> Result<(), crate::NativeFailure> {
        let deadline = self.domain.ticks(deadline)?;
        self.pass(deadline, true);
        Ok(())
    }
    fn work(&mut self, nanos: i64) {
        self.pass(self.now + nanos, false);
    }
    /// Let time pass, and send SIGTERM. Return early if that ends the wait.
    fn pass(&mut self, deadline: i64, wait: bool) {
        let signals = self.signals.get_or_insert_with(|| {
            let times = std::env::var("SIGNALS").unwrap_or_default();
            let mut times: Vec<i64> = times.split(',').filter_map(|at| at.parse().ok()).collect();
            times.reverse();
            times
        });
        while let Some(&at) = signals.last()
            && at <= deadline
        {
            signals.pop();
            unsafe { crate::raise(crate::SIGTERM) };
            if wait && stop::interrupted() {
                self.now = self.now.max(at);
                return;
            }
        }
        self.now = self.now.max(deadline);
    }
}
"#;
    let sleep = "\
        let deadline = self.clock.monotonic_now()?.checked_add(duration)?;
        self.clock.sleep_until(&deadline)";
    let work = format!("{{ self.clock.work({WORK}); SystemClock::wall_now() }}");
    rust.replace("mod modules {\n", clock)
        .replace("REPEAT_MILLIS: i64 = 100", "REPEAT_MILLIS: i64 = 0")
        .replace("clock: SystemClock", "clock: ExactClock")
        .replace("        SystemClock::wall_now()\n", &work)
        .replace(
            "        stop::sleep(sleep_duration(duration)?);\n        Ok(())",
            sleep,
        )
}

/// A stock build puts `line N: ` before each failure.
pub fn without_lines(stderr: &str) -> String {
    let mut parts = stderr.trim_end().split("line ");
    let mut text = parts.next().unwrap().to_owned();
    for part in parts {
        let part = part.trim_start_matches(|c: char| c.is_ascii_digit());
        text += part.strip_prefix(": ").unwrap();
    }
    text
}
