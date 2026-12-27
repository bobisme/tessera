use super::*;
use crate::source::{Kind, TextLiteral, Token, lower_text, scan};
use serde::Deserialize;

pub(super) fn cases(file: &Path, source: &str) -> Result<Vec<Case>, String> {
    let (cases, errors) = all(file, source);
    errors.into_iter().next().map_or(Ok(cases), Err)
}

/// The scenarios, and the first error in each of the others.
pub(super) fn all(file: &Path, source: &str) -> (Vec<Case>, Vec<String>) {
    let mut names = BTreeSet::new();
    let mut cases = vec![];
    let mut errors = vec![];
    for (line, text) in crate::modules::simulation_regions(source) {
        match case(file, line, text) {
            Ok(case) if !names.insert(case.name.clone()) => errors.push(format!(
                "{}:{line}: duplicate simulation name",
                file.display()
            )),
            Ok(case) => cases.push(case),
            Err(error) => errors.push(error),
        }
    }
    (cases, errors)
}

#[derive(Clone, Copy)]
struct Line<'a> {
    file: &'a Path,
    number: usize,
    text: &'a str,
    tokens: &'a [Token],
}

impl<'a> Line<'a> {
    fn number(self) -> usize {
        self.number
    }

    fn column(self) -> usize {
        self.tokens[0].column
    }

    fn err(self, message: &str) -> String {
        format!("{}:{}: {message}", self.file.display(), self.number())
    }

    fn word(self, i: usize) -> &'a str {
        self.tokens
            .get(i)
            .map_or("", |token| &self.text[token.span.clone()])
    }

    fn name(self, i: usize) -> Result<&'a str, String> {
        if matches!(self.tokens.get(i), Some(token) if token.kind == Kind::Name) {
            Ok(self.word(i))
        } else {
            Err(self.err("expected a name"))
        }
    }

    fn literal(self, i: usize) -> Result<String, String> {
        match self.tokens.get(i).map(|token| lower_text(self.text, token)) {
            Some(Ok(TextLiteral::Plain(value))) => Ok(value),
            _ => Err(self.err("expected a plain text literal")),
        }
    }

    fn tail(self, i: usize) -> Self {
        Self {
            tokens: &self.tokens[i..],
            ..self
        }
    }

    fn call(self) -> Result<(&'a str, Vec<Value>, usize), String> {
        let start = if self.word(0) == "sim" && self.word(1) == "." {
            2
        } else {
            0
        };
        let name = self.name(start)?;
        if self.word(start + 1) != "(" {
            return Err(self.err("expected a call"));
        }
        let close = (start + 2..self.tokens.len())
            .find(|&i| self.word(i) == ")")
            .ok_or_else(|| self.err("expected ')' after call arguments"))?;
        let mut args = String::from("[");
        let mut cursor = self.tokens[start + 1].span.end;
        for token in &self.tokens[start + 2..close] {
            if token.kind == Kind::Text {
                args.push_str(&self.text[cursor..token.span.start]);
                let TextLiteral::Plain(value) = lower_text(self.text, token)? else {
                    return Err(self.err("call arguments cannot contain interpolated text"));
                };
                args.push_str(&serde_json::to_string(&value).expect("serializable text"));
                cursor = token.span.end;
            }
        }
        args.push_str(&self.text[cursor..self.tokens[close].span.start]);
        args.push(']');
        let values = serde_json::from_str(&args)
            .map_err(|_| self.err("expected comma-separated JSON-shaped literals"))?;
        Ok((name, values, close + 1))
    }

    fn whole_call(self) -> Result<(&'a str, Vec<Value>), String> {
        let (name, values, end) = self.call()?;
        if end != self.tokens.len() {
            return Err(self.err("unexpected text after call"));
        }
        Ok((name, values))
    }
}

