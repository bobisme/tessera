//! Versioned payload of the ordered provider launcher. Integers are little endian.
#![allow(dead_code)] // The compiler writes this payload; the launcher reads it.
use super::wire::Cursor;
use std::fmt;

/// What a launch grants. Package ceilings cover exact file keys separately, and
/// the others here.
pub(crate) const STDOUT: u16 = 1;
pub(crate) const STDERR: u16 = 2;
pub(crate) const ARGS: u16 = 4;
pub(crate) const FILES: u16 = 8;
pub(crate) const WALL: u16 = 16;
pub(crate) const MONOTONIC: u16 = 32;
pub(crate) const TIMER: u16 = 64;
/// A transport for sockets. The targets have limits of their own, which only
/// the network launcher reads.
pub(crate) const NETWORK: u16 = 128;
/// One provider serves every clock, so a grant of one binds all of them. The
/// others then fail when they are called, as they do in `tessera run`.
pub(crate) const CLOCKS: u16 = WALL | MONOTONIC | TIMER;
/// Standard input, for the program and not for its arguments.
pub(crate) const STDIN: u16 = 256;
/// The environment. Each name has a grant of its own.
pub(crate) const ENV: u16 = 512;
/// A seed of the system.
pub(crate) const RANDOM: u16 = 1024;
/// Why `--stdin` is refused. `tessera run` says the same.
pub(crate) const STDIN_TAKEN: &str =
    "--stdin gives standard input to the program, so its arguments need a file as INPUT";
/// What a launch binds independently.
pub(crate) const PROVIDERS: [u16; 9] = [
    STDOUT, STDERR, ARGS, FILES, CLOCKS, NETWORK, STDIN, ENV, RANDOM,
];

/// A provider launcher that takes general values at the entry and owns byte
/// and argument storage. Each operation on a named file says whether the name
/// is a Path. Package ceilings list the keys to write after the keys to read.
/// The preflight list has what a launch reports without each provider that the
/// program needs, in the order of the steps that first need them. If tasks can
/// sleep or wait for sockets, every step that waits carries the failures of the
/// clock. If the program reads the environment, the names that each package
/// grants follow. If it uses sockets, the limits of each package end the payload.
/// No earlier provider payload is decoded.
pub(crate) const FEATURE: &str = "ordered-values-v18";
/// Structured tasks and channels, each task on its own stack.
pub(crate) const TASK_FEATURE: &str = "task-stacks-v1";
/// Print, byte reads and arguments in a program that spawns tasks. Each such
/// site then carries the diagnostic [`Op::NO_ROOM`].
pub(crate) const TASK_EFFECT_FEATURE: &str = "task-effects-v1";
/// `task.bracket`, whose body and release are functions that the runtime calls.
/// Such a program also handles signals (`Form::FlatStop`).
pub(crate) const BRACKET_FEATURE: &str = "task-brackets-v1";
/// `task.serve` and `task.requestStop`, through helpers of their own.
#[allow(dead_code)] // Only the compiler and the package name it.
pub(crate) const LOOPS_FEATURE: &str = "serve-loops-v1";
/// File streams in brackets, in serve loops and beside tasks. The right to read
/// is checked when a stream is read, and these sites too carry [`Op::NO_ROOM`].
pub(crate) const TASK_STREAM_FEATURE: &str = "task-streams-v1";
/// `withFile` in brackets, in serve loops and beside tasks. An open file belongs
/// to the task that opened it.
pub(crate) const TASK_FILE_FEATURE: &str = "task-files-v1";
/// `std.io.readText` and `readBytes`.
pub(crate) const STDIN_FEATURE: &str = "host-stdin-v1";
/// `std.env.get`.
pub(crate) const ENV_FEATURE: &str = "host-env-v1";
/// `std.fs.writeText` and `tryWriteText`.
pub(crate) const WRITES_FEATURE: &str = "host-writes-v1";
/// `std.fs.rename` and `tryRename`.
pub(crate) const RENAME_FEATURE: &str = "host-rename-v1";
/// `std.random.systemSeed`, and `seedKey` of its result.
pub(crate) const SEED_FEATURE: &str = "system-seed-v1";
/// `std.path.join` and `display`.
pub(crate) const PATH_FEATURE: &str = "path-text-v1";
/// An entry whose error set may wrap an I/O error (`EntryError::Wrapped`).
pub(crate) const ERROR_SET_FEATURE: &str = "io-error-sets";

