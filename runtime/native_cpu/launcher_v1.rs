//! Precompiled x86-64 GNU/Linux launcher for the private native CPU ABI.
//! Build as a static library at distribution time, then extract its `main`
//! closure into the relocatable launcher object (see launcher-v1.md).
#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "launcher_array_wire.rs"]
mod array_wire;
#[path = "launcher_arrays.rs"]
mod arrays;
#[cfg(any(not(feature = "ordered-provider"), feature = "regex"))]
#[path = "launcher_bench.rs"]
mod bench;
#[cfg_attr(not(feature = "ordered-provider"), allow(dead_code))]
mod bytes_v1;
mod digest_v1;
#[cfg(feature = "ordered-provider")]
#[path = "effects_v1.rs"]
mod effects;
#[path = "launcher_flat.rs"]
mod flat;
#[path = "launcher_flat_wire.rs"]
mod flat_wire;
// The shared filesystem sources import their host interface by this path.
#[cfg(feature = "ordered-provider")]
mod io_errors;
#[cfg(feature = "ordered-provider")]
#[path = "launcher_files.rs"]
mod modules;
#[cfg(feature = "ordered-network")]
#[path = "launcher_network.rs"]
mod network;
#[cfg(all(feature = "ordered-provider", not(feature = "ordered-network")))]
#[path = "launcher_no_network.rs"]
mod network;
#[cfg(feature = "ordered-provider")]
#[path = "../../src/modules/poll.rs"]
mod poll;
#[cfg(feature = "ordered-provider")]
#[path = "launcher_provider.rs"]
mod provider;
mod random_v1;
mod recursion_v1;
#[cfg(feature = "regex")]
mod regex_v1;
#[path = "launcher_lifetimes.rs"]
mod lifetimes;
mod rows_v1;
mod schema_v1;
mod sequence_i64_v1;
mod sorted_v1;
mod timestamps_v1;
/// The reference count of the shared JSON sources. No call keeps a value.
mod shared {
    pub(crate) use std::rc::Rc as Arc;
}
// The provider build retains the snapshot ABI symbols but refuses capture.
#[cfg_attr(feature = "ordered-provider", allow(dead_code))]
#[path = "launcher_snapshot.rs"]
mod snapshot;
mod tokens_v1;
#[path = "utf8_v1.rs"]
mod utf8_v1;
use utf8_v1 as utf8;
#[path = "unicode_v1.rs"]
mod unicode;
mod warnings_v1;
#[path = "launcher_wire.rs"]
mod wire;
#[cfg(feature = "ordered-provider")]
#[path = "launcher_words.rs"]
mod words;
#[cfg(feature = "ordered-provider")]
use effects::wire as effects_wire;
#[cfg(feature = "ordered-provider")]
#[path = "provider_wire.rs"]
mod provider_wire;
/// Only `stop` may name this, and the helpers of standard input.
#[cfg(feature = "ordered-provider")]
#[path = "../../src/modules/stop.rs"]
#[allow(unused_imports)] // Ordinary builds take `hold` and `serve` from there.
mod signals;
#[cfg(feature = "ordered-provider")]
#[path = "stdio_v1.rs"]
mod stdio;
#[cfg(feature = "ordered-provider")]
#[path = "launcher_stop.rs"]
mod stop;
#[cfg(feature = "ordered-provider")]
#[path = "../../src/modules/stop_request.rs"]
mod stop_request;

use std::{
    ffi::{CStr, c_char, c_int},
    fmt::Write as _,
    fs,
    io::{self, Write},
    ptr, slice,
};
use wire::{Kind, MAX_METADATA_BYTES, Metadata};

