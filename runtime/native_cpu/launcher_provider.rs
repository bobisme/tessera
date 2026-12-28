//! Standalone ordered invocation for the versioned effect shims: explicit
//! stream, argument, clock and file grants, scoped reads, one-shot file
//! streams and atomic replacement.
//! Every provider call of the entry and of its tasks passes `Invocation::call`,
//! which checks the task's stack and rights before the grants.
use super::bytes_v1;
use super::effects_wire::{
    ADDED, ARGUMENTS, BYTES, CHUNKS, CONTROL, COUNTED, COUNTS, Context, DECODE, ERROR_TEXT, GIVE,
    HTTP_GET, HTTP_RECEIVE, OUTCOME, OWN_TEXT, RIGHTS, SHOW, STEP, TAKE, TEXT, TEXT_BYTES,
    TEXT_WORD, TOO_MANY_KEYS, WORD_TOO_LONG, returns_value,
};
use super::io_errors::{LIMIT, Words, full, place};
use super::modules::{
    DirectoryProvider, EffectProvider, IoError, ProviderError, ReadOutput, ReadRequest, ScopedFile,
};
use super::{
    Failure, Options, Rejection, flat,
    flat::Host,
    flat_wire::{self, FAILURE_WORDS, Kind},
    provider_wire::{self as wire, Diagnostic, EntryError, Keys, Op, Provider, Site},
    rows_v1::{self, Block, Cell},
    stdio::{self, WriteError},
    words::{Counts, Start},
};
use std::cmp::Ordering;
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    ffi::{CStr, OsStr, OsString, c_int, c_void},
    fmt::Write as _,
    io,
    mem::ManuallyDrop,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    rc::Rc,
    slice,
    time::Duration,
};

#[path = "environment_v1.rs"]
mod environment;
#[path = "file_writes_v1.rs"]
mod file_writes;
#[path = "../../src/modules/monotonic_clock.rs"]
mod monotonic_clock;
#[path = "paths_v1.rs"]
mod paths;
#[path = "system_seed_v1.rs"]
mod system_seed;
#[path = "task_stacks_v1.rs"]
mod tasks;
#[path = "../../src/modules/wall_clock.rs"]
mod wall_clock;
use super::network::{Sockets, Waiting};
use monotonic_clock::MonotonicClock;
pub(crate) use tasks::Path as TaskPath;
use tasks::{Floor, Runtime, Stop, Tasks, Ticket};
pub(super) use tasks::{brackets, handler_stack, off_task};

type Rejected = Rejection<'static>;

unsafe extern "C" {
    fn signal(signal: c_int, handler: usize) -> usize;
}

/// The task that uses a socket.
#[cfg_attr(not(feature = "ordered-network"), allow(dead_code))]
pub(super) struct Caller<'a> {
    pub(super) path: &'a TaskPath,
    /// The scope that the socket closes with.
    pub(super) scope: Option<u64>,
    /// The earliest deadline around the task.
    pub(super) deadline: Option<i64>,
    pub(super) clock: &'a mut MonotonicClock,
    /// Whether the task has the right to a capability.
    pub(super) allows: &'a dyn Fn(&str) -> bool,
    /// Whether the last attempt at the operation had to wait.
    pub(super) again: bool,
}

/// Why an attempt at a socket operation has no result.
#[cfg_attr(not(feature = "ordered-network"), allow(dead_code))]
pub(super) enum Refused {
    Io(IoError),
    Wait(Waiting),
    Clock(monotonic_clock::Fault),
    Invalid,
}

impl From<IoError> for Refused {
    fn from(error: IoError) -> Self {
        Self::Io(error)
    }
}

/// Authority named on the command line. Nothing is bound by default.
#[derive(Default)]
pub(super) struct Grants<'a> {
    /// What one flag grants: the streams and the clocks.
    pub(super) flags: u16,
    root: Option<&'a OsStr>,
    reads: BTreeSet<&'a OsStr>,
    writes: BTreeSet<&'a OsStr>,
    /// The words after `--`, once `--args` grants them.
    pub(super) args: Option<Vec<&'a OsStr>>,
    /// The names of `--env=NAME`, as `=A=B=`.
    pub(super) env: String,
    /// The flags that name sockets, as they are.
    network: Vec<&'a [u8]>,
}