/// The production `IOError` cases reachable from the packaged provider and
/// the shared filesystem sources. The compiler checks each case's spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum IoError {
    Denied,
    NotFound,
    Unavailable,
    InvalidLimit,
    LimitExceeded,
    InvalidUtf8(usize),
    NoProgress,
    Interrupted,
    CommitDurabilityUnknown,
    BrokenPipe,
    InvalidText,
    DiskFull,
    InvalidName,
    Protocol,
    TimedOut,
    RootedChild,
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8(offset) => write!(f, "InvalidUtf8(byteOffset: {offset})"),
            _ => write!(f, "{self:?}"),
        }
    }
}

/// A complete diagnostic as plain text and one JSON object.
pub(crate) type Diagnostic<'a> = (&'a str, &'a str);

/// A diagnostic whose only dynamic part is the modeled I/O error. Case names
/// need no JSON escaping, so the same text completes both forms.
pub(crate) struct Template<'a> {
    pub(crate) message: [&'a str; 2],
    pub(crate) json: [&'a str; 2],
}

impl<'a> Template<'a> {
    /// Isolate the I/O error in two renderings of one diagnostic.
    pub(crate) fn split(first: IoError, [found, other]: [Diagnostic<'a>; 2]) -> Option<Self> {
        let name = first.to_string();
        let split = |found: &'a str, other: &str| {
            let at = found
                .bytes()
                .zip(other.bytes())
                .position(|(left, right)| left != right)?;
            Some([found.get(..at)?, found.get(at..)?.strip_prefix(&name)?])
        };
        Some(Self {
            message: split(found.0, other.0)?,
            json: split(found.1, other.1)?,
        })
    }

    pub(crate) fn render(&self, error: IoError) -> (String, String) {
        let fill = |[before, after]: [&str; 2]| format!("{before}{error}{after}");
        (fill(self.message), fill(self.json))
    }
}

/// Provider operations selected by a typed step.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    PrintOrFail = 1,
    Print,
    PrintError,
    WithFile,
    ReadUpTo,
    ReadBytes,
    TryReadBytes,
    StreamFile,
    TakeUpTo,
    Args = 12,
    Decode,
    Scope,
    Spawn,
    Join,
    Cancel,
    Yield,
    Channel,
    Send,
    Receive,
    CloseSend,
    CloseReceive,
    WallNow,
    MapConcurrent,
    Both,
    ReadText,
    TryReadText,
    PathFromText,
    ReplaceFileAtomic,
    CountWords,
    MonotonicNow,
    Sleep,
    SleepUntil,
    JoinUntil,
    ReceiveUntil,
    DrainUntil,
    BothUntil,
    MapConcurrentUntil,
    NetConnect,
    NetListen,
    NetAccept,
    NetRead,
    NetWrite,
    NetClose,
    HttpReceive,
    HttpRespond,
    NetResolve,
    HttpGet,
    /// Text or bytes, by the helper that is called. Operations that call the
    /// provider have numbers below 64: sets of them are then one word, and every
    /// program with effects has many such tests.
    ReadStdin,
    GetEnv,
    WriteText,
    TryWriteText,
    Rename,
    TryRename,
    SystemSeed,
    PathJoin,
    PathDisplay,
    Bracket = 64,
    /// How the body of a bracket ended, for its release, or the item that the
    /// next function of a serve loop returned, for its work.
    Outcome,
    Serve,
    RequestStop,
}

/// The class of a static check of a task operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Precondition,
    Resource,
    Diagnostic,
}

/// Stands for the name in [`Op::UNKNOWN_CAPABILITY`]. JSON escapes it, so no
/// source text can hold it.
pub(crate) const NAME: char = '\u{1}';