unsafe extern "C" {
    // These symbols come from the compiler-produced metadata object.
    static tessera_launcher_metadata_v1: u8;
    static tessera_launcher_metadata_size_v1: u64;
    static tessera_launcher_parts_v1: i32;
    fn tessera_launcher_entry_v1(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
}

/// Names that the shared network sources import from their crate.
#[cfg(feature = "ordered-network")]
mod task {
    pub(crate) use crate::provider::TaskPath as Path;
}
/// Never made: comparing two times of the packaged clock cannot fail.
#[cfg(feature = "ordered-network")]
enum ExecutionFailure {}

struct Failure<'a> {
    class: &'static str,
    operation: Option<&'a str>,
    message: String,
    declaration: &'a str,
    call: &'a str,
    related: &'a str,
    counts: Option<(&'static str, usize, usize)>,
    target: Option<&'static str>,
}

impl<'a> Failure<'a> {
    fn new(class: &'static str, operation: &'a str, message: impl Into<String>) -> Self {
        Self {
            class,
            operation: Some(operation),
            message: message.into(),
            declaration: "",
            call: "",
            related: "",
            counts: None,
            target: None,
        }
    }

    fn diagnostic(message: impl Into<String>) -> Self {
        Self {
            operation: None,
            ..Self::new("diagnostic", "", message)
        }
    }

    fn resource(
        operation: &'static str,
        unit: &'static str,
        observed: usize,
        permitted: usize,
    ) -> Self {
        Self {
            counts: Some((unit, observed, permitted)),
            ..Self::new(
                "resource_limit",
                operation,
                format!("{unit} limit exceeded: requested {observed}, permitted {permitted}"),
            )
        }
    }

    fn internal(message: &'static str) -> Self {
        Self::new("host_abort", "native launcher", message)
    }

    fn unsupported(operation: &'a str, target: &'static str, message: impl Into<String>) -> Self {
        Self {
            target: Some(target),
            ..Self::new("unsupported_target", operation, message)
        }
    }

    fn json(&self) -> String {
        // Match the ordinary CLI's key ordering for these fields. Compiler
        // failures already arrive serialized with arbitrary provenance.
        let mut out = String::from("{");
        if !self.call.is_empty() {
            write!(out, "\"call\":{},", self.call).unwrap();
        }
        write!(out, "\"class\":\"{}\"", self.class).unwrap();
        if let Some((unit, observed, permitted)) = self.counts {
            write!(out, ",\"counts\":{{\"observed\":{observed},\"permitted\":{permitted},\"unit\":\"{unit}\"}}").unwrap();
        }
        if !self.declaration.is_empty() {
            write!(out, ",\"declaration\":{}", self.declaration).unwrap();
        }
        out.push_str(",\"message\":");
        json_string(&mut out, &self.message);
        if let Some(operation) = self.operation {
            out.push_str(",\"operation\":");
            json_string(&mut out, operation);
        }
        if !self.related.is_empty() {
            write!(out, ",\"related\":{}", self.related).unwrap();
        }
        if let Some(target) = self.target {
            write!(out, ",\"target\":\"{target}\"").unwrap();
        }
        out.push('}');
        out
    }
}

fn json_string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", u32::from(c)).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"');
}

enum Rejection<'a> {
    Runtime(Failure<'a>),
    Static { message: &'a str, json: &'a str },
    Formatted { message: String, json: String },
}

impl<'a> From<Failure<'a>> for Rejection<'a> {
    fn from(failure: Failure<'a>) -> Self {
        Self::Runtime(failure)
    }
}

#[derive(Default)]
struct Options<'a> {
    json: bool,
    input: Option<&'a str>,
    memory: Option<usize>,
    work: Option<usize>,
    termination: bool,
    dims: Option<&'a str>,
    snapshot: Option<&'a str>,
    #[cfg(feature = "ordered-provider")]
    grants: provider::Grants<'a>,
}

impl Options<'_> {
    fn limited(&self) -> bool {
        self.memory.is_some() || self.work.is_some() || self.termination
    }
}

