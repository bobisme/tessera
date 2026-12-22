//! Native simulation launcher. Given the same generated entry and launch
//! options, the seed determines every virtual scheduling and fault choice.
use crate::shared::Arc;
use super::*;
use crate::time_values::VirtualClock;
use std::{cell::RefCell, collections::BTreeMap, fs::File, io::Read, rc::Rc};

const FORMAT: &str = "tessera-native-simulation/1";
const MAX_TRANSCRIPT: usize = 16 * 1024 * 1024;
type Result<T, E = NativeFailure> = std::result::Result<T, E>;

fn fail(class: FailureClass, operation: &'static str, message: impl Into<String>) -> NativeFailure {
    Site::new(operation).fail(class, message)
}

fn usage(message: impl Into<String>) -> NativeFailure {
    fail(FailureClass::Precondition, "simulation.launch", message)
}

fn divergence(message: impl Into<String>) -> NativeFailure {
    fail(FailureClass::Diagnostic, "simulation.replay", message)
}

#[derive(Default)]
struct Scenario {
    grants: Grants,
    arguments: Vec<OsString>,
    files: BTreeMap<OsString, Arc<[u8]>>,
    input: String,
    faults: bool,
}

impl Scenario {
    fn parse(options: &[String]) -> Result<Self> {
        let mut scenario = Self::default();
        let mut args = options.iter().map(String::as_str);
        let mut input = None;
        while let Some(arg) = args.next() {
            match arg {
                "--input" if input.is_none() => {
                    input = Some(args.next().ok_or_else(|| usage("--input needs a value"))?);
                }
                "--arg" => scenario.arguments.push(
                    args.next()
                        .ok_or_else(|| usage("--arg needs a value"))?
                        .into(),
                ),
                "--args" => scenario.grants.args = true,
                "--stdout" => scenario.grants.stdout = true,
                "--clock-monotonic" => scenario.grants.clock.0 = true,
                "--clock-wall" => scenario.grants.clock.1 = true,
                "--timer" => scenario.grants.clock.2 = true,
                "--faults" => scenario.faults = true,
                "--file" => {
                    let key = args
                        .next()
                        .filter(|key| !key.is_empty())
                        .ok_or_else(|| usage("--file needs a virtual key and text"))?;
                    let text = args
                        .next()
                        .ok_or_else(|| usage("--file needs a virtual key and text"))?;
                    if scenario
                        .files
                        .insert(key.into(), text.as_bytes().into())
                        .is_some()
                    {
                        return Err(usage("duplicate virtual file key"));
                    }
                }
                flag if flag.starts_with("--read=") && flag.len() > 7 => {
                    scenario.grants.reads.insert(flag[7..].into());
                }
                flag if flag.starts_with("--write=") && flag.len() > 8 => {
                    scenario.grants.writes.insert(flag[8..].into());
                }
                _ => return Err(usage("invalid virtual option")),
            }
        }
        if !scenario.arguments.is_empty() && !scenario.grants.args {
            return Err(usage("--arg requires --args"));
        }
        scenario.input = input.unwrap_or_default().to_owned();
        Ok(scenario)
    }
}

// The seed is external; separate fixed streams keep fault and schedule draws
// independent. SplitMix64 is used only for reproducible test choices.
struct Choices(u64);

impl Choices {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
        value ^ (value >> 31)
    }
}

enum Events {
    Record(String),
    Replay { raw: String, offset: usize },
}

struct Causality {
    events: Events,
    index: usize,
    path: Vec<u64>,
    failure: Option<NativeFailure>,
}

impl Causality {
    fn check(&self) -> Result<()> {
        self.failure.clone().map_or(Ok(()), Err)
    }