impl Op {
    pub(crate) const NOT_OWNED: &'static str = "requires a scope owned by the current task";
    pub(crate) const TOO_MANY_ACTIVE: &'static str =
        "task scopes and yields permit at most 64 active task frames";
    pub(crate) const DEADLOCK: &'static str = "task scope cannot make progress: no runnable tasks";
    pub(crate) const UNKNOWN_CAPABILITY: &'static str = "unknown task capability '\u{1}'";
    pub(crate) const TOO_DEEP: &'static str = "task path exceeds depth 64";
    pub(crate) const TOO_MANY_TASKS: &'static str = "task scope permits at most 256 tasks at a time; \
         one that has ended counts until its ticket is joined";
    pub(crate) const RECEIVER_TAKEN: &'static str =
        "channel receiver already has an owner or belongs to a different scope";
    /// The next two have no counterpart in the interpreter.
    pub(crate) const NO_STACK: &'static str = "no memory for the stack of another task";
    pub(crate) const EXHAUSTED: &'static str = "this task used all of its 1 MiB stack";
    /// Checked before each provider call of a task, so that none can run out of
    /// stack halfway.
    pub(crate) const NO_ROOM: &'static str =
        "this task has too little of its 1 MiB stack left to start this operation";
    pub(crate) const OTHER_TICKET: &'static str =
        "task ticket belongs to a different scope or has already been joined";
    pub(crate) const CAPACITY: &'static str = "channel capacity must be in 1..4096";
    pub(crate) const TOO_MANY_CHANNELS: &'static str =
        "at most 256 channels may be open in this run";
    pub(crate) const OTHER_SCOPE: &'static str =
        "channel endpoint belongs to a different task scope";
    pub(crate) const OTHER_RECEIVER: &'static str = "channel receiver belongs to another task";
    pub(crate) const OWN_RECEIVER: &'static str =
        "deadline operation requires the scope's own receiver";
    pub(crate) const CONCURRENCY: &'static str = "task concurrency limit must be between 1 and 256";

    /// The second phase of `spawn`: nothing reads the ticket.
    pub(crate) const DETACH: u64 = 1;

    /// The phases of a task group: check the limit, open it with the rights
    /// that were named, and say what to do next.
    pub(crate) const CHECK: u64 = 0;
    pub(crate) const OPEN: u64 = 1;
    pub(crate) const NEXT: u64 = 2;
    /// A group with a deadline looks at it once before it opens.
    pub(crate) const DEADLINE: u64 = 3;
    /// Said before [`Self::OPEN`] if a task of the group can have something to
    /// release when it is cancelled.
    pub(crate) const HOLDS: u64 = 4;
    /// How the body of a bracket ended: with a value, with a failure, or because
    /// it was cancelled.
    pub(crate) const RETURNED: u64 = 0;
    pub(crate) const FAILED: u64 = 1;
    pub(crate) const STOPPED: u64 = 2;
    /// [`Self::NEXT`] for a group whose deadline has passed.
    pub(crate) const LATE: i64 = i64::MIN;

    /// The phases of `drainUntil`: take what is there and count it, say how
    /// many values are left to collect, and say how it ended.
    pub(crate) const DRAIN: u64 = 0;
    pub(crate) const LEFT: u64 = 1;
    pub(crate) const ENDED: u64 = 2;

    /// How an operation with a deadline ended: the sum of these.
    pub(crate) const TIED: u64 = 1;
    pub(crate) const TIMED_OUT: u64 = 2;