fn options<'a>(args: &[&'a CStr], options: &mut Options<'a>) -> Result<(), Failure<'static>> {
    #[cfg(feature = "ordered-provider")]
    let (args, words) = provider::Grants::words(args);
    #[cfg(feature = "ordered-provider")]
    let (files, args) = provider::Grants::split(args);
    // The stock CLI diagnoses invalid argument encoding before looking for --json.
    if args.iter().any(|arg| arg.to_str().is_err()) {
        return Err(Failure::diagnostic(
            "Tessera command arguments must be Unicode text",
        ));
    }
    options.json = args.iter().any(|arg| arg.to_bytes() == b"--json");
    #[cfg(feature = "ordered-provider")]
    options.grants.bind_files(&files)?;
    #[cfg(feature = "ordered-provider")]
    let mut grant_args = false;
    let mut seen_json = false;
    let mut args = args.iter().map(|arg| arg.to_str().unwrap());
    while let Some(arg) = args.next() {
        if arg == "--json" && !std::mem::replace(&mut seen_json, true) {
            continue;
        }
        #[cfg(feature = "ordered-provider")]
        {
            let flag = match arg {
                "--stdout" => provider_wire::STDOUT,
                "--stderr" => provider_wire::STDERR,
                "--clock-wall" => provider_wire::WALL,
                "--clock-monotonic" => provider_wire::MONOTONIC,
                "--timer" => provider_wire::TIMER,
                "--stdin" => provider_wire::STDIN,
                _ => 0,
            };
            let mut repeated = options.grants.flags & flag != 0;
            options.grants.flags |= flag;
            let name = arg.strip_prefix("--env=");
            if let Some(name) = name {
                if name.is_empty() || name.contains('=') {
                    return Err(Failure::diagnostic(
                        "--env=NAME requires a valid environment name",
                    ));
                }
                repeated = provider::names(&options.grants.env, name);
                if options.grants.env.is_empty() {
                    options.grants.env.push('=');
                }
                options.grants.env.push_str(name);
                options.grants.env.push('=');
            }
            if repeated {
                return Err(Failure::diagnostic(format!("duplicate flag {arg}")));
            }
            if flag != 0 || name.is_some() {
                continue;
            }
        }
        #[cfg(feature = "ordered-provider")]
        if arg == "--args" {
            if std::mem::replace(&mut grant_args, true) {
                return Err(Failure::diagnostic("duplicate flag --args"));
            }
            continue;
        }
        if arg == "--dims" {
            let dims = args
                .next()
                .ok_or_else(|| Failure::diagnostic("expected --dims m=2,n=3"))?;
            if options.dims.replace(dims).is_some() {
                return Err(Failure::diagnostic("duplicate flag --dims"));
            }
            continue;
        }
        if arg == "--snapshot" {
            let path = args
                .next()
                .filter(|path| !path.is_empty() && !path.starts_with("--"))
                .ok_or_else(|| Failure::diagnostic("expected --snapshot FILE"))?;
            if options.snapshot.replace(path).is_some() {
                return Err(Failure::diagnostic("duplicate flag --snapshot"));
            }
            continue;
        }
        if arg == "--require-termination" {
            if std::mem::replace(&mut options.termination, true) {
                return Err(Failure::diagnostic(format!("duplicate flag {arg}")));
            }
            continue;
        }
        if matches!(arg, "--max-work" | "--max-memory") {
            return Err(Failure::diagnostic(format!(
                "use {arg}=N (a nonnegative integer)"
            )));
        }
        if let Some((key @ ("--max-work" | "--max-memory"), value)) = arg.split_once('=') {
            let limit = value.parse::<usize>().map_err(|_| {
                Failure::diagnostic(format!("{key} requires a nonnegative integer"))
            })?;
            let slot = if key == "--max-memory" {
                &mut options.memory
            } else {
                &mut options.work
            };
            if slot.replace(limit).is_some() {
                return Err(Failure::diagnostic(format!("duplicate flag {key}")));
            }
            continue;
        }
        if arg.starts_with("--") || options.input.replace(arg).is_some() {
            return Err(Failure::diagnostic(if cfg!(feature = "ordered-network") {
                "native launcher expects [INPUT|-] [--fs-root=DIR [--read=NAME]... [--write=NAME]...] [--stdin] [--stdout] [--stderr] [--env=NAME]... [--clock-monotonic] [--clock-wall] [--timer] [--args] [--json] [--network] [--net-listen=ADDR]... [--net-connect=tcp,IP,ADDR]... [-- WORD...]"
            } else if cfg!(feature = "ordered-provider") {
                "native launcher expects [INPUT|-] [--fs-root=DIR [--read=NAME]... [--write=NAME]...] [--stdin] [--stdout] [--stderr] [--env=NAME]... [--clock-monotonic] [--clock-wall] [--timer] [--args] [--json] [-- WORD...]"
            } else {
                "native launcher expects [INPUT|-] [--dims NAME=N] [--max-memory=N] [--json]"
            }));
        }
    }
    #[cfg(feature = "ordered-provider")]
    if grant_args {
        options.grants.args = Some(words);
    } else if !words.is_empty() {
        return Err(Failure::diagnostic(
            "application arguments after -- require --args",
        ));
    }
    Ok(())
}