    fn event(&mut self, operation: &'static str, detail: impl std::fmt::Debug) -> Result<()> {
        self.check()?;
        use std::fmt::Write;
        let line = format!("{:?} {operation} {detail:?}", self.path);
        let failure = match &mut self.events {
            Events::Record(record) if line.len() + record.len() < MAX_TRANSCRIPT => {
                writeln!(record, "{line}").unwrap();
                None
            }
            Events::Record(_) => Some(fail(
                FailureClass::ResourceLimit,
                "simulation.record",
                "transcript exceeds 16 MiB",
            )),
            Events::Replay { raw, offset } => match raw[*offset..].split_once('\n') {
                Some((expected, _)) if line == expected => {
                    *offset += expected.len() + 1;
                    None
                }
                Some(_) => Some(divergence(format!(
                    "event {} for task {:?}: {operation} differs from the transcript",
                    self.index + 1,
                    self.path,
                ))),
                None => Some(divergence(format!(
                    "missing event {} for task {:?}: {operation}",
                    self.index + 1,
                    self.path,
                ))),
            },
        };
        self.failure = failure;
        self.index += 1;
        self.check()
    }

    fn finish(&mut self, outcome: &Result<(String, Vec<String>)>) -> Result<()> {
        match outcome {
            Ok(value) => self.event("return", value)?,
            Err(error) => self.event("failure", error.json())?,
        }
        if let Events::Replay { raw, offset } = &self.events
            && *offset != raw.len()
        {
            return Err(divergence(format!(
                "trailing events after event {}",
                self.index
            )));
        }
        Ok(())
    }
}

struct Virtual<'a> {
    causality: Rc<RefCell<Causality>>,
    schedule: Choices,
    faults: Option<Choices>,
    files: BTreeMap<OsString, Arc<[u8]>>,
    arguments: &'a [OsString],
    clock: VirtualClock,
    start: Instant,
    next_file: u64,
}

fn verify_io(
    causality: &Rc<RefCell<Causality>>,
    operation: &'static str,
    detail: impl std::fmt::Debug,
) -> Result<(), IoError> {
    // The sticky diagnostic takes precedence over this internal transport
    // error at the operation boundary and at launcher exit.
    causality
        .borrow_mut()
        .event(operation, detail)
        .map_err(|_| IoError::Unavailable)
}

struct Cursor {
    causality: Rc<RefCell<Causality>>,
    id: u64,
    bytes: Arc<[u8]>,
    offset: usize,
}

impl ScopedFile for Cursor {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
        let len = (self.bytes.len() - self.offset).min(limit as usize);
        let chunk = &self.bytes[self.offset..self.offset + len];
        verify_io(&self.causality, "file.pull", (self.id, limit, chunk))?;
        self.offset += len;
        Ok(chunk.to_vec())
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError> {
        verify_io(&self.causality, "file.release", self.id)?;
        Ok(())
    }
}