fn case(file: &Path, offset: usize, text: &str) -> Result<Case, String> {
    let scanned = scan(text);
    if let Some(problem) = scanned.problems.first() {
        return Err(format!(
            "{}:{}: {}",
            file.display(),
            offset + problem.line,
            problem.message
        ));
    }
    let tokens: Vec<_> = scanned
        .tokens
        .into_iter()
        .filter(|token| !matches!(token.kind, Kind::Comment | Kind::Doc))
        .collect();
    let mut lines = tokens.chunk_by(|a, b| a.line == b.line).map(|tokens| Line {
        file,
        number: offset + tokens[0].line,
        text,
        tokens,
    });
    let header = lines.next().unwrap();
    if header.word(0) != "sim" || header.tokens.len() != 2 {
        return Err(header.err("expected sim followed by one quoted name"));
    }
    let name = header.literal(1)?;
    if name.is_empty() {
        return Err(header.err("simulation name cannot be empty"));
    }
    let Some(first) = lines.next() else {
        return Err(header.err("expected an indented simulation body"));
    };
    let base = first.column();
    let mut lines = std::iter::once(first).chain(lines).peekable();
    let mut case = Case {
        name,
        line: offset,
        config: Config::new(0, DEFAULT_BUDGETS),
        grants: EffectGrants::default(),
        faults: Vec::new(),
        replacements: Vec::new(),
        schedules: Vec::new(),
        assertions: Vec::new(),
        properties: Vec::new(),
        invariants: Vec::new(),
    };
    let mut phase = 0;
    while let Some(line) = lines.next() {
        if line.column() != base || base == 0 {
            return Err(line.err("expected an indented section header"));
        }
        let next = match line.word(0) {
            "seed" => 1,
            "setup" => 2,
            "fault" => 3,
            "run" => 4,
            "expect" => 5,
            _ => return Err(line.err("expected seed, setup, fault, run or expect")),
        };
        if next < phase || next == phase && next != 4 {
            return Err(line.err("simulation sections are out of order or repeated"));
        }
        phase = next;
        if phase == 1 {
            if line.tokens.len() != 2 {
                return Err(line.err("expected one unsigned seed"));
            }
            case.config.seed = line
                .word(1)
                .replace('_', "")
                .parse()
                .map_err(|_| line.err("expected a u64 seed"))?;
            continue;
        }
        if phase != 4 && line.tokens.len() != 1 {
            return Err(line.err("unexpected text after section header"));
        }
        let mut body = Vec::new();
        while lines.peek().is_some_and(|row| row.column() > base) {
            body.push(lines.next().unwrap());
        }
        if body.is_empty() {
            return Err(line.err("expected an indented section body"));
        }
        if let Some(row) = body.iter().find(|row| row.column() != body[0].column()) {
            return Err(row.err("inconsistent section indentation"));
        }
        match phase {
            2 => setup(&mut case, &body)?,
            3 => faults(&mut case, &body)?,
            4 => add_schedule(&mut case, line, &body)?,
            5 => expectations(&mut case, &body)?,
            _ => unreachable!(),
        }
    }
    if case.schedules.is_empty() || phase != 5 {
        return Err(header.err("a simulation requires run and expect sections"));
    }
    Ok(case)
}