/// The input of a program, for its second run. A real version keeps the text
/// where it is; this copy is what the prototype pays more.
static INPUT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn read_input(path: &str) -> Result<String, Failure<'static>> {
    let raw = if path == "-" {
        io::read_to_string(io::stdin().lock())
    } else {
        fs::read_to_string(path)
    }
    .map_err(|error| Failure::diagnostic(format!("input {path}: {error}")))?;
    let _ = INPUT.set(raw.clone());
    Ok(raw)
}

/// Prototype for bn-ox7c5, never to merge: after the limit error, run the
/// program again with the evaluator at the end of this file. Returns if there
/// is none.
#[cold]
fn wide_run(rejection: &Rejection<'_>, json: bool) {
    use std::os::{fd::{AsRawFd, FromRawFd}, unix::process::CommandExt};
    let message = match rejection {
        Rejection::Runtime(failure) => failure.message.as_str(),
        Rejection::Static { message, .. } => message,
        Rejection::Formatted { message, .. } => message.as_str(),
    };
    let Some(raw) = INPUT.get().filter(|_| message.contains("more than 64 bits, the limit of native")) else {
        return;
    };
    unsafe extern "C" {
        fn memfd_create(name: *const c_char, flags: u32) -> c_int;
    }
    let attempt = || -> Option<std::convert::Infallible> {
        let data = fs::read("/proc/self/exe").ok()?;
        let head = data.strip_suffix(b"TESSWIDE")?;
        let (head, text) = head.split_last_chunk::<8>()?;
        let (head, code) = head.split_last_chunk::<8>()?;
        let (head, source) = head.split_at_checked(head.len() - u64::from_le_bytes(*text) as usize)?;
        let (_, code) = head.split_at_checked(head.len() - u64::from_le_bytes(*code) as usize)?;
        let file = |bytes: &[u8]| {
            use std::io::Seek;
            // SAFETY: the name is a C string and the descriptor is new.
            let mut file = unsafe { fs::File::from_raw_fd(memfd_create(c"wide".as_ptr(), 0)) };
            file.write_all(bytes).ok()?;
            file.rewind().ok()?;
            Some(file)
        };
        let (code, source, input) = (file(code)?, file(source)?, file(raw.as_bytes())?);
        let path = |file: &fs::File| format!("/proc/self/fd/{}", file.as_raw_fd());
        let mut command = std::process::Command::new(path(&code));
        command.arg(path(&source)).stdin(input);
        if json {
            command.arg("--json");
        }
        let _ = command.exec();
        None
    };
    attempt();
}

/// Whether a word is a whole number, however large.
fn whole_number(word: &str) -> bool {
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit())
}