impl Provider for Virtual<'_> {
    fn supports(&self, cap: Capability) -> bool {
        matches!(
            cap,
            Capability::ReadText
                | Capability::ReadFile
                | Capability::ReplaceFileAtomic
                | Capability::Arguments
                | Capability::Stdout
                | Capability::MonotonicClock
                | Capability::WallClock
                | Capability::Timer
        )
    }

    fn args(&mut self) -> Result<Vec<OsString>, IoError> {
        verify_io(&self.causality, "cli.args", self.arguments)?;
        Ok(self.arguments.to_vec())
    }

    fn print(&mut self, text: &str) -> Result<(), IoError> {
        verify_io(&self.causality, "io.stdout", text)
    }

    fn read_bounded(&mut self, key: &OsStr, request: ReadRequest) -> Result<ReadOutput, IoError> {
        let result = self
            .files
            .get(key)
            .ok_or(IoError::NotFound)
            .and_then(|bytes| {
                bounded_read::read(&mut bytes.as_ref(), request, |_| IoError::Unavailable)
                    .map_err(Into::into)
            });
        verify_io(&self.causality, "fs.read", (key, request, &result))?;
        result
    }

    fn open_read(&mut self, key: &OsStr) -> Result<Box<dyn ScopedFile>, IoError> {
        let id = self.next_file;
        let bytes = self.files.get(key).ok_or(IoError::NotFound);
        verify_io(
            &self.causality,
            "file.open",
            (key, bytes.as_ref().map(|_| id)),
        )?;
        let bytes = bytes?.clone();
        self.next_file += 1;
        Ok(Box::new(Cursor {
            causality: self.causality.clone(),
            id,
            bytes,
            offset: 0,
        }))
    }

    fn replace(&mut self, key: &OsStr, bytes: &[u8]) -> Result<(), IoError> {
        let outcome = if key.as_encoded_bytes().contains(&b'/') {
            Err(IoError::Denied)
        } else if self.faults.as_mut().is_some_and(|rng| rng.next() % 4 == 0) {
            Err(IoError::DiskFull)
        } else {
            Ok(())
        };
        verify_io(&self.causality, "fs.replace_atomic", (key, bytes, outcome))?;
        outcome?;
        self.files.insert(key.into(), bytes.into());
        Ok(())
    }

    fn monotonic_now(&mut self) -> Result<Instant> {
        let now = self.clock.monotonic_now();
        self.causality
            .borrow_mut()
            .event("time.monotonic", now.since(&self.start)?.as_nanos())?;
        Ok(now)
    }

    fn wall_now(&mut self) -> Result<Timestamp> {
        let now = self.clock.wall_now()?;
        self.causality
            .borrow_mut()
            .event("time.wall", now.unix_nanos())?;
        Ok(now)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<()> {
        let mut next = self.clock.clone();
        next.sleep_until(deadline)?;
        self.causality.borrow_mut().event(
            "time.sleep_until",
            (
                deadline.since(&self.start)?.as_nanos(),
                next.monotonic_now().since(&self.start)?.as_nanos(),
            ),
        )?;
        self.clock = next;
        Ok(())
    }

    fn sleep(&mut self, duration: Duration) -> Result<()> {
        let mut next = self.clock.clone();
        next.sleep(duration)?;
        self.causality.borrow_mut().event(
            "time.sleep",
            (
                duration.as_nanos(),
                next.monotonic_now().since(&self.start)?.as_nanos(),
            ),
        )?;
        self.clock = next;
        Ok(())
    }

    fn set_task_path(&mut self, path: &[u64]) {
        self.causality.borrow_mut().path = path.to_vec();
    }

    fn choose_task(&mut self, paths: &[&[u64]]) -> Result<usize> {
        let selected = if paths.len() == 1 {
            0
        } else {
            (self.schedule.next() % paths.len() as u64) as usize
        };
        self.causality
            .borrow_mut()
            .event("task.dispatch", (paths, paths[selected]))?;
        Ok(selected)
    }

    fn check_simulation(&self) -> Result<()> {
        self.causality.borrow().check()
    }
}

fn header(identity: &str, seed: u64, options: &[String]) -> String {
    use std::fmt::Write;
    let mut header = format!("{FORMAT}\n{identity}\n{seed}\n{}\n", options.len());
    for option in options {
        for byte in option.bytes() {
            write!(header, "{byte:02x}").unwrap();
        }
        header.push('\n');
    }
    header
}

fn read_transcript(path: &str, identity: &str) -> Result<(u64, Vec<String>, Events)> {
    let mut bytes = Vec::new();
    let mut file = File::open(path)
        .map_err(transcript_io)?
        .take(MAX_TRANSCRIPT as u64 + 1);
    file.read_to_end(&mut bytes).map_err(transcript_io)?;
    let raw = String::from_utf8(bytes).map_err(|_| divergence("transcript is not UTF-8"))?;
    if raw.len() > MAX_TRANSCRIPT || !raw.ends_with('\n') {
        return Err(divergence("oversized or incomplete transcript"));
    }
    let mut suffix = raw.as_str();
    let mut line = || {
        let (line, rest) = suffix.split_once('\n')?;
        suffix = rest;
        Some(line)
    };
    if line() != Some(FORMAT) || line() != Some(identity) {
        return Err(divergence(
            "incompatible transcript format or generated build identity",
        ));
    }
    let invalid = || divergence("invalid transcript scenario");
    let seed = line()
        .and_then(|value| value.parse().ok())
        .ok_or_else(invalid)?;
    let count: usize = line()
        .and_then(|value| value.parse().ok())
        .ok_or_else(invalid)?;
    let options = (0..count)
        .map(|_| {
            let option = line().ok_or_else(invalid)?;
            if option.len() % 2 != 0 || !option.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(invalid());
            }
            let bytes = (0..option.len())
                .step_by(2)
                .map(|offset| u8::from_str_radix(&option[offset..offset + 2], 16).unwrap())
                .collect();
            String::from_utf8(bytes).map_err(|_| invalid())
        })
        .collect::<Result<Vec<_>>>()?;
    let offset = raw.len() - suffix.len();
    Ok((seed, options, Events::Replay { raw, offset }))
}