impl<'a> Grants<'a> {
    /// Separate the launcher's flags from the program's words.
    pub(super) fn words<'b>(args: &'b [&'a CStr]) -> (&'b [&'a CStr], Vec<&'a OsStr>) {
        let end = args.iter().position(|arg| arg.to_bytes() == b"--");
        let (flags, words) = args.split_at(end.unwrap_or(args.len()));
        let words = words.iter().skip(1);
        let words = words.map(|word| OsStr::from_bytes(word.to_bytes()));
        (flags, words.collect())
    }

    /// Remove the flags for files and sockets. A file name need not be Unicode.
    pub(super) fn split(args: &[&'a CStr]) -> (Vec<&'a CStr>, Vec<&'a CStr>) {
        args.iter().partition(|arg| {
            let arg = arg.to_bytes();
            [&b"--fs-root="[..], b"--read=", b"--write="]
                .iter()
                .any(|flag| arg.starts_with(flag))
                || Sockets::takes(arg)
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
            } else if let Some(name) = flag.strip_prefix(b"--write=") {
                let name = OsStr::from_bytes(name);
                if name.is_empty() {
                    return Err(Failure::diagnostic(
                        "--write=NAME requires an exact file name",
                    ));
                }
                if !self.writes.insert(name) {
                    return Err(Failure::diagnostic(format!(
                        "duplicate write grant {name:?}"
                    )));
                }
            } else {
                self.network.push(flag);
            }
        }
        if self.root.is_none() {
            if !self.reads.is_empty() {
                return Err(Failure::diagnostic("--read=NAME requires --fs-root=DIR"));
            }
            if !self.writes.is_empty() {
                return Err(Failure::diagnostic("--write=NAME requires --fs-root=DIR"));
            }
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

    fn io(sites: &Sites, at: Place, error: IoError) -> Self {
        let site = sites.get(at.site).and_then(Option::as_ref);
        site.and_then(|site| site.io.get(at.phase))
            .map_or_else(Self::protocol, |template| Self::new(template.render(error)))
    }

    fn check(diagnostic: Diagnostic<'_>) -> Self {
        Self::new(diagnostic)
    }

    fn fixed(rejection: Rejected) -> Self {
        match rejection {
            Rejection::Static { message, json } => Self::new((message, json)),
            Rejection::Formatted { message, json } => Self::new((message, json)),
            Rejection::Runtime(failure) => {
                let json = failure.json();
                Self::new((failure.message, json))
            }
        }
    }

    /// Change the fields of the structured form.
    fn edit(&mut self, change: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) {
        let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_str(&self.json) else {
            *self = Self::protocol();
            return;
        };
        change(&mut fields);
        self.json = serde_json::Value::Object(fields).to_string();
    }

    /// Where the lines of places begin that `Linked::execution_failure` writes behind
    /// the message of a failure at the call of an array function, or its end. Another
    /// failure can have such a line in its text, but only before them.
    #[inline(never)]
    fn places(&self) -> usize {
        // Not `str::find`, whose code is ten times as large.
        let last = |text: &str, part: &[u8]| {
            let mut windows = text.as_bytes().windows(part.len());
            windows.rposition(|window| window == part)
        };
        last(&self.json, b"\"array_call_")
            .and_then(|_| last(&self.message, b"\n  declaration: "))
            .unwrap_or(self.message.len())
    }

    /// Only the outermost failure shows its places.
    fn drop_places(&mut self) {
        self.message.truncate(self.places());
        self.annotate("");
    }

    /// Add this to the message, before the places.
    #[inline(never)]
    fn annotate(&mut self, text: &str) {
        self.message.insert_str(self.places(), text);
        let message = self.message.clone();
        self.edit(|fields| {
            fields.insert("message".into(), message.into());
        });
    }

    /// Name the capability in a check that has a place for it.
    fn fill(&mut self, name: &str) {
        self.message = self.message.replace(wire::NAME, name);
        let message = self.message.clone();
        self.edit(|fields| {
            fields.insert("message".into(), message.into());
        });
    }

    /// Add a failure of another task of the same scope.
    fn secondary(&mut self, path: &str, mut failure: Self) {
        failure.drop_places();
        let mut other = None;
        let mut copy = failure.clone();
        copy.edit(|fields| other = Some(std::mem::take(fields)));
        let mut other = other.unwrap_or_default();
        let class = other.get("class").and_then(|class| class.as_str());
        let class = class.unwrap_or_default().to_owned();
        self.annotate(&format!(
            "\nsecondary task failure at {path} ({class}): {}",
            failure.message
        ));
        let has_places = self.places() < self.message.len();
        let mut places = String::new();
        self.edit(|fields| {
            let mut related = match fields.remove("related") {
                Some(serde_json::Value::Array(related)) => related,
                _ => Vec::new(),
            };
            let known = related.len();
            related.extend(
                ["declaration", "call"]
                    .iter()
                    .filter_map(|key| other.remove(*key)),
            );
            if let Some(serde_json::Value::Array(more)) = other.remove("related") {
                related.extend(more);
            }
            if has_places {
                places.extend(related[known..].iter().filter_map(related_place));
            }
            if !related.is_empty() {
                fields.insert("related".into(), related.into());
            }
        });
        self.message.push_str(&places);
        self.annotate("");
        self.cleanup.push(failure);
    }

    fn protocol() -> Self {
        let failure = protocol();
        Self::new((failure.message.clone(), failure.json()))
    }

    fn render(self) -> Rejected {
        if self.cleanup.is_empty() {
            let Self { message, json, .. } = self;
            return Rejection::Formatted { message, json };
        }
        self.layout().map_or_else(
            || protocol().into(),
            |(message, json)| Rejection::Formatted {
                message,
                json: json.to_string(),
            },
        )
    }

    /// Text and JSON with the secondary failures of every level, laid out as
    /// `ExecutionFailure` does.
    fn layout(self) -> Option<(String, serde_json::Value)> {
        let mut message = self.message;
        let mut json: serde_json::Value = serde_json::from_str(&self.json).ok()?;
        let mut secondary = Vec::with_capacity(self.cleanup.len());
        for mut failure in self.cleanup {
            failure.drop_places();
            let (text, value) = failure.layout()?;
            let name = value["operation"].as_str().or(value["class"].as_str())?;
            message.push_str(&format!("\n  cleanup ({name}): {text}"));
            secondary.push(value);
        }
        if !secondary.is_empty() {
            let fields = json.as_object_mut()?;
            fields.insert("cleanup".into(), secondary.into());
        }
        Some((message, json))
    }
}

/// The line for a place of another failure.
#[inline(never)]
fn related_place(place: &serde_json::Value) -> Option<String> {
    let number = |key| place.get(key).and_then(|number| number.as_u64());
    let file = place.get("file")?.as_str()?;
    let (line, start, end) = (number("line")?, number("start")?, number("end")?);
    Some(format!("\n  related: {file}:{line} bytes {start}..{end}"))
}

type Sites = [Option<Site<'static>>];

/// One I/O phase of a typed step.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    site: usize,
    phase: usize,
}

/// A modeled failure as its error and the phases that reported it. A program
/// reaches few distinct ones, so a loop that fails often interns no more.
#[derive(Clone, PartialEq, Eq, Hash)]
struct IoFailure {
    error: IoError,
    at: Place,
    cleanup: Vec<(Place, IoError)>,
    /// Scoped failures already report their full diagnostic at a bare entry.
    at_entry: bool,
}

impl IoFailure {
    fn at(site: usize, phase: usize, error: IoError) -> Self {
        Self {
            error,
            at: Place { site, phase },
            cleanup: Vec::new(),
            at_entry: true,
        }
    }

    fn report(&self, sites: &Sites) -> Report {
        let mut report = Report::io(sites, self.at, self.error);
        let cleanup = self.cleanup.iter();
        report.cleanup = cleanup
            .map(|&(at, error)| Report::io(sites, at, error))
            .collect();
        report
    }
}

/// Every failure that the program has made, until the invocation ends.
struct Errors {
    list: Vec<Rc<IoFailure>>,
    known: HashMap<Rc<IoFailure>, u64>,
    words: Words<IoError>,
}

impl Errors {
    fn new() -> Self {
        Self {
            list: Vec::new(),
            known: HashMap::new(),
            words: Words::new(LIMIT),
        }
    }

    /// The word of a failure, or the report of one too many.
    fn word(&mut self, failure: IoFailure, sites: &Sites) -> Result<u64, Report> {
        if let Some(&word) = self.known.get(&failure) {
            return Ok(word);
        }
        let Some(word) = self.words.add(failure.error) else {
            let mut report = Report::io(sites, failure.at, failure.error);
            report.message = full(LIMIT);
            let message = report.message.clone();
            report.edit(|fields| {
                fields.insert("class".into(), "resource_limit".into());
                fields.insert("message".into(), message.into());
            });
            return Err(report);
        };
        let failure = Rc::new(failure);
        self.list.push(failure.clone());
        self.known.insert(failure, word);
        Ok(word)
    }

    fn get(&self, word: u64) -> Option<&IoFailure> {
        self.list.get(place(word)?).map(Rc::as_ref)
    }
}

enum Exit {
    Modeled(IoFailure),
    Abort(Report),
    /// Attempt the same operation again after this wait.
    Wait(Waiting),
}

impl From<IoFailure> for Exit {
    fn from(failure: IoFailure) -> Self {
        Self::Modeled(failure)
    }
}

/// Bound providers and the operator's exact grants. Every dispatch checks
/// the grants before a provider sees the request.
struct Bindings {
    flags: u16,
    root: Option<DirectoryProvider>,
    reads: BTreeSet<Box<OsStr>>,
    writes: BTreeSet<Box<OsStr>>,
    args: Option<Vec<Box<OsStr>>>,
    env: String,
    clock: MonotonicClock,
}

#[derive(Clone, Copy)]
enum Access {
    Read,
    Write,
}

impl Bindings {
    fn directory(
        &mut self,
        packages: &[Keys<'_>],
        path: &OsStr,
        access: Access,
    ) -> Result<&mut DirectoryProvider, IoError> {
        let operator = match access {
            Access::Read => &self.reads,
            Access::Write => &self.writes,
        };
        let granted = operator.contains(path)
            && packages.iter().all(|package| {
                let keys = match access {
                    Access::Read => &package.reads,
                    Access::Write => &package.writes,
                };
                keys.contains(&path.as_bytes())
            });
        if !granted {
            return Err(IoError::Denied);
        }
        self.root.as_mut().ok_or(IoError::Unavailable)
    }

    fn open(
        &mut self,
        packages: &[Keys<'_>],
        path: &OsStr,
    ) -> Result<Box<dyn ScopedFile>, IoError> {
        self.directory(packages, path, Access::Read)?
            .open_read(path)
            .map_err(modeled)
    }

    /// The whole file. Text is checked while it is read, in the storage that
    /// is returned.
    fn read(
        &mut self,
        packages: &[Keys<'_>],
        path: &OsStr,
        limit: i64,
        request: fn(usize) -> ReadRequest,
    ) -> Result<Vec<u8>, IoError> {
        let directory = self.directory(packages, path, Access::Read)?;
        let limit = usize::try_from(limit).map_err(|_| IoError::InvalidLimit)?;
        let output = directory.read_bounded(path, request(limit));
        Ok(match output.map_err(modeled)? {
            ReadOutput::Bytes(bytes) => bytes,
            ReadOutput::Text(text) => text.into_bytes(),
        })
    }

    /// Replace a whole file. The provider checks the name before it touches
    /// the file system, and the next call finds either the old or the new file.
    fn replace(
        &mut self,
        packages: &[Keys<'_>],
        path: &OsStr,
        bytes: &[u8],
    ) -> Result<(), IoError> {
        self.directory(packages, path, Access::Write)?
            .replace_on_demand(path, bytes)
            .map_err(modeled)
    }

    /// The program's words in their text form, as one owner of rows.
    fn arguments(&self, allowed: u16) -> Result<[u64; 2], IoError> {
        let words = self
            .args
            .as_deref()
            .filter(|_| allowed & wire::ARGS != 0)
            .ok_or(IoError::Denied)?;
        let words: Vec<_> = words.iter().map(|word| text_form(word)).collect();
        let rows = words.iter().map(|word| [Cell::Text(word), Cell::Word(0)]);
        let block = Block::collect(rows_v1::STRING, words.len(), rows).unwrap_or_else(|| {
            // The interpreter's copy of the arguments also ends the process.
            std::alloc::handle_alloc_error(std::alloc::Layout::new::<u64>())
        });
        Ok(ManuallyDrop::new(block).handle())
    }

    /// Check that the launch and every package grant what one flag names.
    fn granted(&self, allowed: u16, grant: u16) -> Result<(), IoError> {
        if self.flags & allowed & grant == 0 {
            return Err(IoError::Denied);
        }
        Ok(())
    }

    fn print(&mut self, allowed: u16, channel: u16, text: &str) -> Result<(), IoError> {
        self.granted(allowed, channel)?;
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

/// Whether a list such as `=A=B=` has this name.
pub(super) fn names(list: &str, name: &str) -> bool {
    list.split('=')
        .any(|other| other == name && !name.is_empty())
}

/// An injective text form of a native string or a Path. UTF-8 is its own form,
/// unless it starts with a NUL. That and all other bytes follow a NUL, in
/// hexadecimal. No process argument contains a NUL, but the text that a program
/// makes a Path from can.
fn text_form(word: &OsStr) -> Cow<'_, str> {
    if let Some(text) = word.to_str()
        && !text.starts_with('\0')
    {
        return text.into();
    }
    let mut text = String::from("\0");
    for byte in word.as_bytes() {
        write!(text, "{byte:02x}").unwrap();
    }
    text.into()
}

/// The native string that has this text form.
fn native_form(text: &str) -> Option<Cow<'_, OsStr>> {
    let Some(digits) = text.strip_prefix('\0') else {
        return Some(OsStr::new(text).into());
    };
    let (pairs, rest) = digits.as_bytes().as_chunks::<2>();
    let byte = |pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    let bytes = pairs.iter().map(|pair| byte(pair)).collect::<Option<_>>()?;
    rest.is_empty().then(|| OsString::from_vec(bytes).into())
}

/// The file that the first argument names.
unsafe fn file_name<'a>(site: &Site<'_>, args: *const u64) -> Result<Cow<'a, OsStr>, Exit> {
    unsafe { named(site.paths & 1 != 0, args) }.ok_or_else(invalid)
}

/// The file that a text names. A String is the name itself.
unsafe fn named<'a>(path: bool, words: *const u64) -> Option<Cow<'a, OsStr>> {
    let text = unsafe { read_text(words) }?;
    if path {
        native_form(text)
    } else {
        Some(OsStr::new(text).into())
    }
}

fn modeled(ProviderError::Modeled(error): ProviderError) -> IoError {
    error
}

/// The file of a `withFile` that the running task is in.
struct OpenFile {
    /// The `withFile`.
    site: usize,
    file: Box<dyn ScopedFile>,
    /// The task that opened it, unless it is the entry.
    owner: Option<Ticket>,
    number: u64,
    /// The number of the next task scope. Those that were opened inside the file
    /// have at least this one.
    next_scope: u64,
}

/// A stream that is consumed now. Generated code holds it as a value, so the
/// provider keeps nothing for one that nobody reads.
struct Stream<'a> {
    path: Cow<'a, OsStr>,
    count: u64,
    /// The `streamFile` that made it, which names its failures.
    site: usize,
    /// Whether the running task has the right to open it.
    allowed: bool,
}

pub(super) struct Invocation {
    metadata: Provider<'static>,
    host: Bindings,
    errors: Errors,
    failure: Option<(usize, Stop)>,
    context: Context,
    tasks: Tasks,
    network: Option<Sockets>,
    /// Whether failures are reported as JSON.
    json: bool,
    /// The entry's failure sites, while it runs.
    diagnostics: *const flat_wire::Metadata<'static>,
}

impl Invocation {
    pub(super) fn prepare(
        bytes: &'static [u8],
        slots: usize,
        sites: usize,
        options: &Options<'_>,
        takes_input: bool,
    ) -> Result<Box<Self>, Rejected> {
        if options.limited() || options.dims.is_some() || options.snapshot.is_some() {
            return Err(Failure::unsupported(
                "run",
                "native-ssa",
                "standalone effects do not support execution limits, dimensions or snapshots",
            )
            .into());
        }
        let metadata = Provider::decode(bytes, slots, sites).ok_or_else(protocol)?;
        let grants = &options.grants;
        if grants.flags & wire::STDIN != 0 && takes_input && options.input.unwrap_or("-") == "-" {
            return Err(Failure::diagnostic(wire::STDIN_TAKEN).into());
        }
        // Our C entry bypasses Rust's process initialization. As it does, open
        // /dev/null for each closed standard descriptor, or a file of the program
        // would get its number.
        for descriptor in 0..3 {
            unsafe {
                if libc::fcntl(descriptor, libc::F_GETFD) < 0 {
                    libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
                }
            }
        }
        let root = grants
            .root
            .map(|root| {
                DirectoryProvider::open_root(Path::new(root))
                    .map_err(|error| Failure::diagnostic(format!("--fs-root={root:?}: {error}")))
            })
            .transpose()?;
        let mut sites = metadata.sites.iter().flatten();
        let root = if sites.any(|site| site.op == Op::ReplaceFileAtomic) {
            root.map(DirectoryProvider::with_reserved_staging)
        } else {
            root
        };
        let network = Sockets::open(&grants.network, metadata.network)?;
        let connected = network.as_ref().is_some_and(Sockets::bound);
        let bound = grants.flags
            | if root.is_some() { wire::FILES } else { 0 }
            | if connected { wire::NETWORK } else { 0 }
            | if grants.args.is_some() { wire::ARGS } else { 0 }
            | if grants.env.is_empty() { 0 } else { wire::ENV };
        let mut needed = metadata.preflight.iter();
        if let Some(&(_, (message, json))) = needed.find(|(provider, _)| bound & provider == 0) {
            return Err(Rejection::Static { message, json });
        }
        // The same for signals. Match the production Rust launcher: a closed pipe
        // reports a checked error.
        const SIGPIPE: c_int = 13; // Linux x86-64
        const SIG_IGN: usize = 1;
        const SIG_ERR: usize = usize::MAX;
        if unsafe { signal(SIGPIPE, SIG_IGN) } == SIG_ERR {
            return Err(Failure::internal("could not configure ordered stdio").into());
        }
        let args = grants.args.as_ref();
        Ok(Box::new(Self {
            metadata,
            host: Bindings {
                flags: grants.flags,
                root,
                reads: grants.reads.iter().map(|&key| key.into()).collect(),
                writes: grants.writes.iter().map(|&key| key.into()).collect(),
                args: args.map(|args| args.iter().map(|&word| word.into()).collect()),
                env: grants.env.clone(),
                clock: MonotonicClock::default(),
            },
            errors: Errors::new(),
            failure: None,
            context: Context {
                state: std::ptr::null_mut(),
                dispatch,
            },
            tasks: Tasks::default(),
            network,
            json: options.json,
            diagnostics: std::ptr::null(),
        }))
    }
}

impl Host for Invocation {
    fn context(&mut self, metadata: &flat_wire::Metadata<'static>) -> u64 {
        self.diagnostics = metadata;
        // The invocation stays in its box, and is not otherwise borrowed,
        // until the synchronous entry returns.
        self.context.state = (&raw mut *self).cast();
        (&raw const self.context) as u64
    }

    fn complete(&mut self) -> Result<(), Rejected> {
        if self.failure.is_none() && self.tasks.idle() {
            Ok(())
        } else {
            Err(self.unwind(Stop::Failed(Report::protocol())).render())
        }
    }

    fn fail(&mut self, site: usize, primary: Rejected) -> Rejected {
        let stop = match self.failure.take() {
            Some((expected, stop)) if expected == site => stop,
            Some(_) => Stop::Failed(Report::protocol()),
            None => Stop::Failed(Report::fixed(primary)),
        };
        self.unwind(stop).render()
    }

    fn show(&self, kind: Kind, word: u64) -> Option<String> {
        match kind {
            Kind::IoError => Some(self.failure(word)?.error.to_string()),
            _ => None,
        }
    }

    fn returned(&self, word: u64) -> Rejected {
        match (self.failure(word), &self.metadata.entry_error) {
            (Some(failure), _) if failure.at_entry => failure.report(&self.metadata.sites).render(),
            (Some(failure), EntryError::Io(entry)) => {
                Report::new(entry.render(failure.error)).render()
            }
            _ => protocol().into(),
        }
    }

    fn is_io(&self, word: u64) -> bool {
        let site = self.failure(word).map(|failure| failure.at.site);
        site.and_then(|site| self.metadata.sites.get(site)?.as_ref())
            .is_none_or(|site| site.op != Op::SystemSeed)
    }

    fn wrapped(&self, returned: Failure<'static>, word: u64) -> Rejected {
        let EntryError::Wrapped = &self.metadata.entry_error else {
            return returned.into();
        };
        let Some(origin) = self.failure(word) else {
            return protocol().into();
        };
        let origin = origin.report(&self.metadata.sites);
        let Ok(site) = serde_json::from_str::<serde_json::Value>(&origin.json) else {
            return protocol().into();
        };
        let spans: Vec<_> = ["declaration", "call"]
            .into_iter()
            .filter_map(|key| site.get(key))
            .collect();
        let related = if spans.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&spans).unwrap_or_default()
        };
        let mut returned: Failure<'_> = returned;
        returned.related = &related;
        let json = returned.json();
        Report {
            message: returned.message,
            json,
            cleanup: origin.cleanup,
        }
        .render()
    }
}

impl Invocation {
    fn failure(&self, word: u64) -> Option<&IoFailure> {
        self.errors.get(word)
    }

    /// Close the files and the scopes that a stopped entry left open.
    fn unwind(&mut self, stop: Stop) -> Report {
        // Children of an open scope run on their own stacks and call back.
        match Runtime(&raw mut *self).unwind(stop, Floor::default()) {
            Stop::Failed(report) => report,
            // Only a signal cancels the entry, or a scope, whose end names the
            // cause. Everything is released by now.
            Stop::Cancelled => {
                super::stop::finish();
                Report::protocol()
            }
        }
    }

    fn clock_failed(&self, index: usize, fault: monotonic_clock::Fault) -> Report {
        let site = self.metadata.sites.get(index).and_then(Option::as_ref);
        let faults = site.map(|site| match &site.clock[..] {
            [] => &site.checks[..],
            faults => faults,
        });
        let found = faults.and_then(|faults| faults.get(fault as usize));
        found.map_or_else(Report::protocol, |&fault| Report::check(fault))
    }

    /// Read the clock for the step that waits.
    pub(super) fn now(&mut self, index: usize) -> Result<i64, Report> {
        let now = self.host.clock.now();
        now.map_err(|fault| self.clock_failed(index, fault))
    }

    /// Block the process until this time, or until a socket is ready that a
    /// task waits for. The scheduler blocks nowhere else. It looks at the clock
    /// and at its tasks again after each wait, so one may end early.
    pub(super) fn wait_until(&mut self, index: usize, time: i64) -> Result<(), Report> {
        let tasks = &self.tasks;
        if let Some(network) = &mut self.network
            && network.watches(|timer| tasks.pending(timer))
        {
            let left = time.saturating_sub(self.now(index)?).max(0);
            let network = self.network.as_mut().expect("the same sockets");
            let ready = network.look(Duration::from_nanos(left as u64));
            self.tasks.wake_sockets(ready);
            return Ok(());
        }
        let waited = self.host.clock.sleep_until(time, sleep);
        waited.map_err(|fault| self.clock_failed(index, fault))
    }

    /// Whether the launch and the running task both have this right.
    fn may(&self, capability: &str, grant: u16) -> bool {
        self.tasks.allows(capability, &self.metadata.capabilities)
            && self.host.granted(self.metadata.allowed, grant).is_ok()
    }

    fn denied(&self, index: usize) -> Report {
        let at = Place {
            site: index,
            phase: 0,
        };
        Report::io(&self.metadata.sites, at, IoError::Denied)
    }

    /// Compare the clock with a deadline, which needs the rights to both.
    pub(super) fn sample(&mut self, index: usize, deadline: i64) -> Result<Ordering, Report> {
        if !self.may("time.timer", wire::TIMER) || !self.may("time.monotonic", wire::MONOTONIC) {
            return Err(self.denied(index));
        }
        Ok(self.now(index)?.cmp(&deadline))
    }

    /// Check a sleep of a task or of the owner of a scope, and return when it
    /// ends. As in `tessera run`, the clock is read for both kinds of sleep.
    pub(super) fn sleep_end(&mut self, index: usize, time: i64) -> Result<i64, Report> {
        let site = self.metadata.sites.get(index).and_then(Option::as_ref);
        let site = site.ok_or_else(Report::protocol)?;
        if !self.may("time.timer", wire::TIMER) {
            return Err(self.denied(index));
        }
        let delay = site.op == Op::Sleep;
        if delay && time < 0 {
            return Err(Report::check(site.checks[0]));
        }
        if !delay {
            return self.now(index).map(|_| time);
        }
        self.time_after(index, time)
    }

    /// The time on the clock after this many nanoseconds.
    pub(super) fn time_after(&mut self, index: usize, delay: i64) -> Result<i64, Report> {
        let end = self.now(index)?.checked_add(delay);
        end.ok_or_else(|| self.clock_failed(index, monotonic_clock::Fault::Overflow))
    }

    /// Why a body failed: what a call recorded, or the site's own diagnostic.
    fn stopped(&mut self, failure: [u64; FAILURE_WORDS]) -> Stop {
        match self.failure.take() {
            Some((expected, stop)) if expected as u64 == failure[0] => stop,
            Some(_) => Stop::Failed(Report::protocol()),
            None => {
                // SAFETY: the entry borrows this metadata while any task runs.
                let metadata = unsafe { &*self.diagnostics };
                let found = flat::diagnostic(metadata, failure);
                Stop::Failed(Report::fixed(found.unwrap_or_else(Rejection::from)))
            }
        }
    }

    /// Record why the step fails and return the status that ends the call.
    fn stop(&mut self, index: usize, stop: Stop) -> [u64; 4] {
        let site = self.metadata.sites.get(index).and_then(Option::as_ref);
        self.failure = site.map(|site| (site.failure, stop));
        [2, 0, 0, 0]
    }

    /// Returns a status, a payload and, for some transports, a value: an
    /// owner, or a view of the argument. A failure returns an empty value.
    /// These four words are not a failure record: the site of a checked failure
    /// stays in the kernel, so no lane passes through them.
    unsafe fn dispatch(&mut self, transport: u64, args: *const u64) -> [u64; 4] {
        let index = unsafe { args.read() } as usize;
        let args = unsafe { args.add(1) };
        // The production process provider has no custom step hook.
        if transport == CONTROL && unsafe { args.read() } == STEP {
            return [0; 4];
        }
        if transport == ERROR_TEXT {
            let error = self.failure(unsafe { args.read() });
            return error.map_or([2, 0, 0, 0], |failure| {
                let text = failure.error.to_string().into_bytes();
                let [address, len] = bytes_v1::take_text(text);
                [0, 0, address, len]
            });
        }
        if transport == OUTCOME {
            // The captured values come before the schema.
            let schema = unsafe { row_schema(args.add(2)) };
            return Runtime(self).outcome(schema);
        }
        if transport == SHOW {
            let [rows, count, layout, bytes] = unsafe { args.cast::<[u64; 4]>().read() };
            let rows = unsafe { rows_v1::Rows::read(rows, count) };
            let layout = unsafe { read_text([layout, bytes].as_ptr()) };
            let text =
                layout.and_then(|layout| flat::show_value(rows, layout, &|k, w| self.show(k, w)));
            let owned = text.and_then(|text| bytes_v1::own_text(text.into()));
            return owned.map_or([2, 0, 0, 0], |[address, len]| [0, 0, address, len]);
        }
        let result = unsafe { self.call(index, transport, args, false) };
        unsafe { self.answer(index, transport, args, result) }
    }

    /// The words that generated code gets for the outcome of a call.
    unsafe fn answer(
        &mut self,
        index: usize,
        transport: u64,
        args: *const u64,
        result: Result<Success, Exit>,
    ) -> [u64; 4] {
        match result {
            Ok(Success::Word(word)) => [0, word, 0, 0],
            Ok(Success::Value([address, len])) => [0, 0, address, len],
            Ok(Success::Both((word, [address, len]))) => [0, word, address, len],
            Err(Exit::Modeled(failure)) => match self.errors.word(failure, &self.metadata.sites) {
                // Generated code reads the lanes of the row before it knows
                // that they are inert. The layout follows the other words.
                Ok(word) if Sockets::EXIST && matches!(transport, HTTP_RECEIVE | HTTP_GET) => {
                    let before = if transport == HTTP_GET { 4 } else { 3 };
                    let [address, len] = zeroed_row(unsafe { row_schema(args.add(before)) });
                    [1, word, address, len]
                }
                Ok(word) => [1, word, 0, 0],
                Err(report) => self.stop(index, Stop::Failed(report)),
            },
            Err(Exit::Abort(report)) => self.stop(index, Stop::Failed(report)),
            // Only `socket_call` attempts an operation that can wait.
            Err(Exit::Wait(_)) => self.stop(index, Stop::Failed(Report::protocol())),
        }
    }

    /// Each selector comes from one typed site in the verified module. `again`
    /// says that this is the same call as before a wait.
    unsafe fn call(
        &mut self,
        index: usize,
        transport: u64,
        args: *const u64,
        again: bool,
    ) -> Result<Success, Exit> {
        let Self {
            metadata,
            host,
            errors,
            tasks,
            network,
            ..
        } = self;
        let packages = &metadata.packages;
        let sites = metadata.sites.as_slice();
        let site = |index: usize| sites.get(index)?.as_ref();
        let current = site(index).ok_or_else(invalid)?;
        // Only a program that spawns tasks has the diagnostic.
        if let Some(no_room) = current.no_room {
            match tasks.start_call() {
                Ok(true) => {}
                Ok(false) => return Err(Exit::Abort(Report::check(no_room))),
                Err(()) => return Err(invalid()),
            }
        }
        let in_scope = tasks.in_file();
        let host_error = |error| {
            Exit::Modeled(IoFailure {
                // A report never says where a RandomError came from.
                at_entry: in_scope && current.op != Op::SystemSeed,
                ..IoFailure::at(index, 0, error)
            })
        };
        let host_abort = |error| {
            let at = Place {
                site: index,
                phase: 0,
            };
            Exit::Abort(Report::io(sites, at, error))
        };
        // A stream needs the right only when it is read.
        if let Some(effect) = current.op.effect()
            && current.op != Op::StreamFile
            && !tasks.allows(effect, &metadata.capabilities)
        {
            return Err(match current.op {
                op if op.aborts() => host_abort(IoError::Denied),
                Op::WithFile => IoFailure::at(index, 0, IoError::Denied).into(),
                _ => host_error(IoError::Denied),
            });
        }
        let may_open = || {
            let effect = Op::StreamFile.effect();
            effect.is_some_and(|effect| tasks.allows(effect, &metadata.capabilities))
        };
        match (current.op, transport) {
            (op @ (Op::PrintOrFail | Op::Print | Op::PrintError), TEXT) => {
                let text = unsafe { read_text(args) }.ok_or_else(invalid)?;
                host.print(metadata.allowed, op.binding(), text)
                    .map_err(|error| match op {
                        Op::PrintOrFail => host_abort(error),
                        _ => host_error(error),
                    })?;
                Ok(Success::Word(0))
            }
            (op @ (Op::ReadBytes | Op::TryReadBytes), BYTES)
            | (op @ (Op::ReadText | Op::TryReadText), OWN_TEXT) => {
                let path = unsafe { file_name(current, args) }?;
                let limit = unsafe { args.add(2).read() } as i64;
                let request = match transport {
                    BYTES => ReadRequest::Bytes,
                    _ => ReadRequest::Text,
                };
                let bytes =
                    host.read(packages, &path, limit, request)
                        .map_err(|error| match op {
                            Op::ReadBytes | Op::ReadText => host_abort(error),
                            _ => host_error(error),
                        })?;
                bytes_v1::take(bytes)
                    .map(Success::Value)
                    .ok_or_else(invalid)
            }
            (Op::ReplaceFileAtomic, TEXT_BYTES) => {
                let path = unsafe { file_name(current, args) }?;
                let bytes = unsafe { read_bytes(args.add(2)) }.ok_or_else(invalid)?;
                host.replace(packages, &path, bytes).map_err(host_error)?;
                Ok(Success::Word(0))
            }
            (Op::Args, ARGUMENTS) => host
                .arguments(metadata.allowed)
                .map(Success::Value)
                .map_err(host_error),
            (op @ (Op::WallNow | Op::MonotonicNow | Op::Sleep | Op::SleepUntil), CONTROL) => {
                host.granted(metadata.allowed, op.binding())
                    .map_err(host_abort)?;
                // The time to wait, or until when. The others pass zero.
                let time = unsafe { args.add(1).read() } as i64;
                let word = match op {
                    Op::WallNow => wall_clock::unix_nanos().ok_or_else(|| check(current, 0))?,
                    Op::Sleep => {
                        let delay = u64::try_from(time).map_err(|_| check(current, 0))?;
                        sleep(Duration::from_nanos(delay));
                        0
                    }
                    Op::SleepUntil => (host.clock.sleep_until(time, sleep))
                        .map(|()| 0)
                        .map_err(|fault| check(current, fault as usize))?,
                    _ => (host.clock.now()).map_err(|fault| check(current, fault as usize))?,
                };
                Ok(Success::Word(word as u64))
            }
            (Op::Decode, DECODE) => {
                let text = unsafe { read_text(args) }.ok_or_else(invalid)?;
                if text.starts_with('\0') {
                    return Err(host_error(IoError::InvalidText));
                }
                Ok(Success::Value(unsafe { args.cast::<[u64; 2]>().read() }))
            }
            (Op::PathFromText, OWN_TEXT) => {
                let text = unsafe { read_text(args) }.ok_or_else(invalid)?;
                bytes_v1::own_text(text_form(OsStr::new(text)))
                    .map(Success::Value)
                    .ok_or_else(invalid)
            }
            (Op::WithFile, TEXT) => {
                let path = unsafe { file_name(current, args) }?;
                if tasks.file(|open| open == index).is_some() {
                    return Err(invalid());
                }
                let file = host
                    .open(packages, &path)
                    .map_err(|error| IoFailure::at(index, 0, error))?;
                tasks.open_file(index, file);
                Ok(Success::Word(0))
            }
            (Op::WithFile, CONTROL) => {
                let [phase, tag, error] = unsafe { args.cast::<[u64; 3]>().read() };
                if phase != 1 {
                    return Err(invalid());
                }
                let outcome = match tag {
                    0 => Ok(Success::Word(0)),
                    1 => {
                        // The callback's error moves into the scope's result.
                        let error = errors.get(error).ok_or_else(invalid)?;
                        Err(Exit::Modeled(error.clone()))
                    }
                    _ => return Err(invalid()),
                };
                let live = tasks.close_file(index).ok_or_else(invalid)?;
                finish_file(live.file, sites, index, 1, outcome)
            }
            (Op::ReadUpTo, BYTES) => {
                let count = unsafe { args.add(2).read() } as i64;
                let count = u64::try_from(count).map_err(|_| check(current, 0))?;
                let scope = |open| site(open).is_some_and(|open| open.scope == current.scope);
                let live = tasks.file(scope).ok_or_else(invalid)?;
                let bytes = live
                    .file
                    .read_up_to(count)
                    .map_err(|error| IoFailure::at(index, 0, modeled(error)))?;
                bytes_v1::take(bytes)
                    .map(Success::Value)
                    .ok_or_else(invalid)
            }
            (Op::StreamFile, TEXT_WORD) => {
                // The path is looked at when the stream is read.
                wire::chunk_size(unsafe { args.add(2).read() }).ok_or_else(|| check(current, 0))?;
                Ok(Success::Word(0))
            }
            (Op::TakeUpTo, CHUNKS) => {
                let mut stream = unsafe { stream(sites, args) }?;
                stream.allowed = may_open();
                let bound = unsafe { args.add(STREAM_WORDS).read() } as i64;
                let bound = usize::try_from(bound).map_err(|_| check(current, 0))?;
                let chunks = take(host, packages, sites, &stream, bound)?;
                Ok(Success::Value(ManuallyDrop::new(chunks).handle()))
            }
            (Op::CountWords, COUNTS) => {
                let mut stream = unsafe { stream(sites, args) }?;
                stream.allowed = may_open();
                let [bytes, word, keys, start] =
                    unsafe { args.add(STREAM_WORDS).cast::<[u64; 4]>().read() };
                let limits = [bytes, word, keys];
                // SAFETY: only the helper sends this transport, with this address.
                let start = unsafe { std::mem::transmute::<*const (), Start>(start as *const ()) };
                let mut sizes = [0; 3];
                for (size, limit) in sizes.iter_mut().zip(limits) {
                    *size = usize::try_from(limit as i64).map_err(|_| check(current, 0))?;
                }
                let invalid = |error| IoFailure::at(index, 0, error);
                let counts = consume(host, packages, sites, &stream, |pull| {
                    let mut counter = start(sizes);
                    while let Some(chunk) = pull()? {
                        counter.push(&chunk).map_err(invalid)?;
                    }
                    Ok(counter.finish().map_err(invalid)?)
                })?;
                Ok(Success::Both(match counts {
                    Counts::Table(rows) => (COUNTED, ManuallyDrop::new(rows).handle()),
                    Counts::TooManyKeys => (TOO_MANY_KEYS, [0; 2]),
                    Counts::WordTooLong => (WORD_TOO_LONG, [0; 2]),
                }))
            }
            (op, _) if Sockets::EXIST && op.uses_socket() => {
                let network = network.as_mut().ok_or_else(invalid)?;
                let caller = Caller {
                    path: tasks.path(),
                    scope: tasks.current(),
                    deadline: tasks.budget(),
                    clock: &mut host.clock,
                    allows: &|capability| tasks.allows(capability, &metadata.capabilities),
                    again,
                };
                let result = unsafe { network.call(op, transport, args, caller) };
                result.map_err(|refused| match refused {
                    Refused::Io(error) => host_error(error),
                    Refused::Wait(wait) => Exit::Wait(wait),
                    Refused::Clock(fault) => (current.clock.get(fault as usize))
                        .map_or_else(invalid, |&fault| Exit::Abort(Report::check(fault))),
                    Refused::Invalid => invalid(),
                })
            }
            (op, ADDED) => {
                // SAFETY: only helpers of the runtime send this transport, with
                // the address of a function of this type.
                let operation =
                    unsafe { std::mem::transmute::<*const (), HostCall>(args.read() as *const ()) };
                let result = unsafe { operation(host, metadata, current, args.add(1)) };
                result.map_err(|error| match op.aborts() {
                    true => host_abort(error),
                    false => host_error(error),
                })
            }
            _ => Err(invalid()),
        }
    }
}

/// An operation of the host that a helper passes by its address, so that only
/// programs with that helper have its code. The right of the task is checked
/// before, and the grants of the launch and of the packages in here.
type HostCall =
    unsafe fn(&mut Bindings, &Provider<'_>, &Site<'_>, *const u64) -> Result<Success, IoError>;

pub(super) enum Success {
    /// Nothing, a number or a handle.
    Word(u64),
    /// The words of an owner, or of a view of the argument.
    Value([u64; 2]),
    Both((u64, [u64; 2])),
}

/// The words of a stream: its path, its chunk size and its site.
const STREAM_WORDS: usize = 4;

/// The stream that a call consumes.
unsafe fn stream<'a>(sites: &Sites, args: *const u64) -> Result<Stream<'a>, Exit> {
    let words = unsafe { args.add(2).cast::<[u64; 2]>().read() };
    let (site, made, count) = wire::stream_words(sites, words).ok_or_else(invalid)?;
    let path = unsafe { file_name(made, args) }?;
    Ok(Stream {
        path,
        count,
        site,
        allowed: false,
    })
}

/// Pull at most `bound` chunks into a `Seq Bytes`.
fn take(
    host: &mut Bindings,
    packages: &[Keys<'_>],
    sites: &Sites,
    stream: &Stream<'_>,
    bound: usize,
) -> Result<Block, Exit> {
    consume(host, packages, sites, stream, |pull| {
        let mut chunks = Block::allocate(0, 0).expect("an empty block needs no memory");
        while chunks.rows().len() < bound {
            let Some(chunk) = pull()? else { break };
            if !chunks.push_bytes(&chunk) {
                // The interpreter's copy also ends the process.
                std::alloc::handle_alloc_error(std::alloc::Layout::for_value(&*chunk));
            }
        }
        Ok(chunks)
    })
}

/// The next chunk of a stream, or `None` at its end.
type Pull<'a> = dyn FnMut() -> Result<Option<Vec<u8>>, Exit> + 'a;

/// Close a file that a stopped task left open. The first failure of a cancelled
/// task is that of the close.
fn abandon_file(mut live: OpenFile, sites: &Sites, mut stop: Stop) -> Stop {
    let results = [live.file.join_pending(), live.file.release()];
    for (phase, result) in (1..).zip(results) {
        let Err(error) = result else { continue };
        let at = Place {
            site: live.site,
            phase,
        };
        let failure = Report::io(sites, at, modeled(error));
        match &mut stop {
            Stop::Failed(primary) => primary.cleanup.push(failure),
            Stop::Cancelled => stop = Stop::Failed(failure),
        }
    }
    stop
}

/// Give the chunks of a stream to `body`, which does not pull again after the
/// end or a failure. The file opens on the first pull and is finalized before
/// this returns, whether or not something failed.
fn consume<T>(
    host: &mut Bindings,
    packages: &[Keys<'_>],
    sites: &Sites,
    stream: &Stream<'_>,
    body: impl FnOnce(&mut Pull<'_>) -> Result<T, Exit>,
) -> Result<T, Exit> {
    let failed = |phase, error| IoFailure::at(stream.site, phase, error);
    let mut open = None;
    let outcome = body(&mut || {
        let file = match &mut open {
            Some(file) => file,
            None if !stream.allowed => return Err(failed(0, IoError::Denied).into()),
            None => open.insert(
                host.open(packages, &stream.path)
                    .map_err(|error| failed(0, error))?,
            ),
        };
        let chunk = file.read_up_to(stream.count);
        let chunk = chunk.map_err(|error| failed(1, modeled(error)))?;
        Ok((!chunk.is_empty()).then_some(chunk))
    });
    match open {
        Some(file) => finish_file(file, sites, stream.site, 2, outcome),
        None => outcome,
    }
}

/// Join, then release exactly once; `phase` is the join of `site`, and its
/// release follows. A cleanup error becomes the result only if nothing failed
/// before it.
fn finish_file<T>(
    mut file: Box<dyn ScopedFile>,
    sites: &Sites,
    site: usize,
    phase: usize,
    mut outcome: Result<T, Exit>,
) -> Result<T, Exit> {
    let results = [file.join_pending(), file.release()];
    for (phase, result) in (phase..).zip(results) {
        let Err(error) = result else { continue };
        let error = modeled(error);
        let at = Place { site, phase };
        match &mut outcome {
            Ok(_) => outcome = Err(IoFailure::at(site, phase, error).into()),
            Err(Exit::Modeled(primary)) => {
                primary.cleanup.push((at, error));
                primary.at_entry = true;
            }
            Err(Exit::Abort(primary)) => primary.cleanup.push(Report::io(sites, at, error)),
            Err(Exit::Wait(_)) => unreachable!("operations on files do not wait for sockets"),
        }
    }
    outcome
}

fn check(site: &Site<'_>, index: usize) -> Exit {
    Exit::Abort(Report::check(site.checks[index]))
}

fn invalid() -> Exit {
    Exit::Abort(Report::protocol())
}

/// The schema of a row: a descriptor and an entry in it. A small schema has no
/// descriptor.
pub(super) unsafe fn row_schema(words: *const u64) -> u64 {
    let [descriptor, bytes, entry] = unsafe { words.cast::<[u64; 3]>().read() };
    if bytes == 0 {
        entry
    } else {
        descriptor + entry
    }
}

/// An owner of one zero row, which reads as inert lanes.
fn zeroed_row(schema: u64) -> [u64; 2] {
    // The interpreter's allocations also end the process.
    let row = Block::allocate(schema, 1)
        .unwrap_or_else(|| std::alloc::handle_alloc_error(std::alloc::Layout::new::<u64>()));
    ManuallyDrop::new(row).handle()
}

pub(super) unsafe fn read_text<'a>(words: *const u64) -> Option<&'a str> {
    std::str::from_utf8(unsafe { read_bytes(words) }?).ok()
}

pub(super) unsafe fn read_bytes<'a>(words: *const u64) -> Option<&'a [u8]> {
    let [address, len] = unsafe { words.cast::<[u64; 2]>().read() };
    if len == 0 {
        return Some(&[]);
    }
    if address == 0 || len > isize::MAX as u64 || address.checked_add(len).is_none() {
        return None;
    }
    // Verified storage loans are live across this synchronous call.
    Some(unsafe { slice::from_raw_parts(address as *const u8, len as usize) })
}

/// Sleep to the end of a wait for the clock. False: a signal ended it early.
fn sleep(left: Duration) -> bool {
    super::stop::sleep(left);
    !super::stop::interrupted()
}

/// The operation, if other tasks may run during it.
fn task_op(invocation: &Invocation, index: usize) -> Option<Op> {
    let op = invocation.metadata.sites.get(index)?.as_ref()?.op;
    let task = !op.task_checks().is_empty() || op.sleeps() && invocation.tasks.active();
    task.then_some(op)
}

/// A task operation may switch stacks and run other calls, so it holds no
/// borrow of the invocation. As a function of its own it would add a return after
/// each switch, which the processor predicts wrongly: some 100 cycles for a
/// `task.yield`.
#[inline(always)]
unsafe fn task_call(state: *mut Invocation, op: Op, transport: u64, args: *const u64) -> [u64; 4] {
    let runtime = Runtime(state);
    let site = unsafe { args.read() } as usize;
    let args = unsafe { args.add(1) };
    let result = match transport {
        CONTROL => runtime.control(op, site, unsafe { args.cast::<[u64; 3]>().read() }),
        RIGHTS => runtime.rights(op, site, unsafe { args.cast::<[u64; 2]>().read() }),
        GIVE => {
            let [word, address, count] = unsafe { args.cast::<[u64; 3]>().read() };
            match unsafe { Block::admit(0, false, [address, count]) } {
                Some(value) => runtime.give(op, site, word, value).map(Success::Both),
                None => Err(Stop::Failed(Report::protocol())),
            }
        }
        TAKE => {
            let (word, schema) = unsafe { (args.read(), row_schema(args.add(1))) };
            runtime.take(op, site, word, schema).map(Success::Both)
        }
        _ => Err(Stop::Failed(Report::protocol())),
    };
    match result {
        Ok(Success::Word(word)) => [0, word, 0, 0],
        Ok(Success::Value([address, len])) => [0, 0, address, len],
        Ok(Success::Both((word, [address, len]))) => [0, word, address, len],
        Err(stop) => unsafe { (*state).stop(site, stop) },
    }
}

/// Attempt a socket operation until it has a result. Other tasks may run
/// between two attempts, so nothing is borrowed then. An operation that fails
/// or is cancelled ends before its task releases anything.
unsafe fn socket_call(state: *mut Invocation, transport: u64, args: *const u64) -> [u64; 4] {
    let runtime = Runtime(state);
    let index = unsafe { args.read() } as usize;
    let args = unsafe { args.add(1) };
    let receives = site_op(unsafe { &*state }, index).is_some_and(Op::receives);
    let mut again = false;
    loop {
        // A result that is there already is not lost: a signal is noticed only
        // before an attempt.
        let result = match receives.then(|| runtime.notice_stop()) {
            Some(Err(stop)) => Err(stop),
            _ => Ok(unsafe { (*state).call(index, transport, args, again) }),
        };
        let failed = !matches!(result, Ok(Ok(_)));
        let stopped = match result {
            Err(stop) => Err(stop),
            Ok(Err(Exit::Wait(wait))) => match runtime.wait_for_socket(index, wait) {
                Ok(()) => {
                    again = true;
                    continue;
                }
                Err(stop) => Err(stop),
            },
            Ok(result) => Ok(result),
        };
        let invocation = unsafe { &mut *state };
        if failed && let Some(network) = &mut invocation.network {
            network.abandon(invocation.tasks.path());
        }
        return match stopped {
            Ok(result) => unsafe { invocation.answer(index, transport, args, result) },
            Err(stop) => invocation.stop(index, stop),
        };
    }
}

/// Whether this step is an operation on a socket.
fn uses_socket(invocation: &Invocation, index: usize) -> bool {
    Sockets::EXIST && site_op(invocation, index).is_some_and(Op::uses_socket)
}

fn site_op(invocation: &Invocation, index: usize) -> Option<Op> {
    let site = invocation.metadata.sites.get(index)?.as_ref()?;
    Some(site.op)
}

/// A sleep outside all tasks blocks the program, and a signal can end it. This
/// runs before and after it, and returns the result if a signal has come. Its
/// frame must not take stack from other calls.
#[inline(never)]
unsafe fn sleep_stopped(state: *mut Invocation, index: usize, begins: bool) -> Option<[u64; 4]> {
    let runtime = Runtime(state);
    if let Err(stop) = runtime.notice_stop() {
        return Some(unsafe { (*state).stop(index, stop) });
    }
    if begins {
        runtime.begin_wait(false);
    }
    None
}

unsafe extern "C" fn dispatch(state: *mut c_void, transport: u64, args: *const u64, out: *mut u64) {
    let state = state.cast::<Invocation>();
    let result = unsafe {
        let index = args.read() as usize;
        if uses_socket(&*state, index) && !matches!(transport, ERROR_TEXT | SHOW) {
            socket_call(state, transport, args)
        } else if let Some(op) = task_op(&*state, index) {
            task_call(state, op, transport, args)
        } else {
            let sleeps = super::stop::handled() && site_op(&*state, index).is_some_and(Op::sleeps);
            let stopped = |begins| {
                sleeps
                    .then(|| sleep_stopped(state, index, begins))
                    .flatten()
            };
            stopped(true).unwrap_or_else(|| {
                // The only call, so that it shares this frame.
                let result = (*state).dispatch(transport, args);
                stopped(false).unwrap_or(result)
            })
        }
    };
    let [status, payload, address, len] = result;
    unsafe {
        out.cast::<[u64; 2]>().write([status, payload]);
        if returns_value(transport) {
            out.add(2).cast::<[u64; 2]>().write([address, len]);
        }
    }
}

fn protocol() -> Failure<'static> {
    Failure::internal("invalid standalone provider invocation")
}