    /// The checks of a task operation, in `Site::checks` order. The name of
    /// the operation comes before [`Self::NOT_OWNED`].
    pub(crate) fn task_checks(self) -> &'static [(Class, &'static str)] {
        use Class::{Diagnostic, Precondition, Resource};
        match self {
            Self::Scope => &[
                (Resource, Self::TOO_MANY_ACTIVE),
                (Diagnostic, Self::DEADLOCK),
            ],
            Self::Spawn => &[
                (Precondition, Self::NOT_OWNED),
                (Precondition, Self::UNKNOWN_CAPABILITY),
                (Resource, Self::TOO_DEEP),
                (Resource, Self::TOO_MANY_TASKS),
                (Precondition, Self::RECEIVER_TAKEN),
                (Resource, Self::NO_STACK),
                (Resource, Self::EXHAUSTED),
            ],
            Self::Join => &[
                (Precondition, Self::NOT_OWNED),
                (Precondition, Self::OTHER_TICKET),
                (Diagnostic, Self::DEADLOCK),
            ],
            Self::JoinUntil => &[
                (Precondition, Self::NOT_OWNED),
                (Precondition, Self::OTHER_TICKET),
            ],
            Self::ReceiveUntil | Self::DrainUntil => &[
                (Precondition, Self::NOT_OWNED),
                (Precondition, Self::OWN_RECEIVER),
            ],
            Self::Cancel => &[
                (Precondition, Self::NOT_OWNED),
                (Precondition, Self::OTHER_TICKET),
            ],
            Self::Yield => &[(Resource, Self::TOO_MANY_ACTIVE)],
            Self::Bracket => &[(Diagnostic, Self::DEADLOCK)],
            Self::Channel => &[
                (Precondition, Self::NOT_OWNED),
                (Precondition, Self::CAPACITY),
                (Resource, Self::TOO_MANY_CHANNELS),
            ],
            Self::Send => &[
                (Precondition, Self::OTHER_SCOPE),
                (Diagnostic, Self::DEADLOCK),
            ],
            Self::Receive => &[
                (Precondition, Self::OTHER_SCOPE),
                (Precondition, Self::OTHER_RECEIVER),
                (Diagnostic, Self::DEADLOCK),
            ],
            Self::CloseSend | Self::CloseReceive => &[(Precondition, Self::OTHER_SCOPE)],
            Self::MapConcurrent | Self::MapConcurrentUntil => &[
                (Precondition, Self::CONCURRENCY),
                (Precondition, Self::UNKNOWN_CAPABILITY),
                (Resource, Self::TOO_DEEP),
                (Diagnostic, Self::DEADLOCK),
                (Resource, Self::NO_STACK),
                (Resource, Self::EXHAUSTED),
            ],
            Self::Both | Self::BothUntil => &[
                (Precondition, Self::UNKNOWN_CAPABILITY),
                (Resource, Self::TOO_DEEP),
                (Diagnostic, Self::DEADLOCK),
                (Resource, Self::NO_STACK),
                (Resource, Self::EXHAUSTED),
            ],
            _ => &[],
        }
    }

    /// Whether this operation starts tasks, which need names for their rights.
    pub(crate) fn starts_tasks(self) -> bool {
        self.is_group() || self == Self::Spawn
    }

    /// Whether this operation starts tasks and waits for all of them.
    pub(crate) fn is_group(self) -> bool {
        matches!(
            self,
            Self::MapConcurrent | Self::MapConcurrentUntil | Self::Both | Self::BothUntil
        )
    }

    /// Whether this operation of the scheduler ends at a deadline.
    pub(crate) fn timed(self) -> bool {
        matches!(
            self,
            Self::JoinUntil
                | Self::ReceiveUntil
                | Self::DrainUntil
                | Self::BothUntil
                | Self::MapConcurrentUntil
        )
    }

    fn decode(tag: u8) -> Option<Self> {
        use Op::*;
        [
            PrintOrFail,
            Print,
            PrintError,
            WithFile,
            ReadUpTo,
            ReadBytes,
            TryReadBytes,
            StreamFile,
            TakeUpTo,
            Args,
            Decode,
            Scope,
            Spawn,
            Join,
            Cancel,
            Yield,
            Channel,
            Send,
            Receive,
            CloseSend,
            CloseReceive,
            WallNow,
            MapConcurrent,
            Both,
            ReadText,
            TryReadText,
            PathFromText,
            ReplaceFileAtomic,
            CountWords,
            MonotonicNow,
            Sleep,
            SleepUntil,
            JoinUntil,
            ReceiveUntil,
            DrainUntil,
            BothUntil,
            MapConcurrentUntil,
            NetConnect,
            NetListen,
            NetAccept,
            NetRead,
            NetWrite,
            NetClose,
            HttpReceive,
            HttpRespond,
            NetResolve,
            HttpGet,
            ReadStdin,
            GetEnv,
            WriteText,
            TryWriteText,
            Rename,
            TryRename,
            SystemSeed,
            PathJoin,
            PathDisplay,
            Bracket,
            Outcome,
            Serve,
            RequestStop,
        ]
        .into_iter()
        .find(|&op| op as u8 == tag)
    }

    /// Whether this calls the provider, and lets no other task run before it
    /// returns unless it waits for a socket. A task checks its stack first. A
    /// sleep of a task is not such a call; see [`Self::sleeps`].
    pub(crate) fn single_call(self) -> bool {
        matches!(
            self,
            Self::PrintOrFail
                | Self::Print
                | Self::PrintError
                | Self::ReadBytes
                | Self::TryReadBytes
                | Self::ReadText
                | Self::TryReadText
                | Self::Args
                | Self::ReadStdin
                | Self::GetEnv
                | Self::WriteText
                | Self::TryWriteText
                | Self::Rename
                | Self::TryRename
                | Self::SystemSeed
                | Self::PathJoin
                | Self::PathDisplay
                | Self::Decode
                | Self::PathFromText
                | Self::ReplaceFileAtomic
                | Self::WithFile
                | Self::ReadUpTo
                | Self::StreamFile
                | Self::TakeUpTo
                | Self::CountWords
                | Self::WallNow
                | Self::MonotonicNow
        ) || self.uses_socket()
    }

    pub(crate) fn uses_socket(self) -> bool {
        matches!(
            self,
            Self::NetConnect
                | Self::NetListen
                | Self::NetAccept
                | Self::NetRead
                | Self::NetWrite
                | Self::NetClose
                | Self::HttpReceive
                | Self::HttpRespond
                | Self::NetResolve
                | Self::HttpGet
        )
    }

    /// Whether other tasks can run before this ends. A started task cannot do
    /// that inside its own `withFile`.
    #[allow(dead_code)] // Only the compiler asks.
    pub(crate) fn waits(self) -> bool {
        let joins = matches!(self, Self::Join | Self::JoinUntil | Self::Yield);
        let channel = matches!(
            self,
            Self::Send | Self::Receive | Self::ReceiveUntil | Self::DrainUntil
        );
        joins || channel || self.is_group() || self.sleeps() || self.uses_socket()
    }

    /// Whether a helper runs this without the provider.
    #[allow(dead_code)] // Only the compiler asks.
    pub(crate) fn loops(self) -> bool {
        matches!(self, Self::Serve | Self::RequestStop)
    }

    /// Whether a request to stop the program ends this operation while it waits.
    /// See `NetworkOp::receives`.
    pub(crate) fn receives(self) -> bool {
        matches!(
            self,
            Self::NetAccept | Self::NetRead | Self::HttpReceive | Self::HttpGet
        )
    }

    pub(crate) fn sleeps(self) -> bool {
        matches!(self, Self::Sleep | Self::SleepUntil)
    }

    /// Whether this step can wait for the timer of a task, and has no place
    /// among its own checks for a failure of the clock.
    pub(crate) fn needs_clock_faults(self) -> bool {
        matches!(
            self,
            Self::Scope
                | Self::Join
                | Self::Yield
                | Self::Send
                | Self::Receive
                | Self::MapConcurrent
                | Self::Both
                | Self::Sleep
        ) || self.timed()
            || self.uses_socket()
    }

    /// Whether a program with these operations can read the clock while it waits
    /// for tasks: some task or owner of a scope can sleep or wait for a socket,
    /// or has a deadline.
    pub(crate) fn tasks_sleep(all: impl Iterator<Item = Self> + Clone) -> bool {
        all.clone()
            .any(|op| op.sleeps() || op.timed() || op.uses_socket())
            && all.clone().any(|op| !op.task_checks().is_empty())
    }

    /// Whether the first argument names a file.
    pub(crate) fn takes_name(self) -> bool {
        matches!(
            self,
            Self::WithFile
                | Self::ReadBytes
                | Self::TryReadBytes
                | Self::ReadText
                | Self::TryReadText
                | Self::StreamFile
                | Self::ReplaceFileAtomic
                | Self::WriteText
                | Self::TryWriteText
        ) || self.takes_two_names()
    }

    /// Whether the second argument names a file too.
    pub(crate) fn takes_two_names(self) -> bool {
        matches!(self, Self::Rename | Self::TryRename)
    }

    /// Whether an I/O error stops the program, and is not a value of it.
    pub(crate) fn aborts(self) -> bool {
        matches!(
            self,
            Self::PrintOrFail
                | Self::ReadBytes
                | Self::ReadText
                | Self::WriteText
                | Self::Rename
                | Self::WallNow
                | Self::MonotonicNow
                | Self::Sleep
                | Self::SleepUntil
        )
    }

    /// The grant this operation needs, if it can dispatch an effect.
    pub(crate) fn binding(self) -> u16 {
        match self {
            Self::PrintOrFail | Self::Print => STDOUT,
            Self::PrintError => STDERR,
            Self::WithFile
            | Self::ReadUpTo
            | Self::ReadBytes
            | Self::TryReadBytes
            | Self::ReadText
            | Self::TryReadText
            | Self::StreamFile
            | Self::ReplaceFileAtomic
            | Self::WriteText
            | Self::TryWriteText
            | Self::Rename
            | Self::TryRename => FILES,
            Self::Args => ARGS,
            Self::ReadStdin => STDIN,
            Self::GetEnv => ENV,
            Self::SystemSeed => RANDOM,
            Self::WallNow => WALL,
            Self::MonotonicNow => MONOTONIC,
            Self::Sleep | Self::SleepUntil => TIMER,
            op if op.timed() => TIMER,
            op if op.uses_socket() => NETWORK,
            _ => 0,
        }
    }

    /// The capability a dispatch exercises, as the dependency inventory names it.
    pub(crate) fn effect(self) -> Option<&'static str> {
        Some(match self {
            Self::PrintOrFail | Self::Print => "io.stdout",
            Self::PrintError => "io.stderr",
            Self::WithFile | Self::ReadUpTo | Self::StreamFile => "fs.readFile",
            Self::ReadBytes | Self::TryReadBytes | Self::ReadText | Self::TryReadText => "fs.read",
            Self::ReplaceFileAtomic => "fs.replace_atomic",
            Self::Args => "cli.args",
            Self::ReadStdin => "io.stdin",
            Self::GetEnv => "env.get",
            Self::SystemSeed => "random.system",
            Self::WriteText | Self::TryWriteText => "fs.write",
            Self::Rename | Self::TryRename => "fs.rename",
            Self::WallNow => "time.wall",
            Self::MonotonicNow => "time.monotonic",
            Self::Sleep | Self::SleepUntil => "time.timer",
            op if op.timed() => "time.timer",
            Self::NetConnect | Self::HttpGet => "net.connect",
            Self::NetResolve => "net.resolve",
            Self::NetListen | Self::NetAccept => "net.listen",
            op if op.uses_socket() => "net.stream",
            _ => return None,
        })
    }

    /// The capabilities this operation can use, that of the call first. The
    /// others are checked when it comes to that.
    pub(crate) fn effects(self) -> impl Iterator<Item = &'static str> {
        let more = (self == Self::HttpGet).then_some("net.resolve");
        self.effect().into_iter().chain(more)
    }

    /// Names of this operation's I/O diagnostics, in `Site::io` order.
    pub(crate) fn io(self) -> &'static [&'static str] {
        match self {
            Self::PrintOrFail
            | Self::Print
            | Self::PrintError
            | Self::ReadUpTo
            | Self::ReadBytes
            | Self::TryReadBytes
            | Self::ReadText
            | Self::TryReadText
            | Self::ReplaceFileAtomic
            | Self::Args
            | Self::ReadStdin
            | Self::GetEnv
            | Self::WriteText
            | Self::TryWriteText
            | Self::Rename
            | Self::TryRename
            | Self::SystemSeed
            | Self::PathJoin
            | Self::Decode
            | Self::WallNow
            | Self::MonotonicNow
            | Self::Sleep
            | Self::SleepUntil
            | Self::CountWords => &[""],
            Self::WithFile => &["acquire", "join", "release"],
            Self::StreamFile => &["acquire", "read", "join", "release"],
            op if op.timed() || op.uses_socket() => &[""],
            _ => &[],
        }
    }

    /// Number of static argument or move diagnostics in `Site::checks`.
    pub(crate) fn checks(self) -> usize {
        match self {
            Self::ReadUpTo
            | Self::StreamFile
            | Self::TakeUpTo
            | Self::CountWords
            | Self::WallNow
            | Self::Sleep => 1,
            // In the order of `monotonic_clock::Fault`.
            Self::MonotonicNow | Self::SleepUntil => 2,
            _ => self.task_checks().len(),
        }
    }
}