fn setup(case: &mut Case, body: &[Line<'_>]) -> Result<(), String> {
    let config = &mut case.config;
    let mut settings = BTreeSet::new();
    let grants = &mut case.grants;
    for &line in body {
        let (name, args) = line.whole_call()?;
        match (name, args.as_slice()) {
            ("model", [Value::String(model)]) => {
                let provider = match model.as_str() {
                    "text-files/1" => ProviderVersion::TextFilesV1,
                    "stdout/1" => ProviderVersion::StdoutV1,
                    "random-system/1" => ProviderVersion::RandomSystemV1,
                    "files/1" => ProviderVersion::FilesV1,
                    "files/2" => ProviderVersion::FilesV2,
                    "process/1" => ProviderVersion::ProcessV1,
                    "arguments/1" => ProviderVersion::ArgumentsV1,
                    "environment/1" => ProviderVersion::EnvironmentV1,
                    "stderr/1" => ProviderVersion::StderrV1,
                    "read-files/1" => ProviderVersion::ReadFilesV1,
                    "virtual-monotonic/1" => ProviderVersion::VirtualMonotonicV1,
                    _ => return Err(line.err("unknown or unavailable simulation model")),
                };
                if !config.providers.insert(provider) {
                    return Err(line.err("duplicate simulation model"));
                }
            }
            ("atomicRename", [policy]) if settings.insert(name) => {
                config.atomic_rename = AtomicRename::deserialize(policy.clone())
                    .map_err(|_| line.err("unknown atomic rename persistence policy"))?;
            }
            ("writeFile", [Value::String(path), Value::String(text)]) => {
                if config.file_bytes.contains_key(path)
                    || config.files.insert(path.clone(), text.clone()).is_some()
                {
                    return Err(line.err("duplicate initial file"));
                }
            }
            ("writeBytes", [Value::String(path), data]) => {
                if config.files.contains_key(path)
                    || config
                        .file_bytes
                        .insert(path.clone(), bytes(line, data)?)
                        .is_some()
                {
                    return Err(line.err("duplicate initial file"));
                }
            }
            ("stdin", [data]) if settings.insert(name) => config.stdin = bytes(line, data)?,
            ("env", [Value::String(key), Value::String(value)]) => {
                if config
                    .environment
                    .insert(key.clone(), value.clone())
                    .is_some()
                {
                    return Err(line.err("duplicate environment key"));
                }
            }
            ("args", args) if settings.insert(name) => {
                config.args = args
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| line.err("args requires text arguments"))
                    })
                    .collect::<Result<_, _>>()?;
            }
            ("epoch", [epoch]) if settings.insert(name) => config.epoch = signed(line, epoch)?,
            ("limits", [fuel, events, horizon]) if settings.insert(name) => {
                config.budgets = Budgets {
                    fuel: bounded(line, fuel, 1_000_000)?,
                    events: bounded(line, events, 4_096)?,
                    horizon: natural(line, horizon)?,
                };
            }
            ("grantRead", [Value::String(path)]) => *grants = std::mem::take(grants).read(path),
            ("grantWrite", [Value::String(path)]) => *grants = std::mem::take(grants).write(path),
            ("grantStdout", []) => *grants = std::mem::take(grants).stdout(),
            ("grantStderr", []) => *grants = std::mem::take(grants).stderr(),
            ("grantStdin", []) => *grants = std::mem::take(grants).stdin(),
            ("grantArgs", []) => *grants = std::mem::take(grants).args(),
            ("grantEnv", [Value::String(key)]) => *grants = std::mem::take(grants).env(key),
            ("grantRandomSystem", []) => *grants = std::mem::take(grants).random_system(),
            ("grantMonotonic", []) => *grants = std::mem::take(grants).monotonic_clock(),
            ("grantTimer", []) => *grants = std::mem::take(grants).timer(),
            _ => return Err(line.err("unknown, repeated or malformed setup directive")),
        }
    }
    if settings.contains("atomicRename") && !config.providers.contains(&ProviderVersion::FilesV2) {
        return Err(body[0].err("atomicRename requires files/2"));
    }
    Ok(())
}

fn bytes(line: Line<'_>, data: &Value) -> Result<Vec<u8>, String> {
    if let Some(text) = data.as_str() {
        return Ok(text.as_bytes().to_vec());
    }
    let invalid = || line.err("expected text or an array of bytes in 0..=255");
    data.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|item| {
            item.as_u64()
                .and_then(|value| u8::try_from(value).ok())
                .ok_or_else(invalid)
        })
        .collect()
}

fn natural(line: Line<'_>, value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| line.err("expected an unsigned integer"))
}

