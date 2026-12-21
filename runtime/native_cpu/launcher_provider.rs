//! Standalone ordered invocation for the versioned effect shims: explicit
//! stream and file grants, scoped read handles and one-shot file streams.
use super::effects_wire::{CONTROL, Context, STEP, TEXT, TEXT_WORD};
use super::modules::{
    DirectoryProvider, EffectProvider, IoError, ProviderError, ReadOutput, ReadRequest, ScopedFile,
};
use super::{
    Failure, Options, Rejection, format_result,
    provider_wire::{self as wire, Diagnostic, Op, Provider, ResultLayout, Site, Template},
    stdio::{self, WriteError},
};
use std::{
    collections::BTreeSet,
    ffi::{CStr, OsStr, c_int, c_void},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    slice,
};

type Rejected = Rejection<'static>;

unsafe extern "C" {
    fn signal(signal: c_int, handler: usize) -> usize;
}

/// Authority named on the command line. Nothing is bound by default.
#[derive(Default)]
pub(super) struct Grants<'a> {
    pub(super) streams: u8,
    root: Option<&'a OsStr>,
    reads: BTreeSet<&'a OsStr>,
}

impl<'a> Grants<'a> {
    /// Remove the file flags, whose operands need not be Unicode.
    pub(super) fn split(args: &[&'a CStr]) -> (Vec<&'a CStr>, Vec<&'a CStr>) {
        args.iter().partition(|arg| {
            let arg = arg.to_bytes();
            arg.starts_with(b"--fs-root=") || arg.starts_with(b"--read=")
        })
    }

    /// The rules and messages of `tessera run`.
    pub(super) fn bind_files(&mut self, flags: &[&'a CStr]) -> Result<(), Failure<'static>> {
        for flag in flags {
            let flag = flag.to_bytes();
            if let Some(root) = flag.strip_prefix(b"--fs-root=") {
                if root.is_empty() {
                    return Err(Failure::diagnostic(
                        "--fs-root=DIR requires a directory path",
                    ));
                }
                if self.root.replace(OsStr::from_bytes(root)).is_some() {
                    return Err(Failure::diagnostic("duplicate flag --fs-root"));
                }
            } else if let Some(name) = flag.strip_prefix(b"--read=") {
                let name = OsStr::from_bytes(name);
                if name.is_empty() {
                    return Err(Failure::diagnostic(
                        "--read=NAME requires an exact file name",
                    ));
                }
                if !self.reads.insert(name) {
                    return Err(Failure::diagnostic(format!(
                        "duplicate read grant {name:?}"
                    )));
                }
            }
        }
        if self.root.is_none() && !self.reads.is_empty() {
            return Err(Failure::diagnostic("--read=NAME requires --fs-root=DIR"));
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Report {
    message: String,
    json: String,
    cleanup: Vec<Report>,
}

impl Report {
    fn new((message, json): (impl Into<String>, impl Into<String>)) -> Self {
        Self {
            message: message.into(),
            json: json.into(),
            cleanup: Vec::new(),
        }
    }

    fn io(template: &Template<'_>, error: IoError) -> Self {
        Self::new(template.render(error))
    }

    fn check(diagnostic: Diagnostic<'_>) -> Self {
        Self::new(diagnostic)
    }

    fn protocol() -> Self {
        let failure = protocol();
        Self::new((failure.message.clone(), failure.json()))
    }

    /// Secondary failures follow the production text and JSON layout.
    fn render(self) -> Rejected {
        let Self {
            mut message,
            json,
            cleanup,
        } = self;
        if cleanup.is_empty() {
            return Rejection::Formatted { message, json };
        }
        let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_str(&json) else {
            return protocol().into();
        };
        let mut secondary = Vec::with_capacity(cleanup.len());
        for failure in cleanup {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&failure.json) else {
                return protocol().into();
            };
            let operation = value["operation"].as_str().unwrap_or_default();
            message.push_str(&format!("\n  cleanup ({operation}): {}", failure.message));
            secondary.push(value);
        }
        fields.insert("cleanup".into(), secondary.into());
        Rejection::Formatted {
            message,
            json: serde_json::Value::Object(fields).to_string(),
        }
    }
}

#[derive(Clone)]
struct IoFailure {
    error: IoError,
    report: Report,
    /// Scoped failures already report their full diagnostic at a bare entry.
    at_entry: bool,
}

impl IoFailure {
    fn located(template: &Template<'_>, error: IoError) -> Self {
        Self {
            error,
            report: Report::io(template, error),
            at_entry: true,
        }
    }
}

enum Exit {
    Modeled(IoFailure),
    Abort(Report),
}

impl From<IoFailure> for Exit {
    fn from(failure: IoFailure) -> Self {
        Self::Modeled(failure)
    }
}

/// Bound providers and the operator's exact grants. Every dispatch checks
/// the grants before a provider sees the request.
struct Host {
    streams: u8,
    root: Option<DirectoryProvider>,
    reads: BTreeSet<Box<OsStr>>,
}

impl Host {
    fn directory(
        &mut self,
        packages: &[Vec<&[u8]>],
        path: &str,
    ) -> Result<&mut DirectoryProvider, IoError> {
        let granted = self.reads.contains(OsStr::new(path))
            && packages.iter().all(|keys| keys.contains(&path.as_bytes()));
        if !granted {
            return Err(IoError::Denied);
        }
        self.root.as_mut().ok_or(IoError::Unavailable)
    }

    fn open(
        &mut self,
        packages: &[Vec<&[u8]>],
        path: &str,
    ) -> Result<Box<dyn ScopedFile>, IoError> {
        self.directory(packages, path)?
            .open_read(OsStr::new(path))
            .map_err(modeled)
    }

    fn read_bytes(
        &mut self,
        packages: &[Vec<&[u8]>],
        path: &str,
        limit: i64,
    ) -> Result<Vec<u8>, IoError> {
        let directory = self.directory(packages, path)?;
        let limit = usize::try_from(limit).map_err(|_| IoError::InvalidLimit)?;
        match directory
            .read_bounded(OsStr::new(path), ReadRequest::Bytes(limit))
            .map_err(modeled)?
        {
            ReadOutput::Bytes(bytes) => Ok(bytes),
            ReadOutput::Text(_) => unreachable!("byte read"),
        }
    }

    fn print(&mut self, allowed: u8, channel: u8, text: &str) -> Result<(), IoError> {
        if self.streams & allowed & channel == 0 {
            return Err(IoError::Denied);
        }
        if channel == wire::STDOUT {
            stdio::write_line(&mut io::stdout().lock(), text)
        } else {
            stdio::write_line(&mut io::stderr().lock(), text)
        }
        .map_err(|error| match error {
            WriteError::BrokenPipe => IoError::BrokenPipe,
            WriteError::Unavailable => IoError::Unavailable,
        })
    }
}

fn modeled(ProviderError::Modeled(error): ProviderError) -> IoError {
    error
}

struct Scope {
    site: usize,
    file: Box<dyn ScopedFile>,
}

struct Stream {
    path: Box<str>,
    count: u64,
    site: usize,
}

/// Values behind an SSA handle. A stream's move cell empties once.
enum Value {
    Freed,
    Bytes(Vec<u8>),
    Chunks(Vec<Vec<u8>>),
    Stream(Option<Stream>),
}

pub(super) struct Invocation {
    metadata: Provider<'static>,
    host: Host,
    scopes: Vec<Scope>,
    errors: Vec<IoFailure>,
    values: Vec<Value>,
    /// Unfreed handles, each with the last step that can use it.
    live: Vec<(usize, usize)>,
    failure: Option<(usize, Report)>,
}

impl Invocation {
    pub(super) fn prepare(
        bytes: &'static [u8],
        word: super::Kind,
        slots: usize,
        sites: usize,
        options: &Options<'_>,
    ) -> Result<Self, Rejected> {
        if options.limited() || options.dims.is_some() || options.snapshot.is_some() {
            return Err(Failure::unsupported(
                "run",
                "native-ssa",
                "standalone effects do not support execution limits, dimensions or snapshots",
            )
            .into());
        }
        let metadata = Provider::decode(bytes, word, slots, sites).ok_or_else(protocol)?;
        let grants = &options.grants;
        let root = grants
            .root
            .map(|root| {
                DirectoryProvider::open_root(Path::new(root))
                    .map_err(|error| Failure::diagnostic(format!("--fs-root={root:?}: {error}")))
            })
            .transpose()?;
        let bound = grants.streams | if root.is_some() { wire::FILES } else { 0 };
        let (message, json) = metadata.preflight[usize::from(bound)];
        if !json.is_empty() {
            return Err(Rejection::Static { message, json });
        }
        // Our C entry bypasses Rust's process initialization. Match the
        // production Rust launcher: a closed pipe reports a checked error.
        const SIGPIPE: c_int = 13; // Linux x86-64
        const SIG_IGN: usize = 1;
        const SIG_ERR: usize = usize::MAX;
        if unsafe { signal(SIGPIPE, SIG_IGN) } == SIG_ERR {
            return Err(Failure::internal("could not configure ordered stdio").into());
        }
        Ok(Self {
            metadata,
            host: Host {
                streams: grants.streams,
                root,
                reads: grants.reads.iter().map(|&key| key.into()).collect(),
            },
            scopes: Vec::new(),
            errors: Vec::new(),
            values: Vec::new(),
            live: Vec::new(),
            failure: None,
        })
    }

    pub(super) fn prepare_call(&mut self, args: &mut Vec<u64>) -> Context {
        args.push(0); // Filled once the context is in its final stack location.
        for text in &self.metadata.literals {
            args.extend([text.as_ptr() as u64, text.len() as u64]);
        }
        Context {
            state: (self as *mut Self).cast(),
            dispatch,
        }
    }

    pub(super) fn result_buffer(&self) -> Result<Vec<u64>, Failure<'static>> {
        let size = self.metadata.result.words().max(1);
        let mut result = Vec::new();
        result
            .try_reserve_exact(size)
            .map_err(|_| Failure::internal("host allocator refused native provider results"))?;
        result.resize(size, 0);
        Ok(result)
    }

    pub(super) fn finish(
        mut self,
        result: &[u64],
        status: u32,
        failure: [u64; 4],
        metadata: &super::Metadata<'static>,
    ) -> Result<String, Rejected> {
        match status {
            0 if self.failure.is_none() && self.scopes.is_empty() => {}
            1 => {
                let site = failure[0] as usize;
                let primary = match self.failure.take() {
                    _ if failure[1..] != [0; 3] => Report::protocol(),
                    Some((expected, report)) if expected == site => report,
                    Some(_) => Report::protocol(),
                    None => metadata
                        .site(site)
                        .map_or_else(Report::protocol, Report::check),
                };
                return Err(self.unwind(primary).render());
            }
            _ => return Err(self.unwind(Report::protocol()).render()),
        }

        let (value, returns_result) = match &self.metadata.result {
            ResultLayout::Scalar {
                value,
                returns_result,
            } => (*value, *returns_result),
            ResultLayout::Fields(fields) => {
                let mut words = result.iter().copied();
                let mut parts = Vec::with_capacity(fields.len());
                for field in fields {
                    let word = match field.value.words() {
                        0 => 0,
                        _ => words.next().ok_or_else(protocol)?,
                    };
                    let value = self.format(field.value, word).ok_or_else(protocol)?;
                    parts.push(format!("{}: {value}", field.name));
                }
                return Ok(format!("⟨{}⟩\n", parts.join(", ")));
            }
        };
        if !returns_result {
            let value = self.format(value, result[0]).ok_or_else(protocol)?;
            return Ok(format!("⟨result: {value}⟩\n"));
        }
        match result[0] {
            0 => {
                let word = if value.words() == 0 { 0 } else { result[1] };
                let value = self.format(value, word).ok_or_else(protocol)?;
                Ok(format!("⟨result: Ok({value})⟩\n"))
            }
            1 => {
                let index = handle(result[1 + value.words()], self.errors.len());
                let failure = self.errors.swap_remove(index.ok_or_else(protocol)?);
                let report = if failure.at_entry {
                    failure.report
                } else {
                    let entry = self.metadata.entry_error.as_ref().ok_or_else(protocol)?;
                    Report::io(entry, failure.error)
                };
                Err(report.render())
            }
            _ => Err(protocol().into()),
        }
    }

    fn format(&self, value: wire::Value, word: u64) -> Option<String> {
        Some(match value {
            wire::Value::Unit => "()".into(),
            wire::Value::Word(kind) => return format_result(kind, word),
            wire::Value::Bytes => match &self.values[handle(word, self.values.len())?] {
                Value::Bytes(bytes) => format!("{bytes:?}"),
                _ => return None,
            },
            wire::Value::Chunks => match &self.values[handle(word, self.values.len())?] {
                Value::Chunks(chunks) => format!("{chunks:?}"),
                _ => return None,
            },
        })
    }

    /// A checked failure leaves its lexical scopes open. Release them inside
    /// out and keep the original failure primary.
    fn unwind(&mut self, mut primary: Report) -> Report {
        while let Some(live) = self.scopes.pop() {
            let site = self.metadata.sites[live.site]
                .as_ref()
                .expect("live scope has a typed site");
            primary =
                match finish_file(live.file, &site.io[1..], Err::<(), _>(Exit::Abort(primary))) {
                    Err(Exit::Abort(primary)) => primary,
                    _ => unreachable!("finalization preserves a checked failure"),
                };
        }
        primary
    }

    unsafe fn dispatch(&mut self, transport: u64, args: *const u64) -> [u64; 2] {
        let index = unsafe { args.read() } as usize;
        let args = unsafe { args.add(1) };
        if transport == CONTROL && unsafe { args.read() } == STEP {
            // The production process provider has no custom step hook.
            return if index < self.metadata.sites.len() {
                [0, 0]
            } else {
                [2, 0]
            };
        }
        match unsafe { self.call(index, transport, args) } {
            Ok(word) => [0, word],
            Err(Exit::Modeled(failure)) => {
                self.errors.push(failure);
                [1, self.errors.len() as u64]
            }
            Err(Exit::Abort(report)) => {
                let site = self.metadata.sites.get(index).and_then(Option::as_ref);
                self.failure = site.map(|site| (site.failure, report));
                [2, 0]
            }
        }
    }

    /// Each selector comes from one typed site in the verified module.
    unsafe fn call(&mut self, index: usize, transport: u64, args: *const u64) -> Result<u64, Exit> {
        let Self {
            metadata,
            host,
            scopes,
            errors,
            values,
            live,
            ..
        } = self;
        let packages = &metadata.packages;
        let site = |index: usize| metadata.sites.get(index)?.as_ref();
        let current = site(index).ok_or_else(invalid)?;
        if current.op.makes_value() {
            // Steps run in index order apart from a scope's own open, which
            // makes no value. Anything last used earlier is unreachable.
            live.retain(|&(id, last_use)| {
                let keep = last_use >= index;
                if !keep {
                    values[id] = Value::Freed;
                }
                keep
            });
        }
        let mut remember = |values: &mut Vec<Value>, value| {
            live.push((values.len(), current.last_use));
            values.push(value);
            Ok(values.len() as u64)
        };
        let in_scope = !scopes.is_empty();
        let host_error = |error| {
            Exit::Modeled(IoFailure {
                at_entry: in_scope,
                ..IoFailure::located(&current.io[0], error)
            })
        };
        let host_abort = |error| Exit::Abort(Report::io(&current.io[0], error));
        match (current.op, transport) {
            (op @ (Op::PrintOrFail | Op::Print | Op::PrintError), TEXT) => {
                let text = unsafe { read_text(args) }.ok_or_else(invalid)?;
                host.print(metadata.allowed, op.binding(), text)
                    .map_err(|error| match op {
                        Op::PrintOrFail => host_abort(error),
                        _ => host_error(error),
                    })?;
                Ok(0)
            }
            (op @ (Op::ReadBytes | Op::TryReadBytes), TEXT_WORD) => {
                let path = unsafe { read_text(args) }.ok_or_else(invalid)?;
                let limit = unsafe { args.add(2).read() } as i64;
                let bytes = host
                    .read_bytes(packages, path, limit)
                    .map_err(|error| match op {
                        Op::ReadBytes => host_abort(error),
                        _ => host_error(error),
                    })?;
                remember(values, Value::Bytes(bytes))
            }
            (Op::WithFile, TEXT) => {
                let path = unsafe { read_text(args) }.ok_or_else(invalid)?;
                if scopes.iter().any(|live| live.site == index) {
                    return Err(invalid());
                }
                let file = host
                    .open(packages, path)
                    .map_err(|error| IoFailure::located(&current.io[0], error))?;
                scopes.push(Scope { site: index, file });
                Ok(0)
            }
            (Op::WithFile, CONTROL) => {
                let [phase, tag, error] = unsafe { args.cast::<[u64; 3]>().read() };
                if phase != 1 || scopes.last().map(|live| live.site) != Some(index) {
                    return Err(invalid());
                }
                let outcome = match tag {
                    0 => Ok(0),
                    1 => {
                        // The callback's error moves into the scope's result.
                        let error = handle(error, errors.len()).ok_or_else(invalid)?;
                        Err(Exit::Modeled(errors[error].clone()))
                    }
                    _ => return Err(invalid()),
                };
                let live = scopes.pop().expect("checked file scope");
                finish_file(live.file, &current.io[1..], outcome)
            }
            (Op::ReadUpTo, CONTROL) => {
                let [phase, count, _] = unsafe { args.cast::<[u64; 3]>().read() };
                if phase != 0 {
                    return Err(invalid());
                }
                let count = u64::try_from(count as i64).map_err(|_| check(current, 0))?;
                let live = scopes
                    .iter_mut()
                    .rev()
                    .find(|live| site(live.site).is_some_and(|open| open.scope == current.scope))
                    .ok_or_else(invalid)?;
                let bytes = live
                    .file
                    .read_up_to(count)
                    .map_err(|error| IoFailure::located(&current.io[0], modeled(error)))?;
                remember(values, Value::Bytes(bytes))
            }
            (Op::Length, CONTROL) => {
                let id = unsafe { args.add(1).read() };
                let id = handle(id, values.len()).ok_or_else(invalid)?;
                match &values[id] {
                    Value::Bytes(bytes) => Ok(bytes.len() as u64),
                    Value::Chunks(chunks) => Ok(chunks.len() as u64),
                    Value::Stream(_) | Value::Freed => Err(invalid()),
                }
            }
            (Op::StreamFile, TEXT_WORD) => {
                let path = unsafe { read_text(args) }.ok_or_else(invalid)?;
                let count = unsafe { args.add(2).read() } as i64;
                let count = u64::try_from(count)
                    .ok()
                    .filter(|&count| count > 0)
                    .ok_or_else(|| check(current, 0))?;
                let stream = Stream {
                    path: path.into(),
                    count,
                    site: index,
                };
                remember(values, Value::Stream(Some(stream)))
            }
            (op @ (Op::TakeUpTo | Op::CancelStream), CONTROL) => {
                let [_, id, bound] = unsafe { args.cast::<[u64; 3]>().read() };
                let id = handle(id, values.len()).ok_or_else(invalid)?;
                let Value::Stream(cell) = &mut values[id] else {
                    return Err(invalid());
                };
                if op == Op::CancelStream {
                    cell.take().ok_or_else(|| check(current, 0))?;
                    return Ok(0);
                }
                let bound = usize::try_from(bound as i64).map_err(|_| check(current, 0))?;
                let stream = cell.take().ok_or_else(|| check(current, 1))?;
                let source = site(stream.site).ok_or_else(invalid)?;
                let chunks = take(host, packages, source, &stream, bound)?;
                remember(values, Value::Chunks(chunks))
            }
            _ => Err(invalid()),
        }
    }
}

/// Pull at most `bound` chunks. The file opens on the first pull and is
/// finalized before this returns, whether or not a pull failed.
fn take(
    host: &mut Host,
    packages: &[Vec<&[u8]>],
    site: &Site<'_>,
    stream: &Stream,
    bound: usize,
) -> Result<Vec<Vec<u8>>, Exit> {
    let [acquire, read, cleanup @ ..] = site.io.as_slice() else {
        return Err(invalid());
    };
    if bound == 0 {
        return Ok(Vec::new());
    }
    let mut file = host
        .open(packages, &stream.path)
        .map_err(|error| IoFailure::located(acquire, error))?;
    let mut chunks = Vec::new();
    let mut outcome = Ok(());
    while chunks.len() < bound {
        match file.read_up_to(stream.count) {
            Ok(chunk) if chunk.is_empty() => break,
            Ok(chunk) => chunks.push(chunk),
            Err(error) => {
                outcome = Err(IoFailure::located(read, modeled(error)).into());
                break;
            }
        }
    }
    finish_file(file, cleanup, outcome).map(|()| chunks)
}

/// Join, then release exactly once. A cleanup error becomes the result only
/// if nothing failed before it.
fn finish_file<T>(
    mut file: Box<dyn ScopedFile>,
    cleanup: &[Template<'_>],
    mut outcome: Result<T, Exit>,
) -> Result<T, Exit> {
    let results = [file.join_pending(), file.release()];
    for (template, result) in cleanup.iter().zip(results) {
        let Err(error) = result else { continue };
        let error = modeled(error);
        match &mut outcome {
            Ok(_) => outcome = Err(IoFailure::located(template, error).into()),
            Err(Exit::Modeled(primary)) => {
                primary.report.cleanup.push(Report::io(template, error));
                primary.at_entry = true;
            }
            Err(Exit::Abort(primary)) => primary.cleanup.push(Report::io(template, error)),
        }
    }
    outcome
}

/// Handles start at one, so inert aggregate padding never names a value.
fn handle(word: u64, len: usize) -> Option<usize> {
    let index = usize::try_from(word).ok()?.checked_sub(1)?;
    (index < len).then_some(index)
}

fn check(site: &Site<'_>, index: usize) -> Exit {
    Exit::Abort(Report::check(site.checks[index]))
}

fn invalid() -> Exit {
    Exit::Abort(Report::protocol())
}

unsafe fn read_text<'a>(words: *const u64) -> Option<&'a str> {
    let [address, len] = unsafe { words.cast::<[u64; 2]>().read() };
    if len == 0 {
        return Some("");
    }
    if address == 0 || len > isize::MAX as u64 || address.checked_add(len).is_none() {
        return None;
    }
    // Verified storage loans are live across this synchronous call.
    let bytes = unsafe { slice::from_raw_parts(address as *const u8, len as usize) };
    std::str::from_utf8(bytes).ok()
}

unsafe extern "C" fn dispatch(state: *mut c_void, transport: u64, args: *const u64, out: *mut u64) {
    let invocation = unsafe { &mut *state.cast::<Invocation>() };
    let result = unsafe { invocation.dispatch(transport, args) };
    unsafe { out.cast::<[u64; 2]>().write(result) };
}

fn protocol() -> Failure<'static> {
    Failure::internal("invalid standalone provider invocation")
}
