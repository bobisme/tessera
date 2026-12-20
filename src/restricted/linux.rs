use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, SeccompCondition,
    SeccompFilter, SeccompRule, TargetArch,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::FromRawFd,
        unix::{
            fs::OpenOptionsExt,
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Child, Command, ExitCode, ExitStatus, Stdio},
    time::{Duration, Instant},
};
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
};

const MAX_SOURCE: usize = 64 * 1024;
const MAX_INPUT: usize = 64 * 1024;
const MAX_REPLY: usize = 256 * 1024;
const WALL: Duration = Duration::from_secs(4);
const CPU_SECONDS: libc::rlim_t = 1;
const ADDRESS_BYTES: libc::rlim_t = 256 * 1024 * 1024;
const STACK_BYTES: libc::rlim_t = 8 * 1024 * 1024;
const SETUP_EXIT: i32 = 125;

const READY: u8 = 1;
const SOURCE: u8 = 2;
const COMPILED: u8 = 3;
const INPUT: u8 = 4;
const RESULT: u8 = 5;
const FAILURE: u8 = 6;

fn unsupported(message: impl Into<String>) -> ExecutionFailure {
    ExecutionFailure::unsupported_target("restricted", "restricted_interpreter", message)
}

fn abort(message: &str) -> ExecutionFailure {
    ExecutionFailure::new(FailureClass::HostAbort, "restricted", message)
}

fn limit(message: &str) -> ExecutionFailure {
    ExecutionFailure::new(FailureClass::ResourceLimit, "restricted", message)
}

fn read_file(path: &Path, max: usize) -> Result<Vec<u8>, ExecutionFailure> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err("restricted launcher requires regular source and input files".into());
    }
    let mut data = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if data.len() > max {
        return Err(
            limit("restricted source or input exceeds its byte quota").with_counts(
                "bytes",
                data.len(),
                max,
            ),
        );
    }
    std::str::from_utf8(&data).map_err(|_| format!("{}: expected UTF-8", path.display()))?;
    Ok(data)
}