fn parse(kind: Kind, word: &str) -> Result<u64, String> {
    let expected = || {
        if kind == Kind::I64 && whole_number(word) {
            return format!("expected a whole number of at most 64 bits, got '{word}'");
        }
        format!("expected {}, got '{word}'", kind.stock_name())
    };
    match kind {
        Kind::I64 => Ok(word.parse::<i64>().map_err(|_| expected())? as u64),
        Kind::Bool => Ok(u64::from(word.parse::<bool>().map_err(|_| expected())?)),
        Kind::F32 => {
            let value: f32 = word.parse().map_err(|_| expected())?;
            value
                .is_finite()
                .then(|| u64::from(value.to_bits()))
                .ok_or_else(|| "non-finite F32 value".into())
        }
        Kind::F64 => {
            let value: f64 = word.parse().map_err(|_| expected())?;
            value
                .is_finite()
                .then(|| value.to_bits())
                .ok_or_else(|| "non-finite F64 value".into())
        }
        Kind::String => Err(expected()),
    }
}

fn format_result(kind: Kind, bits: u64) -> Option<String> {
    Some(match kind {
        Kind::I64 => (bits as i64).to_string(),
        Kind::Bool if bits <= 1 => (bits == 1).to_string(),
        Kind::F32 => {
            let value = f32::from_bits(u32::try_from(bits).ok()?);
            return value.is_finite().then(|| value.to_string());
        }
        Kind::F64 => {
            let value = f64::from_bits(bits);
            return value.is_finite().then(|| value.to_string());
        }
        _ => return None,
    })
}

fn metadata() -> Result<&'static [u8], Failure<'static>> {
    // SAFETY: both symbols are emitted together by the trusted compiler. The
    // declared size addresses the complete read-only metadata allocation.
    let len = unsafe { tessera_launcher_metadata_size_v1 } as usize;
    if len > MAX_METADATA_BYTES {
        return Err(Failure::internal(
            "native launcher metadata exceeds its size limit",
        ));
    }
    Ok(unsafe { slice::from_raw_parts(&raw const tessera_launcher_metadata_v1, len) })
}

type Outcome = Result<String, Rejection<'static>>;

/// What a form gets, and where it leaves its result.
struct Call<'a> {
    metadata: &'static [u8],
    options: Options<'a>,
    outcome: Option<Outcome>,
}

/// Each form is its tag and a jump. The tag is code, not data, so that a
/// linker keeps or drops it together with the form.
macro_rules! forms {
    ($($name:ident $form:ident $run:path;)*) => {$(
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        extern "C" fn $name(call: &mut Call<'_>) {
            extern "C" fn start(call: &mut Call<'_>) {
                let options = std::mem::take(&mut call.options);
                call.outcome = Some($run(call.metadata, options));
            }
            std::arch::naked_asm!(
                ".quad {tag}",
                "jmp {start}",
                tag = const wire::Form::$form.tag(),
                start = sym start,
            )
        }
    )*};
}
forms! {
    tessera_launcher_form_scalar_v1 Scalar scalar_form;
    tessera_launcher_form_arrays_v1 Arrays arrays_form;
    tessera_launcher_form_flat_v1 Flat flat_form;
}
#[cfg(any(not(feature = "ordered-provider"), feature = "regex"))]
forms! {
    tessera_launcher_form_bench_v1 Bench bench::form;
}
#[cfg(feature = "ordered-provider")]
forms! {
    tessera_launcher_form_flat_stop_v1 FlatStop flat_stop_form;
}