fn transcript_io(error: io::Error) -> NativeFailure {
    fail(
        FailureClass::HostOperation,
        "simulation.transcript",
        error.to_string(),
    )
}

pub(crate) fn main(
    identity: &str,
    replay_only: bool,
    packages: &'static [PackageCeiling],
    preflight: impl FnOnce(&Bindings<'_>) -> Result<()>,
    run: impl FnOnce(&str, &mut Bindings<'_>) -> Result<(String, Vec<String>)>,
) -> std::process::ExitCode {
    let result = (|| {
        let args = std::env::args_os()
            .skip(1)
            .map(|arg| {
                arg.into_string()
                    .map_err(|_| usage("expected UTF-8 launch options"))
            })
            .collect::<Result<Vec<_>>>()?;
        let (seed, options, events, record) = match args.as_slice() {
            [flag, path] if flag == "--replay" => {
                let (seed, options, events) = read_transcript(path, identity)?;
                (seed, options, events, None)
            }
            [flag, seed, options @ ..] if flag == "--seed" && !replay_only => {
                let seed = seed
                    .parse()
                    .map_err(|_| usage("--seed needs an unsigned 64-bit integer"))?;
                let (record, options) = match options {
                    [flag, path, remaining @ ..] if flag == "--record" => (Some(path), remaining),
                    _ => (None, options),
                };
                let header = header(identity, seed, options);
                if header.len() > MAX_TRANSCRIPT {
                    return Err(usage("scenario exceeds transcript limit"));
                }
                (seed, options.to_vec(), Events::Record(header), record)
            }
            _ => {
                return Err(usage(if replay_only {
                    "expected --replay FILE"
                } else {
                    "expected --seed SEED [--record FILE] [virtual options] or --replay FILE"
                }));
            }
        };
        let scenario = Scenario::parse(&options)?;
        let causality = Rc::new(RefCell::new(Causality {
            events,
            index: 0,
            path: Vec::new(),
            failure: None,
        }));
        let clock = VirtualClock::new(Timestamp::from_unix_nanos(0));
        let mut provider = Virtual {
            causality: causality.clone(),
            schedule: Choices(seed),
            faults: scenario.faults.then_some(Choices(seed ^ 0x6661756c7473)),
            files: scenario.files,
            arguments: &scenario.arguments,
            start: clock.monotonic_now(),
            next_file: 0,
            clock,
        };
        let mut bindings = Bindings {
            provider: &mut provider,
            grants: &scenario.grants,
            packages,
            task_rights: None,
        };
        let outcome = preflight(&bindings).and_then(|()| run(&scenario.input, &mut bindings));
        let mut causality = causality.borrow_mut();
        causality.finish(&outcome)?;
        if let Some(path) = record
            && let Events::Record(transcript) = &causality.events
        {
            File::create_new(path)
                .and_then(|mut file| file.write_all(transcript.as_bytes()))
                .map_err(transcript_io)?;
        }
        let (output, warnings) = outcome?;
        for warning in warnings {
            eprintln!("{warning}");
        }
        writeln!(io::stdout().lock(), "{output}").map_err(transcript_io)?;
        Ok(())
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.json());
            std::process::ExitCode::FAILURE
        }
    }
}