pub(super) fn run(source: &Path, input: &Path) -> Result<String, ExecutionFailure> {
    let source = read_file(source, MAX_SOURCE)?;
    let (socket, child_socket) =
        UnixStream::pair().map_err(|_| abort("cannot create restricted channel"))?;
    let child_output = child_socket
        .try_clone()
        .map_err(|_| abort("cannot duplicate restricted channel"))?;
    let executable = std::env::current_exe()
        .map_err(|_| unsupported("cannot locate the restricted interpreter executable"))?;
    let mut command = Command::new(executable);
    command
        .arg("__restricted-worker")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(child_socket)))
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(child_output)))
        .stderr(Stdio::null());
    // SAFETY: This invokes only Linux syscalls in the child before exec. CLOEXEC
    // retains Rust's spawn-error pipe while dropping all inherited extra FDs.
    unsafe {
        command.pre_exec(|| {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let deadline = Instant::now() + WALL;
    let child = command
        .spawn()
        .map_err(|e| unsupported(format!("cannot launch restricted interpreter: {e}")))?;
    // Release the launcher copies of the worker endpoint before expecting EOF.
    drop(command);
    let mut worker = Worker { child, deadline };
    let mut channel = Channel { socket, deadline };
    let response = exchange(&mut channel, &source, input);
    match response {
        Err(ExchangeError::Local(error)) => Err(error),
        Err(ExchangeError::Protocol(e))
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Err(limit("restricted worker exceeded its wall-time quota"))
        }
        result => {
            let status = worker.wait()?;
            check_status(status)?;
            result.map_err(|_| abort("invalid or incomplete restricted worker response"))?
        }
    }
}

struct Worker {
    child: Child,
    deadline: Instant,
}

impl Worker {
    fn wait(&mut self) -> Result<ExitStatus, ExecutionFailure> {
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .map_err(|_| abort("cannot wait for restricted worker"))?
            {
                return Ok(status);
            }
            let remaining = remaining(self.deadline)
                .map_err(|_| limit("restricted worker exceeded its wall-time quota"))?;
            std::thread::sleep(remaining.min(Duration::from_millis(2)));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Child::kill checks the cached status; a reaped child is not signaled.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn check_status(status: ExitStatus) -> Result<(), ExecutionFailure> {
    if status.success() {
        return Ok(());
    }
    match (status.code(), status.signal()) {
        (Some(SETUP_EXIT), _) => Err(unsupported("cannot establish Linux worker isolation")),
        (_, Some(libc::SIGXCPU)) => Err(limit("restricted worker exceeded its CPU quota")),
        _ => Err(abort(
            "restricted worker terminated without a complete result",
        )),
    }
}

// Timeouts apply to the whole exchange, including both phases and worker exit.
struct Channel {
    socket: UnixStream,
    deadline: Instant,
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or(io::ErrorKind::TimedOut.into())
}

impl Read for Channel {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.socket
            .set_read_timeout(Some(remaining(self.deadline)?))?;
        self.socket.read(out)
    }
}

impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.socket
            .set_write_timeout(Some(remaining(self.deadline)?))?;
        self.socket.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn send(writer: &mut impl Write, tag: u8, bytes: &[u8]) -> io::Result<()> {
    let len = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidData)?;
    writer.write_all(&[tag])?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(bytes)
}

fn receive(reader: &mut impl Read, max: usize) -> io::Result<(u8, Vec<u8>)> {
    let mut header = [0; 5];
    reader.read_exact(&mut header)?;
    let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    if len > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    Ok((header[0], bytes))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    class: FailureClass,
    operation: Option<String>,
    message: String,
}

enum ExchangeError {
    Protocol(io::Error),
    Local(ExecutionFailure),
}

impl From<io::Error> for ExchangeError {
    fn from(error: io::Error) -> Self {
        Self::Protocol(error)
    }
}

fn exchange(
    channel: &mut Channel,
    source: &[u8],
    input: &Path,
) -> Result<Result<String, ExecutionFailure>, ExchangeError> {
    if receive(channel, 0)? != (READY, vec![]) {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    send(channel, SOURCE, source)?;
    let frame = receive(channel, MAX_REPLY)?;
    let (tag, bytes) = match frame {
        (COMPILED, bytes) if bytes.is_empty() => {
            let input = read_file(input, MAX_INPUT).map_err(ExchangeError::Local)?;
            send(channel, INPUT, &input)?;
            receive(channel, MAX_REPLY)?
        }
        (FAILURE, bytes) => (FAILURE, bytes),
        _ => return Err(io::Error::from(io::ErrorKind::InvalidData).into()),
    };
    if channel.read(&mut [0])? != 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    match tag {
        RESULT => Ok(Ok(String::from_utf8(bytes).map_err(io::Error::other)?)),
        FAILURE => {
            let report: Report = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
            let mut failure = ExecutionFailure::from(report.message);
            failure.class = report.class;
            failure.operation = report.operation;
            Ok(Err(failure))
        }
        _ => Err(io::Error::from(io::ErrorKind::InvalidData).into()),
    }
}

pub(super) fn worker() -> ExitCode {
    if std::env::vars_os().next().is_some() {
        return ExitCode::from(SETUP_EXIT as u8);
    }
    // Initialize the standard library's thread-local HashMap seed before
    // blocking kernel entropy. No source or runtime input has arrived yet.
    std::hint::black_box(std::hash::RandomState::new());
    if isolate().is_err() {
        return ExitCode::from(SETUP_EXIT as u8);
    }
    // SAFETY: The worker owns standard descriptors, exclusively uses them via
    // these Files, and exits directly without running runtime shutdown hooks.
    unsafe {
        let mut input = File::from_raw_fd(0);
        let mut output = File::from_raw_fd(1);
        let status = if serve(&mut input, &mut output).is_ok() {
            0
        } else {
            1
        };
        libc::_exit(status);
    }
}

fn serve(input: &mut File, output: &mut File) -> io::Result<()> {
    send(output, READY, &[])?;
    let source = receive_text(input, SOURCE, MAX_SOURCE)?;
    let result = (|| {
        let linked = Project::from_restricted_source(source)?.link_entry(Some("main"), false)?;
        let plan = linked.scalar_plan()?;
        let mut provider = VirtualProvider::default();
        let grants = EffectGrants::default();
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        plan.preflight(&bindings)?;
        send(output, COMPILED, &[]).map_err(|_| abort("restricted channel write failed"))?;
        let raw = receive_text(input, INPUT, MAX_INPUT)
            .map_err(|_| abort("invalid restricted input frame"))?;
        plan.run_entry(&raw, false, &mut bindings)
            .map(|(result, _)| result)
    })();
    if let Ok(result) = &result
        && result.len() <= MAX_REPLY
    {
        return send(output, RESULT, result.as_bytes());
    }
    let failure = result
        .err()
        .unwrap_or_else(|| limit("restricted result exceeds its byte quota"));
    let mut report = Report {
        class: failure.class,
        operation: failure.operation,
        message: failure.message,
    };
    // A JSON string needs at most six encoded bytes per input byte. Avoid
    // reserving an oversized buffer for an attacker-controlled diagnostic.
    if report.message.len() > MAX_REPLY / 8 {
        report.message = "restricted worker diagnostic exceeds its byte quota".into();
    }
    let bytes = serde_json::to_vec(&report).map_err(io::Error::other)?;
    send(output, FAILURE, &bytes)
}

fn receive_text(input: &mut File, expected: u8, max: usize) -> io::Result<String> {
    let (tag, bytes) = receive(input, max)?;
    if tag != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn isolate() -> Result<(), Box<dyn std::error::Error>> {
    use libc::*;
    let fd = |number| SeccompRule::new(vec![SeccompCondition::new(0, Dword, Eq, number).unwrap()]);
    let memory = |arg, value| SeccompCondition::new(arg, Dword, Eq, value as u64).unwrap();
    let mmap = SeccompRule::new(vec![
        memory(2, PROT_READ | PROT_WRITE),
        memory(3, MAP_PRIVATE | MAP_ANONYMOUS),
    ])?;
    let filter: BpfProgram = SeccompFilter::new(
        [
            (SYS_read, vec![fd(0)?]),
            (SYS_write, vec![fd(1)?]),
            (SYS_brk, vec![]),
            (SYS_mmap, vec![mmap]),
            (SYS_munmap, vec![]),
            (
                SYS_mremap,
                vec![SeccompRule::new(vec![memory(3, MREMAP_MAYMOVE)])?],
            ),
            (
                SYS_madvise,
                vec![SeccompRule::new(vec![memory(2, MADV_DONTNEED)])?],
            ),
            (SYS_rt_sigreturn, vec![]),
            (SYS_exit_group, vec![]),
            (SYS_exit, vec![]),
        ]
        .into_iter()
        .collect(),
        SeccompAction::Errno(EPERM as u32),
        SeccompAction::Allow,
        TargetArch::x86_64,
    )?
    .try_into()?;

    // SAFETY: This is the freshly exec'd worker. These calls affect only
    // its own descriptors, limits, dumpability and signal disposition.
    unsafe {
        if syscall(SYS_close_range, 2u32, u32::MAX, 0u32) != 0
            || prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) != 0
            || signal(SIGXCPU, SIG_DFL) == SIG_ERR
            || signal(SIGSEGV, SIG_DFL) == SIG_ERR
            || signal(SIGBUS, SIG_DFL) == SIG_ERR
        {
            return Err(io::Error::last_os_error().into());
        }
        let mut signals = std::mem::zeroed();
        sigemptyset(&mut signals);
        sigaddset(&mut signals, SIGXCPU);
        if sigprocmask(SIG_UNBLOCK, &signals, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error().into());
        }
        for (resource, soft, hard) in [
            (RLIMIT_CORE, 0, 0),
            (RLIMIT_CPU, CPU_SECONDS, CPU_SECONDS + 1),
            (RLIMIT_AS, ADDRESS_BYTES, ADDRESS_BYTES),
            (RLIMIT_STACK, STACK_BYTES, STACK_BYTES),
        ] {
            let mut current = std::mem::zeroed::<rlimit>();
            if getrlimit(resource, &mut current) != 0
                || setrlimit(
                    resource,
                    &rlimit {
                        rlim_cur: soft.min(current.rlim_cur),
                        rlim_max: hard.min(current.rlim_max),
                    },
                ) != 0
            {
                return Err(io::Error::last_os_error().into());
            }
        }
    }
    seccompiler::apply_filter_all_threads(&filter)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_and_truncated_frames_are_invalid() {
        let big = [RESULT, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(
            receive(&mut big.as_slice(), MAX_REPLY).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let short = [RESULT, 0, 0, 0, 2, b'a'];
        assert_eq!(
            receive(&mut short.as_slice(), MAX_REPLY)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn wall_deadline_bounds_a_stalled_channel() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let mut channel = Channel {
            socket,
            deadline: Instant::now() + Duration::from_millis(20),
        };
        let error = receive(&mut channel, MAX_REPLY).unwrap_err();
        assert!(matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ));
    }

    const PROBE: &str = "TESSERA_TEST_RESTRICTED";

    #[test]
    fn kernel_denies_ambient_operations_and_enforces_limits() {
        if let Ok(mode) = std::env::var(PROBE) {
            let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
            let descriptor = File::open(fixture).unwrap();
            // The subprocess exits directly. Do not apply isolation within
            // the parent harness, which needs access to test files.
            if isolate().is_err() {
                std::process::exit(SETUP_EXIT);
            }
            if mode == "cpu" {
                loop {
                    std::hint::spin_loop();
                }
            }
            // SAFETY: Probes use a local fixture, an unconnected Unix socket,
            // a nonexistent executable and anonymous memory. No network or
            // installed program is contacted, even on an unexpected success.
            unsafe {
                use std::os::fd::AsRawFd;
                let allowed = libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                let oversized = libc::mmap(
                    std::ptr::null_mut(),
                    ADDRESS_BYTES as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                let memory_limited = allowed != libc::MAP_FAILED
                    && oversized == libc::MAP_FAILED
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ENOMEM);
                let mut byte = 0u8;
                let opened = libc::open(c"/".as_ptr(), libc::O_RDONLY);
                let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                let read = libc::read(descriptor.as_raw_fd(), (&raw mut byte).cast(), 1);
                let exec = libc::execve(
                    c"".as_ptr(),
                    [c"".as_ptr(), std::ptr::null()].as_ptr(),
                    [std::ptr::null()].as_ptr(),
                );
                let exec_denied =
                    exec == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                libc::_exit(i32::from(
                    !(memory_limited && opened == -1 && socket == -1 && read == -1 && exec_denied),
                ));
            }
        }
        let launch = |mode| {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "restricted::linux::tests::kernel_denies_ambient_operations_and_enforces_limits"])
                .env(PROBE, mode)
                .spawn()
                .unwrap();
            Worker {
                child,
                deadline: Instant::now() + WALL,
            }
            .wait()
            .unwrap()
        };
        assert!(launch("operations").success());
        let failure = check_status(launch("cpu")).unwrap_err();
        assert_eq!(failure.class, FailureClass::ResourceLimit);
        assert!(failure.message.contains("CPU"));
        assert_eq!(
            check_status(ExitStatus::from_raw(SETUP_EXIT << 8))
                .unwrap_err()
                .class,
            FailureClass::UnsupportedTarget
        );
    }
}
