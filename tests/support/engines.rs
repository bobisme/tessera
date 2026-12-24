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
use tessera::modules::{
    Capability, Duration, EffectBindings, EffectGrants, EffectProvider, Instant, Linked,
    OrderedPlan, Project, ProviderError, Timestamp, VirtualClock,
};

/// Nanoseconds that reading the wall clock takes. It stands for work that
/// runs past a deadline without waiting.
const WORK: i64 = 3;

pub fn grants() -> EffectGrants {
    EffectGrants::default().stdout().monotonic_clock().timer()
}

/// The result of a run that was asked to stop, and was cancelled.
pub const STOPPED: &str = "stopped by SIGTERM";

struct ExactProvider {
    clock: VirtualClock,
    stdout: String,
    /// When to send SIGTERM.
    stop: Option<Instant>,
    stopped: bool,
    stopped_at_work: bool,
    interruptible: bool,
}

impl EffectProvider for ExactProvider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(
            capability,
            Capability::Stdout
                | Capability::MonotonicClock
                | Capability::WallClock
                | Capability::Timer
        )
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.stdout += text;
        self.stdout.push('\n');
        Ok(())
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.clock.monotonic_now())
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.clock.sleep(Duration::from_nanos(WORK))?;
        if let Some(stop) = &self.stop
            && !self.stopped
            && self.clock.monotonic_now().reached(stop)?
        {
            self.stopped = true;
            self.stopped_at_work = true;
        }
        Ok(self.clock.wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        Ok(self.clock.sleep(duration)?)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        if let Some(stop) = &self.stop
            && !self.stopped
            && deadline.reached(stop)?
        {
            self.stopped = true;
            if self.interruptible {
                return Ok(self.clock.sleep_until(stop)?);
            }
        }
        Ok(self.clock.sleep_until(deadline)?)
    }

    fn interrupt_waits(&mut self, allow: bool) -> bool {
        self.interruptible = allow;
        self.stopped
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
    /// SIGTERM came while `tessera run` was working, not while it waited. A
    /// stock build then ends at once if nothing is held.
    pub stopped_at_work: bool,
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
        Self::run_until(plan, input, None)
    }

    /// Send SIGTERM when the clock reaches `stop`, in nanoseconds.
    pub fn run_until(plan: &OrderedPlan<'_>, input: &str, stop: Option<i64>) -> Outcome {
        let grants = grants().wall_clock();
        let clock = VirtualClock::new(Timestamp::from_unix_nanos(0));
        let start = clock.monotonic_now();
        let mut provider = ExactProvider {
            clock,
            stdout: String::new(),
            stop: stop.map(|stop| start.checked_add(Duration::from_nanos(stop)).unwrap()),
            stopped: false,
            stopped_at_work: false,
            interruptible: false,
        };
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let result = plan
            .run_entry(input, false, &mut bindings)
            .map(|(value, _)| value)
            .map_err(|failure| match failure.operation.as_deref() {
                Some("task.cancelled") => STOPPED.into(),
                _ => failure.to_string(),
            });
        Outcome {
            stdout: provider.stdout,
            result,
            stopped_at_work: provider.stopped_at_work,
        }
    }

    pub fn stock(&self, input: &str) -> Outcome {
        self.stock_until(input, None)
    }

    pub fn stock_until(&self, input: &str, stop: Option<i64>) -> Outcome {
        let mut child = Command::new(&self.binary)
            .envs(stop.map(|stop| ("STOP_AT", stop.to_string())))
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
            stopped_at_work: false,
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
    stopped: bool,
}
impl ExactClock {
    fn monotonic_now(&mut self) -> Result<crate::time_values::Instant, crate::NativeFailure> {
        Ok(self.domain.instant(self.now))
    }
    fn sleep_until(&mut self, deadline: &crate::time_values::Instant) -> Result<(), crate::NativeFailure> {
        let deadline = self.domain.ticks(deadline)?;
        if let Some(stop) = self.stop_until(deadline)
            && stop::interrupted()
        {
            self.now = self.now.max(stop);
        } else {
            self.now = self.now.max(deadline);
        }
        Ok(())
    }
    fn work(&mut self, nanos: i64) {
        self.now += nanos;
        self.stop_until(self.now);
    }
    /// Send SIGTERM if its time comes before `now`.
    fn stop_until(&mut self, now: i64) -> Option<i64> {
        let stop = std::env::var("STOP_AT").ok()?.parse().ok()?;
        if self.stopped || now < stop {
            return None;
        }
        self.stopped = true;
        unsafe { crate::raise(crate::SIGTERM) };
        Some(stop)
    }
}
"#;
    let sleep = "\
        let deadline = self.clock.monotonic_now()?.checked_add(duration)?;
        self.clock.sleep_until(&deadline)";
    let work = format!("{{ self.clock.work({WORK}); SystemClock::wall_now() }}");
    rust.replace("mod modules {\n", clock)
        .replace("clock: SystemClock", "clock: ExactClock")
        .replace("        SystemClock::wall_now()\n", &work)
        .replace(
            "        stop::sleep(sleep_duration(duration)?);\n        Ok(())",
            sleep,
        )
}

/// A stock build puts `line N: ` before each failure.
fn without_lines(stderr: &str) -> String {
    let mut parts = stderr.trim_end().split("line ");
    let mut text = parts.next().unwrap().to_owned();
    for part in parts {
        let part = part.trim_start_matches(|c: char| c.is_ascii_digit());
        text += part.strip_prefix(": ").unwrap();
    }
    text
}