fn signed(line: Line<'_>, value: &Value) -> Result<i64, String> {
    value
        .as_i64()
        .ok_or_else(|| line.err("expected a signed integer"))
}

fn bounded(line: Line<'_>, value: &Value, max: usize) -> Result<usize, String> {
    natural(line, value)
        .ok()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|&value| value <= max)
        .ok_or_else(|| line.err(&format!("expected an integer in 0..={max}")))
}

fn operation(line: Line<'_>) -> Result<(Operation, usize), String> {
    let (name, args, end) = line.call()?;
    let op = match (name, args.as_slice()) {
        ("readText", [Value::String(path)]) => Operation::ReadText(path.clone()),
        ("writeText", [Value::String(path)]) => Operation::WriteText(path.clone()),
        ("rename", [Value::String(source), Value::String(destination)]) => Operation::Rename {
            source: source.clone(),
            destination: destination.clone(),
        },
        ("stdout", []) => Operation::Stdout,
        ("stderr", []) => Operation::Stderr,
        ("stdin", []) => Operation::Stdin,
        ("openTruncate", [Value::String(path)]) => Operation::OpenTruncate(path.clone()),
        ("writeHandle", [Value::String(path)]) => Operation::WriteHandle(path.clone()),
        ("writePrefix", [Value::String(path)]) => Operation::WriteHandle(path.clone()),
        ("bufferWrite", [Value::String(path)]) => Operation::BufferWrite(path.clone()),
        ("flushHandle", [Value::String(path)]) => Operation::FlushHandle(path.clone()),
        ("syncFile", [Value::String(path)]) => Operation::SyncFile(path.clone()),
        ("syncDirectory", []) => Operation::SyncDirectory,
        ("closeHandle", [Value::String(path)]) => Operation::CloseHandle(path.clone()),
        ("replaceFileAtomic", [Value::String(path)]) => Operation::ReplaceFileAtomic(path.into()),
        ("args", []) => Operation::Arguments,
        ("env", [Value::String(key)]) => Operation::Environment(key.clone()),
        ("systemSeed", []) => Operation::SystemSeed,
        ("wallNow", []) => Operation::WallNow,
        _ => return Err(line.err("unknown or malformed operation selector")),
    };
    Ok((op, end))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplacementSettings {
    #[serde(default)]
    writes: Vec<WriteStep>,
    crash: Option<CrashInjection>,
    #[serde(default)]
    fail_directory_sync: bool,
}

fn faults(case: &mut Case, body: &[Line<'_>]) -> Result<(), String> {
    let mut optional = 0u32;
    let mut selectors = BTreeSet::new();
    for &line in body {
        let mut start = 0;
        let optional_bit = if line.word(start) == "optional" {
            start += 1;
            if optional == 63 {
                return Err(line.err("at most 63 optional faults are permitted"));
            }
            let bit = optional;
            optional += 1;
            Some(bit)
        } else {
            None
        };
        let task = if line.word(start) == "task" {
            let task = line
                .word(start + 1)
                .parse::<u64>()
                .map_err(|_| line.err("expected an unsigned task epoch after 'task'"))?;
            start += 2;
            TaskId(task)
        } else {
            TaskId::ROOT
        };
        let occurrence = match line.word(start) {
            "next" => {
                start += 1;
                NonZeroUsize::MIN
            }
            "at" => {
                let ordinal = line
                    .word(start + 1)
                    .parse::<NonZeroUsize>()
                    .map_err(|_| line.err("expected a positive fault occurrence after 'at'"))?;
                start += 2;
                ordinal
            }
            _ => return Err(line.err("expected 'next' or 'at N' before the fault operation")),
        };
        let (operation, end) = operation(line.tail(start))?;
        let end = start + end;
        if !selectors.insert((task, operation.clone(), occurrence)) {
            return Err(line.err("duplicate fault selector"));
        }
        if let Operation::ReplaceFileAtomic(destination) = operation {
            if !case.config.providers.contains(&ProviderVersion::FilesV2)
                || case.config.atomic_rename == AtomicRename::Unsupported
            {
                return Err(line.err("replacement faults require files/2 with atomic rename"));
            }
            let (name, args) = line.tail(end).whole_call()?;
            let ("with", [settings]) = (name, args.as_slice()) else {
                return Err(line.err("expected with({...}) after the replacement selector"));
            };
            let settings = ReplacementSettings::deserialize(settings.clone())
                .map_err(|_| line.err("invalid replacement fault settings"))?;
            if !files_v2::replacement_name(&destination)
                || settings
                    .crash
                    .is_some_and(|point| point.point == CrashPoint::AfterWrite(0))
                || settings.writes.is_empty()
                    && settings.crash.is_none()
                    && !settings.fail_directory_sync
            {
                return Err(line.err("invalid replacement fault"));
            }
            case.replacements.push(ScriptedReplacement {
                rule: ReplacementFault {
                    task,
                    destination,
                    occurrence,
                    writes: settings.writes,
                    crash: settings.crash,
                    fail_directory_sync: settings.fail_directory_sync,
                },
                optional_bit,
            });
            continue;
        }
        if line.word(end) != "fails" || line.tokens.len() != end + 2 {
            return Err(line.err("expected 'fails ERROR' after the fault operation"));
        }
        let error = match line.word(end + 1) {
            "NotFound" => IoError::NotFound,
            "Unavailable" => IoError::Unavailable,
            "DiskFull" => IoError::DiskFull,
            "BrokenPipe" => IoError::BrokenPipe,
            _ => return Err(line.err("unsupported simulated I/O fault")),
        };
        if !super::super::supports_fault(&operation, error) {
            return Err(line.err("unsupported fault for the selected operation"));
        }
        case.faults.push(ScriptedFault {
            rule: FaultRule {
                task,
                operation,
                occurrence,
                error,
            },
            optional_bit,
        });
    }
    Ok(())
}

fn add_schedule(case: &mut Case, header: Line<'_>, body: &[Line<'_>]) -> Result<(), String> {
    let name = match header.tokens.len() {
        1 if case.schedules.is_empty() => "default".into(),
        2 => header.literal(1)?,
        _ => return Err(header.err("additional run sections need a quoted schedule name")),
    };
    if name.is_empty() || case.schedules.iter().any(|schedule| schedule.name == name) {
        return Err(header.err("empty or duplicate schedule name"));
    }
    let mut bindings = BTreeSet::new();
    let mut handles = BTreeSet::new();
    let actions = body
        .iter()
        .map(|&line| {
            if line.word(1) == "←" {
                let binding = line.name(0)?;
                if !bindings.insert(binding) {
                    return Err(line.err("duplicate run result binding"));
                }
                let (name, args) = line.tail(2).whole_call()?;
                let binding = binding.to_owned();
                return match (name, args.as_slice()) {
                    ("main", _) if line.word(2) == "main" => Ok(Action::Entry { line: line.number(), binding, args }),
                    ("openTruncate", [Value::String(path)]) => {
                        handles.insert(line.word(0));
                        Ok(Action::OpenTruncate { binding, path: path.clone() })
                    }
                    ("writeHandle", [Value::String(handle), data]) if handles.contains(handle.as_str()) => {
                        Ok(Action::WriteHandle { binding, handle: handle.clone(), bytes: bytes(line, data)? })
                    }
                    ("writePrefix" | "bufferWrite", [Value::String(handle), data, limit]) if handles.contains(handle.as_str()) => {
                        Ok(Action::PrefixWrite { binding, handle: handle.clone(), bytes: bytes(line, data)?,
                            limit: bounded(line, limit, usize::MAX)?, buffered: name == "bufferWrite" })
                    }
                    ("flushHandle", [Value::String(handle)]) if handles.contains(handle.as_str()) => {
                        Ok(Action::FlushHandle { binding, handle: handle.clone() })
                    }
                    ("syncFile", [Value::String(handle)]) if handles.contains(handle.as_str()) => {
                        Ok(Action::SyncFile { binding, handle: handle.clone() })
                    }
                    ("closeHandle", [Value::String(handle)]) if handles.contains(handle.as_str()) => {
                        Ok(Action::CloseHandle { binding, handle: handle.clone() })
                    }
                    _ => Err(line.err("expected main(...) or a virtual handle operation with a previously opened binding")),
                };
            }
            let (name, args) = line.whole_call()?;
            match (name, args.as_slice()) {
                ("timer", [source, delay]) => Ok(Action::Timer {
                    source: natural(line, source)?,
                    delay: signed(line, delay)?,
                }),
                ("advance", []) => Ok(Action::Advance),
                ("correctWall", [timestamp]) => Ok(Action::CorrectWall(signed(line, timestamp)?)),
                ("restart", []) => Ok(Action::Restart),
                ("powerLoss", []) => Ok(Action::PowerLoss),
                ("syncDirectory", []) => Ok(Action::SyncDirectory),
                ("acknowledge", [Value::String(binding)]) if bindings.contains(binding.as_str()) => {
                    Ok(Action::Acknowledge(binding.clone()))
                }
                _ => Err(line.err("expected a main invocation or a virtual world directive")),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !actions
        .iter()
        .any(|action| matches!(action, Action::Entry { .. }))
    {
        return Err(header.err("each schedule must invoke the application"));
    }
    case.schedules.push(Schedule { name, actions });
    Ok(())
}

fn expectations(case: &mut Case, body: &[Line<'_>]) -> Result<(), String> {
    for &line in body {
        match line.word(0) {
            "always" | "after" => {
                let (after, start) = if line.word(0) == "after" {
                    let (operation, end) = operation(line.tail(1))?;
                    (Some(operation), 1 + end)
                } else {
                    (None, 1)
                };
                case.invariants.push(StateAssertion {
                    line: line.number(),
                    after,
                    check: state_check(line.tail(start), line)?,
                });
            }
            "check" if line.word(2) == "(" => {
                let property = property(case, line)?;
                case.properties.push(property);
            }
            _ => case.assertions.push(Assertion {
                line: line.number(),
                check: assertion(case, line)?,
            }),
        }
    }
    Ok(())
}

/// A run binding that every schedule has.
fn known(case: &Case, line: Line<'_>, binding: &str) -> Result<String, String> {
    if case.schedules.iter().all(|schedule| {
        schedule
            .actions
            .iter()
            .any(|action| action.binding() == Some(binding))
    }) {
        Ok(binding.to_owned())
    } else {
        Err(line.err("expected a result binding present in every schedule"))
    }
}

/// `check function(sim.stdout(), sim.output(binding), ...)`
fn property(case: &Case, line: Line<'_>) -> Result<Property, String> {
    let mut arguments = Vec::new();
    let mut at = 3;
    while line.word(at) != ")" {
        if !arguments.is_empty() {
            if line.word(at) != "," {
                return Err(line.err("expected ',' or ')' in check"));
            }
            at += 1;
        }
        let inspector = line.tail(at);
        if inspector.word(0) == "sim" && inspector.word(2) == "output" {
            if inspector.word(3) != "(" || inspector.word(5) != ")" {
                return Err(line.err("expected sim.output(binding)"));
            }
            let binding = known(case, line, inspector.name(4)?)?;
            arguments.push(Argument::Output(binding));
            at += 6;
            continue;
        }
        if inspector.word(0) != "sim" {
            return Err(line.err("check arguments are sim inspectors, such as sim.stdout()"));
        }
        let (name, args, end) = inspector.call()?;
        arguments.push(match (name, args.as_slice()) {
            ("file", [Value::String(path)]) => Argument::File(path.clone()),
            ("stdout", []) => Argument::Stdout,
            ("stderr", []) => Argument::Stderr,
            ("now", []) => Argument::Now,
            _ => return Err(line.err("check accepts sim.output, file, stdout, stderr and now")),
        });
        at += end;
    }
    if line.tokens.len() != at + 1 {
        return Err(line.err("unexpected text after check"));
    }
    Ok(Property {
        line: line.number(),
        function: line.name(1)?.to_owned(),
        arguments,
    })
}

fn assertion(case: &Case, line: Line<'_>) -> Result<Check, String> {
    let known = |binding: &str| known(case, line, binding);
    if line.word(1) == "is" && line.tokens.len() == 3 {
        if line.word(2) == "Crashed" {
            return Ok(Check::Crashed(known(line.name(0)?)?));
        }
        let expected = match line.word(2) {
            "Ok" => Ok(()),
            "Err" => Err(None),
            _ => return Err(line.err("expected Ok or Err")),
        };
        return Ok(Check::Result {
            binding: known(line.name(0)?)?,
            expected,
        });
    }
    if line.word(1) == "="
        && line.word(2) == "Err"
        && line.word(3) == "("
        && line.word(5) == ")"
        && line.tokens.len() == 6
    {
        return Ok(Check::Result {
            binding: known(line.name(0)?)?,
            expected: Err(Some(line.name(4)?.into())),
        });
    }
    if line.word(0) == "sim" && line.word(1) == "." && line.word(2) == "output" {
        if line.word(3) != "("
            || line.word(5) != ")"
            || line.word(6) != "="
            || line.tokens.len() != 8
        {
            return Err(line.err("expected sim.output(binding) = \"rendered output\""));
        }
        return Ok(Check::Output {
            binding: known(line.name(4)?)?,
            expected: line.literal(7)?,
        });
    }
    Ok(Check::State(state_check(line, line)?))
}

fn state_check(expr: Line<'_>, line: Line<'_>) -> Result<StateCheck, String> {
    if expr.tokens.is_empty() {
        return Err(line.err("expected a virtual state assertion"));
    }
    let (name, args, end) = expr.call()?;
    if expr.word(end) != "=" {
        return Err(line.err("expected '=' in virtual state assertion"));
    }
    let expected = expr.tail(end + 1);
    match (name, args.as_slice(), expected.tokens.len()) {
        ("file", [Value::String(path)], 1) => Ok(StateCheck::File {
            path: path.clone(),
            expected: if expected.word(0) == "None" {
                None
            } else {
                Some(expected.literal(0)?)
            },
        }),
        ("durableFile", [Value::String(path)], 1) => Ok(StateCheck::DurableFile {
            path: path.clone(),
            expected: if expected.word(0) == "None" {
                None
            } else {
                Some(expected.literal(0)?)
            },
        }),
        ("stdout", [], 1) => Ok(StateCheck::Stdout(expected.literal(0)?)),
        ("stderr", [], 1) => Ok(StateCheck::Stderr(expected.literal(0)?)),
        ("acknowledged", [Value::String(label)], 1) => Ok(StateCheck::Acknowledgment {
            label: label.clone(),
            expected: expected.literal(0)?,
        }),
        ("task", [], 1) => expected
            .word(0)
            .parse()
            .map(StateCheck::Task)
            .map_err(|_| line.err("expected an unsigned task epoch")),
        ("now", [], 1) => expected
            .word(0)
            .parse()
            .map(StateCheck::Now)
            .map_err(|_| line.err("expected an unsigned monotonic tick")),
        ("wallNow", [], 1 | 2) => expected
            .tokens
            .iter()
            .map(|token| &expected.text[token.span.clone()])
            .collect::<String>()
            .parse()
            .map(StateCheck::WallNow)
            .map_err(|_| line.err("expected a signed wall timestamp")),
        _ => Err(line.err("unknown or malformed virtual state assertion")),
    }
}