pub(crate) struct Site<'a> {
    pub(crate) op: Op,
    pub(crate) failure: usize,
    /// Lexical file scope of `withFile` and `readUpTo`.
    pub(crate) scope: usize,
    /// Whether the name of the file is a Path, which has a text form of its
    /// own, and not a String. The second bit is for a second name.
    pub(crate) paths: u8,
    pub(crate) io: Vec<Template<'a>>,
    pub(crate) checks: Vec<Diagnostic<'a>>,
    /// [`Op::NO_ROOM`], if a spawned task may run this provider call.
    pub(crate) no_room: Option<Diagnostic<'a>>,
    /// Failures of the clock while this step waits, in the order of
    /// `monotonic_clock::Fault`, if [`Op::tasks_sleep`]. A `sleepUntil` has
    /// them in `checks`.
    pub(crate) clock: Vec<Diagnostic<'a>>,
}

/// The chunk size of a file stream, if `streamFile` accepts it.
pub(crate) fn chunk_size(word: u64) -> Option<u64> {
    (1..=i64::MAX as u64).contains(&word).then_some(word)
}

/// The step that made a stream, and its chunk size, from the words that a
/// module passes. The compiler refuses a source that uses a stream twice; this
/// guards against a malformed module.
pub(crate) fn stream_words<'a, 'b>(
    sites: &'b [Option<Site<'a>>],
    [count, made]: [u64; 2],
) -> Option<(usize, &'b Site<'a>, u64)> {
    let index = usize::try_from(made).ok()?;
    let site = sites.get(index)?.as_ref()?;
    (site.op == Op::StreamFile).then_some((index, site, chunk_size(count)?))
}