type Start = extern "C" fn(&mut Call<'_>);

/// The code of the form that the program names, if it is the one that its
/// metadata needs. No other code of a launcher may refer to a form.
fn named(form: wire::Form) -> Option<Start> {
    let parts = &raw const tessera_launcher_parts_v1;
    // SAFETY: the linker fills in the distance to a function of this program.
    // The tag is only at the start of a form, and its code follows it.
    unsafe {
        let distance = parts.read();
        let start = parts.cast::<u8>().wrapping_offset(distance as isize);
        if distance == 0 || start.cast::<u64>().read_unaligned() != form.tag() {
            return None;
        }
        let code = start.wrapping_add(size_of::<u64>());
        Some(std::mem::transmute::<*const u8, Start>(code))
    }
}

fn invalid() -> Failure<'static> {
    Failure::internal("invalid native launcher metadata")
}

fn run(options: Options<'_>) -> Outcome {
    let whole = metadata()?;
    let (warnings, metadata) = wire::split_warnings(whole).ok_or_else(invalid)?;
    let form = wire::Form::of(metadata).ok_or_else(invalid)?;
    let start = named(form).ok_or_else(|| {
        Failure::internal("the program does not name the launcher form that its metadata needs")
    })?;
    let mut call = Call {
        metadata,
        options,
        outcome: None,
    };
    start(&mut call);
    let output = call
        .outcome
        .unwrap_or_else(|| Err(Failure::internal("a launcher form left no result").into()))?;
    warnings_v1::publish(warnings);
    Ok(output)
}

fn arrays_form(bytes: &'static [u8], options: Options<'_>) -> Outcome {
    if options.snapshot.is_some() {
        return Err(snapshot_unavailable().into());
    }
    arrays::run(
        array_wire::Array::decode(bytes).ok_or_else(invalid)?,
        options,
    )
}

fn flat_form(bytes: &'static [u8], options: Options<'_>) -> Outcome {
    flat_with(bytes, options, None)
}

/// The same, but signals can cancel the program.
#[cfg(feature = "ordered-provider")]
fn flat_stop_form(bytes: &'static [u8], options: Options<'_>) -> Outcome {
    flat_with(bytes, options, Some(stop::install))
}

/// `install` runs after the launch has been checked and before any input is
/// read, as in `tessera run`.
fn flat_with(
    bytes: &'static [u8],
    options: Options<'_>,
    install: Option<fn() -> io::Result<()>>,
) -> Outcome {
    let flat = |bytes| flat_wire::Metadata::decode(bytes).ok_or_else(invalid);
    #[cfg(feature = "ordered-provider")]
    if let Some((slots, provider, bytes)) = wire::split_provider(bytes) {
        let metadata = flat(bytes)?;
        let sites = metadata.site_count();
        let mut invocation = provider::Invocation::prepare(
            provider,
            slots,
            sites,
            &options,
            !metadata.params.is_empty(),
        )?;
        if let Some(install) = install {
            let failed =
                |error: io::Error| Failure::new("host_operation", "signals", error.to_string());
            install().map_err(failed)?;
        }
        return flat::run(metadata, options, Some(&mut *invocation));
    }
    let metadata = flat(bytes)?;
    if install.is_some() || metadata.needs_host() != [false; 2] {
        return Err(invalid().into());
    }
    flat::run(metadata, options, None)
}

