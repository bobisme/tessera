// Included in the standalone GPU host. Keep this independent of external crates.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Observe {
    Metadata,
    Scalar,
    Tensor,
}

impl Observe {
    fn parse(value: Option<String>) -> ResultOf<Self> {
        match value.as_deref() {
            Some("metadata") => Ok(Self::Metadata),
            Some("scalar") => Ok(Self::Scalar),
            Some("tensor") => Ok(Self::Tensor),
            _ => Err("expected --observe metadata|scalar|tensor".into()),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Traffic {
    direct_launches: u128,
    graph_replays: u128,
    h2d_bytes: u128,
    d2d_bytes: u128,
    d2h_bytes: u128,
    h2d_copies: u128,
    d2d_copies: u128,
    d2h_copies: u128,
}

impl std::fmt::Display for Traffic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            concat!(
                r#"{{"direct_launches":{},"graph_replays":{},"h2d_bytes":{},"d2d_bytes":{},"d2h_bytes":{},"#,
                r#""h2d_copies":{},"d2d_copies":{},"d2h_copies":{}}}"#
            ),
            self.direct_launches,
            self.graph_replays,
            self.h2d_bytes,
            self.d2d_bytes,
            self.d2h_bytes,
            self.h2d_copies,
            self.d2d_copies,
            self.d2h_copies,
        )
    }
}

#[derive(Clone, Copy)]
enum Work {
    Kernel,
    Replay,
    Upload(usize),
    Backup(usize),
    Download(usize),
}

#[derive(Clone, Copy)]
enum GraphPath {
    NotApplicable,
    Disabled,
    ApiUnavailable,
    CaptureFailed,
    Captured(usize),
}

impl std::fmt::Display for GraphPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = match self {
            Self::NotApplicable => "not_applicable",
            Self::Disabled => "disabled",
            Self::ApiUnavailable => "api_unavailable",
            Self::CaptureFailed => "capture_failed",
            Self::Captured(nodes) => {
                return write!(f, r#"{{"path":"captured","template_launches":{nodes}}}"#);
            }
        };
        write!(f, r#"{{"path":"{path}","template_launches":0}}"#)
    }
}

#[derive(Default)]
struct Ledger {
    accepted: Traffic,
    completed: Traffic,
    host_enqueue_ns: u128,
    host_copy_ns: u128,
    failed_calls: u128,
}

impl Ledger {
    fn record(&mut self, work: Work, status: i32, elapsed_ns: u128) {
        match work {
            Work::Kernel | Work::Replay => self.host_enqueue_ns += elapsed_ns,
            _ => self.host_copy_ns += elapsed_ns,
        }
        if status != 0 {
            self.failed_calls += 1;
            return;
        }
        match work {
            Work::Kernel => self.accepted.direct_launches += 1,
            Work::Replay => self.accepted.graph_replays += 1,
            Work::Upload(bytes) => {
                self.accepted.h2d_bytes += bytes as u128;
                self.accepted.h2d_copies += 1;
            }
            Work::Backup(bytes) => {
                self.accepted.d2d_bytes += bytes as u128;
                self.accepted.d2d_copies += 1;
            }
            Work::Download(bytes) => {
                self.accepted.d2h_bytes += bytes as u128;
                self.accepted.d2h_copies += 1;
                // A successful blocking read in this session's default
                // stream witnesses completion of its accepted prefix.
                self.completed = self.accepted;
            }
        }
    }

    fn report(&self, command: &str, ok: bool, device_us: Option<f32>, summary: Summary) {
        let device_us = device_us.map_or_else(|| "null".to_owned(), |us| us.to_string());
        observation_line(format_args!(
            concat!(
                r#"{{"version":1,"command":"{}","ok":{},"accepted":{},"completed":{},"#,
                r#""host_enqueue_ns":{},"host_copy_ns":{},"failed_calls":{},"device_batch_us":{},"summary":{}}}"#
            ),
            command,
            ok,
            self.accepted,
            self.completed,
            self.host_enqueue_ns,
            self.host_copy_ns,
            self.failed_calls,
            device_us,
            summary,
        ));
    }
}

#[derive(Clone, Copy, Default)]
enum Summary {
    #[default]
    NotRequested,
    Unavailable,
    BudgetExceeded,
    ReadFailed(usize),
    NonFinite(usize),
    Scalar {
        bytes: usize,
        value: f64,
    },
    Tensor {
        bytes: usize,
        input: usize,
        min: f64,
        max: f64,
    },
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::NotRequested => f.write_str(r#"{"kind":"not_requested"}"#),
            Self::Unavailable => f.write_str(r#"{"kind":"unavailable"}"#),
            Self::BudgetExceeded => f.write_str(r#"{"kind":"budget_exceeded"}"#),
            Self::ReadFailed(bytes) => {
                write!(f, r#"{{"kind":"read_failed","attempted_bytes":{bytes}}}"#)
            }
            Self::NonFinite(bytes) => write!(
                f,
                r#"{{"kind":"non_finite","blocking_reads":1,"copied_bytes":{bytes}}}"#
            ),
            Self::Scalar { bytes, value } => write!(
                f,
                r#"{{"kind":"scalar","blocking_reads":1,"copied_bytes":{bytes},"value":{value}}}"#
            ),
            Self::Tensor {
                bytes,
                input,
                min,
                max,
            } => write!(
                f,
                r#"{{"kind":"tensor","blocking_reads":1,"copied_bytes":{bytes},"scanned_bytes":{bytes},"input":{input},"min":{min},"max":{max}}}"#
            ),
        }
    }
}

fn observation_line(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    // A closed diagnostics destination must not fail the application.
    let _ = writeln!(std::io::stderr().lock(), "device-observation {args}");
}

api!(EventCleanup{cuEventDestroy_v2(Handle)});

struct BatchTimer<'a, const OBSERVE: bool> {
    driver: &'a Driver<OBSERVE>,
    cleanup: EventCleanup,
    start: Handle,
    end: Handle,
}

impl<'a, const OBSERVE: bool> BatchTimer<'a, OBSERVE> {
    fn new(driver: &'a Driver<OBSERVE>, library: Handle) -> Option<Self> {
        let mut timer = Self {
            driver,
            cleanup: EventCleanup::load(library).ok()?,
            start: null_mut(),
            end: null_mut(),
        };
        if unsafe { (driver.cuEventCreate)(&mut timer.start, 0) } != 0
            || unsafe { (driver.cuEventCreate)(&mut timer.end, 0) } != 0
        {
            return None;
        }
        Some(timer)
    }

    fn mark(&self, start: bool) -> bool {
        let event = if start { self.start } else { self.end };
        unsafe { (self.driver.cuEventRecord)(event, null_mut()) == 0 }
    }

    fn elapsed_us(&self) -> Option<f32> {
        let mut ms = 0.;
        let status = unsafe { (self.driver.cuEventElapsedTime)(&mut ms, self.start, self.end) };
        let us = ms * 1000.;
        (status == 0 && us.is_finite() && us >= 0.).then_some(us)
    }
}

impl<const OBSERVE: bool> Drop for BatchTimer<'_, OBSERVE> {
    fn drop(&mut self) {
        for event in [self.start, self.end] {
            if !event.is_null() {
                unsafe { (self.cleanup.cuEventDestroy_v2)(event) };
            }
        }
    }
}