/// How the launcher reports an error that the entry returns.
pub(crate) enum EntryError<'a> {
    /// No I/O error needs a report of its own.
    Plain,
    /// The error is an I/O error.
    Io(Template<'a>),
    /// The error is an error set. If the member it holds has one I/O error,
    /// the report also names where that came from.
    Wrapped,
}

/// The exact file keys that one package may read and write.
pub(crate) struct Keys<'a> {
    pub(crate) reads: Vec<&'a [u8]>,
    pub(crate) writes: Vec<&'a [u8]>,
}

pub(crate) struct Provider<'a> {
    pub(crate) allowed: u16,
    /// The file keys of every reachable package ceiling.
    pub(crate) packages: Vec<Keys<'a>>,
    /// The grants that some site needs.
    pub(crate) needed: u16,
    /// Each needed provider, in the order of the steps that first need them, and
    /// what preflight reports without it. As in `tessera run`, the first one that
    /// the launch does not bind is reported.
    pub(crate) preflight: Vec<(u16, Diagnostic<'a>)>,
    pub(crate) entry_error: EntryError<'a>,
    pub(crate) sites: Vec<Option<Site<'a>>>,
    /// Every capability that a task may be given, if some step spawns one.
    pub(crate) capabilities: Vec<&'a str>,
    /// The names that each package grants, if the program reads the environment:
    /// `=A=B=` and a NUL for each package. No name that a launch can grant has
    /// either of them.
    pub(crate) env: &'a str,
    /// The sockets that each package may use, if the program uses any.
    pub(crate) network: Option<&'a [u8]>,
}