fn scalar_form(bytes: &'static [u8], options: Options<'_>) -> Outcome {
    let metadata = Metadata::decode(bytes).ok_or_else(invalid)?;
    let snapshot = options
        .snapshot
        .map(|path| {
            metadata
                .snapshot_map
                .map(|map| (path, map))
                .ok_or_else(snapshot_unavailable)
        })
        .transpose()?;
    if options.dims.is_some() {
        return Err(if options.limited() {
            Failure::unsupported(
                "run",
                "array",
                "execution contracts require a scalar entry without --dims",
            )
        } else {
            Failure::diagnostic("--dims requires an array signature")
        }
        .into());
    }
    if options.work.is_some() || options.termination {
        let option = if options.work.is_some() {
            "--max-work"
        } else {
            "--require-termination"
        };
        return Err(Failure::unsupported(
            "execution limits",
            "native-ssa",
            format!("{option} is not supported by the native scalar launcher"),
        )
        .into());
    }
    if options.memory.is_some()
        && let Some((message, json)) = metadata.memory_refusal
    {
        return Err(Rejection::Static { message, json });
    }
    let raw = read_input(options.input.unwrap_or("-"))?;
    let precondition = |message: String| Failure {
        declaration: metadata.declaration,
        ..Failure::new(
            "precondition",
            "input",
            format!("{}{message}", metadata.message_prefix),
        )
    };
    let text = metadata.params.contains(&(Kind::String as u8));
    let words = match arrays::vector_input::list_words(&raw) {
        Some(words) if !text => words.map_err(&precondition)?,
        _ => raw.split_whitespace().collect(),
    };
    let json_args = text
        .then(|| {
            serde_json::from_str::<Vec<serde_json::Value>>(&raw)
                .map_err(|error| precondition(format!("expected a JSON argument array: {error}")))
        })
        .transpose()?;
    let actual = json_args.as_ref().map_or(words.len(), Vec::len);
    let expected = metadata.params.len();
    if actual != expected {
        return Err(precondition(format!(
            "expected {expected} scalar arguments, got {actual}"
        ))
        .into());
    }
    let mut args = Vec::new();
    args.try_reserve_exact(
        expected
            + metadata
                .params
                .iter()
                .filter(|&&tag| tag == Kind::String as u8)
                .count(),
    )
    .map_err(|_| Failure::internal("host allocator refused scalar arguments"))?;
    if let Some(values) = &json_args {
        for (i, (value, &tag)) in values.iter().zip(metadata.params).enumerate() {
            let kind = Kind::decode(tag).expect("validated metadata");
            let expected = || {
                precondition(format!(
                    "argument {}: expected {}",
                    i + 1,
                    kind.stock_name()
                ))
            };
            if matches!(kind, Kind::String) {
                let text = value.as_str().ok_or_else(expected)?;
                args.extend([text.as_ptr() as u64, text.len() as u64]);
            } else if value.is_number() || value.is_boolean() {
                args.push(parse(kind, &value.to_string()).map_err(|_| expected())?);
            } else {
                return Err(expected().into());
            }
        }
    } else {
        debug_assert!(!metadata.text || matches!(metadata.result, Kind::String));
        for (i, (word, &tag)) in words.into_iter().zip(metadata.params).enumerate() {
            let kind = Kind::decode(tag).expect("validated metadata");
            args.push(
                parse(kind, word)
                    .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?,
            );
        }
    }
    if let Some(permitted) = options.memory {
        // Scalar Meter::admit charges the slot table, then the argument
        // vector. The admitted primitive scalar subset has no dynamic units.
        let slot_units = 1 + metadata.slots;
        let base = slot_units + 1 + expected;
        let text_units = json_args
            .iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .scan(base, |sum, value| {
                *sum += 1 + value.len();
                Some(*sum)
            });
        for observed in [slot_units, base].into_iter().chain(text_units) {
            if observed > permitted {
                let mut failure =
                    Failure::resource("memory_units", "memory_units", observed, permitted);
                failure.declaration = metadata.declaration;
                failure.message.insert_str(0, metadata.message_prefix);
                return Err(failure.into());
            }
        }
    }
    run_scalar(args, snapshot, &metadata)
}