fn diagnostic<'a>(cursor: &mut Cursor<'a>) -> Option<Diagnostic<'a>> {
    let pair = (cursor.text()?, cursor.text()?);
    (pair.0.is_empty() == pair.1.is_empty()).then_some(pair)
}

fn template<'a>(cursor: &mut Cursor<'a>) -> Option<Template<'a>> {
    let mut text = || cursor.text();
    let template = Template {
        message: [text()?, text()?],
        json: [text()?, text()?],
    };
    (template.json[0].starts_with('{') && template.json[1].ends_with('}')).then_some(template)
}

impl<'a> Provider<'a> {
    /// The effects that some site can dispatch, in a fixed order.
    pub(crate) fn effects(&self) -> Vec<&'static str> {
        [
            "io.stdout",
            "io.stderr",
            "fs.read",
            "fs.readFile",
            "fs.write",
            "fs.rename",
            "fs.replace_atomic",
            "cli.args",
            "io.stdin",
            "env.get",
            "random.system",
            "time.wall",
            "time.monotonic",
            "time.timer",
            "net.connect",
            "net.resolve",
            "net.listen",
            "net.stream",
        ]
        .into_iter()
        .filter(|&name| {
            let mut sites = self.sites.iter().flatten();
            sites.any(|site| site.op.effects().any(|effect| effect == name))
        })
        .collect()
    }

    pub(crate) fn decode(bytes: &'a [u8], slots: usize, failure_sites: usize) -> Option<Self> {
        let mut cursor = Cursor(bytes);
        let mut grants = || Some(u16::from_le_bytes([cursor.byte()?, cursor.byte()?]));
        let allowed = grants()?;
        if allowed & !(STDOUT | STDERR | ARGS | CLOCKS | STDIN | RANDOM) != 0 {
            return None;
        }
        let mut packages = Vec::new();
        for _ in 0..cursor.number()? {
            let mut keys = || {
                let mut keys = Vec::new();
                for _ in 0..cursor.number()? {
                    let len = cursor.number()?;
                    keys.push(cursor.take(len)?);
                }
                Some(keys)
            };
            packages.push(Keys {
                reads: keys()?,
                writes: keys()?,
            });
        }
        let mut preflight = Vec::new();
        let mut needed = 0;
        for _ in 0..cursor.byte()? {
            let provider = u16::from_le_bytes([cursor.byte()?, cursor.byte()?]);
            if needed & provider != 0 {
                return None;
            }
            needed |= provider;
            let report = diagnostic(&mut cursor).filter(|report| !report.0.is_empty())?;
            preflight.push((provider, report));
        }
        let entry_error = match cursor.byte()? {
            0 => EntryError::Plain,
            1 => EntryError::Io(template(&mut cursor)?),
            2 => EntryError::Wrapped,
            _ => return None,
        };
        let mut sites = Vec::new();
        for _ in 1..slots {
            let tag = cursor.byte()?;
            if tag == 0 {
                sites.push(None);
                continue;
            }
            let op = Op::decode(tag)?;
            let failure = cursor.number()?;
            if failure >= failure_sites {
                return None;
            }
            let scope = cursor.number()?;
            let paths = match (op.takes_name(), op.takes_two_names()) {
                (false, _) => 0,
                (true, two) => cursor.byte().filter(|&paths| paths < 2 << u8::from(two))?,
            };
            let mut io = Vec::new();
            for _ in op.io() {
                io.push(template(&mut cursor)?);
            }
            let mut checks = Vec::new();
            for _ in 0..op.checks() {
                checks.push(diagnostic(&mut cursor).filter(|check| !check.0.is_empty())?);
            }
            sites.push(Some(Site {
                op,
                failure,
                scope,
                paths,
                io,
                checks,
                no_room: None,
                clock: Vec::new(),
            }));
        }
        let present = sites.iter().flatten();
        // The list names the provider of all clocks, and a step its own clock.
        let used = present.fold(0, |all, site: &Site<'_>| all | site.op.binding());
        let clocks = if used & CLOCKS != 0 { CLOCKS } else { 0 };
        if needed != used | clocks {
            return None;
        }
        let mut capabilities = Vec::new();
        let mut present = sites.iter().flatten();
        if present.any(|site: &Site<'_>| site.op.starts_tasks()) {
            for _ in 0..cursor.number()? {
                capabilities.push(cursor.text()?);
            }
            // One bit of a task's rights stands for each.
            if capabilities.len() > 64 {
                return None;
            }
            let sites = sites.iter_mut().flatten();
            for site in sites.filter(|site| site.op.single_call()) {
                site.no_room = Some(diagnostic(&mut cursor).filter(|check| !check.0.is_empty())?);
            }
        }
        if Op::tasks_sleep(sites.iter().flatten().map(|site| site.op)) {
            let sites = sites.iter_mut().flatten();
            for site in sites.filter(|site| site.op.needs_clock_faults()) {
                for _ in 0..2 {
                    let fault = diagnostic(&mut cursor).filter(|fault| !fault.0.is_empty())?;
                    site.clock.push(fault);
                }
            }
        }
        let env = if needed & ENV != 0 {
            cursor.text()?
        } else {
            ""
        };
        let network = (needed & NETWORK != 0).then(|| std::mem::take(&mut cursor.0));
        cursor.0.is_empty().then_some(Self {
            allowed,
            packages,
            needed,
            preflight,
            entry_error,
            sites,
            capabilities,
            env,
            network,
        })
    }
}