fn run_scalar(
    args: Vec<u64>,
    snapshot: Option<(&str, &'static str)>,
    metadata: &Metadata<'static>,
) -> Result<String, Rejection<'static>> {
    let input = if args.is_empty() {
        ptr::null()
    } else {
        args.as_ptr()
    };
    let mut result = [0; 2];
    let mut failure = [0; 3];
    let capture = snapshot
        .map(|(path, map)| snapshot::Capture::start(path, map, metadata.slots))
        .transpose()?;
    // SAFETY: The linked body signature is verified before metadata emission.
    // The live JSON values back all text loans; results and failures are disjoint.
    let status =
        unsafe { tessera_launcher_entry_v1(input, result.as_mut_ptr(), failure.as_mut_ptr()) };
    let snapshot_result = capture
        .map(|capture| {
            let diagnostic = if status == 1 && failure[1..] == [0, 0] {
                metadata
                    .site(failure[0] as usize)
                    .map(|(_, json)| (failure[0], json))
            } else {
                None
            };
            capture.finish(status, diagnostic)
        })
        .transpose();
    match status {
        0 => {
            snapshot_result?;
            let value = if matches!(metadata.result, Kind::String) {
                // A verified text entry returns an independent owner. Decode
                // and release it before publishing any bytes to stdout.
                unsafe { owned_text(result) }
            } else {
                format_result(metadata.result, result[0])
            }
            .ok_or_else(|| Failure::internal("native kernel returned an invalid scalar word"))?;
            Ok(format!("⟨result: {value}⟩\n"))
        }
        1 if failure[1..] == [0, 0] => {
            let (message, json) = metadata.site(failure[0] as usize).ok_or_else(|| {
                Failure::internal("native kernel returned an unknown failure site")
            })?;
            Err(Rejection::Static { message, json })
        }
        _ => Err(Failure::internal("native kernel returned an invalid failure status").into()),
    }
}

fn snapshot_unavailable() -> Failure<'static> {
    Failure::unsupported(
        "snapshot",
        "native-ssa",
        "the executable was built without --native-snapshots",
    )
}

/// The words came from the storage-verified entry's owned text result.
unsafe fn owned_text(result: [u64; 2]) -> Option<String> {
    let [address, bytes] = result;
    if bytes == 0 {
        return (address == 0).then(|| String::from("\"\""));
    }
    if address == 0 || bytes > isize::MAX as u64 || address.checked_add(bytes).is_none() {
        return None;
    }
    let payload = unsafe { slice::from_raw_parts(address as *const u8, bytes as usize) };
    let value = str::from_utf8(payload).ok().map(|text| format!("{text:?}"));
    unsafe { utf8::nc_utf8_release_v1(result.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
    value
}

/// The panic hook of std calls this instead of printing a backtrace. A
/// distribution redirects it (`build_backtraces.rs`), so the signature is that of
/// `Display::fmt`.
#[unsafe(no_mangle)]
pub fn tessera_no_backtrace_v1(
    _: &(),
    f: &mut std::fmt::Formatter<'_>,
) -> std::fmt::Result {
    f.write_str("native Tessera programs print no backtrace\n")
}

/// The SysV C runtime supplies `argc` and `argv`. Rust/Cargo are not needed
/// when linking a generated application against the prebuilt launcher object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
    let mut parsed = Options::default();
    // SAFETY: the C runtime owns `argc` valid NUL-terminated argument strings.
    let args = unsafe { slice::from_raw_parts(argv, argc as usize) };
    let args: Vec<_> = args
        .iter()
        .skip(1)
        .map(|&arg| unsafe { CStr::from_ptr(arg) })
        .collect();
    let outcome = options(&args, &mut parsed).map_err(Rejection::from);
    let json = parsed.json;
    let result = outcome.and_then(|()| run(parsed));
    if let Err(rejection) = &result {
        wide_run(rejection, json);
    }
    let message = match result {
        Ok(output) => match io::stdout().lock().write_all(output.as_bytes()) {
            Ok(()) => return 0,
            Err(error) => format!("output: {error}"),
        },
        Err(Rejection::Runtime(failure)) if json => failure.json(),
        Err(Rejection::Runtime(failure)) => failure.message,
        Err(Rejection::Static { json: failure, .. }) if json => failure.into(),
        Err(Rejection::Static { message, .. }) => message.into(),
        Err(Rejection::Formatted { json: failure, .. }) if json => failure,
        Err(Rejection::Formatted { message, .. }) => message,
    };
    let _ = writeln!(io::stderr().lock(), "{message}");
    1
}
