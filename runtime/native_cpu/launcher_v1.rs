//! Precompiled x86-64 GNU/Linux launcher for the private native CPU ABI.
//! Build as a static library at distribution time, then extract its `main`
//! closure into the relocatable launcher object (see launcher-v1.md).
#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "launcher_wire.rs"]
mod wire;

use std::{
    ffi::{CStr, c_char, c_int},
    fmt::Write as _,
    fs::File,
    io::{self, Read, Write},
    ptr, slice,
};
use wire::{Kind, MAX_INPUT_BYTES, MAX_METADATA_BYTES, Metadata};

unsafe extern "C" {
    // These three symbols come from the compiler-produced metadata object.
    static tessera_launcher_metadata_v1: u8;
    static tessera_launcher_metadata_size_v1: u64;
    fn tessera_launcher_entry_v1(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
}

struct Failure<'a> {
    class: &'static str,
    operation: Option<&'static str>,
    message: String,
    declaration: &'a str,
    counts: Option<(&'static str, usize, usize)>,
    target: Option<&'static str>,
}

impl<'a> Failure<'a> {
    fn new(class: &'static str, operation: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            operation: Some(operation),
            message: message.into(),
            declaration: "",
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

    fn json(&self) -> String {
        // Match the ordinary CLI's key ordering for these fields. Compiler
        // failures already arrive serialized with arbitrary provenance.
        let mut out = format!("{{\"class\":\"{}\"", self.class);
        if let Some((unit, observed, permitted)) = self.counts {
            write!(out, ",\"counts\":{{\"observed\":{observed},\"permitted\":{permitted},\"unit\":\"{unit}\"}}").unwrap();
        }
        if !self.declaration.is_empty() {
            write!(out, ",\"declaration\":{}", self.declaration).unwrap();
        }
        out.push_str(",\"message\":");
        json_string(&mut out, &self.message);
        if let Some(operation) = self.operation {
            write!(out, ",\"operation\":\"{operation}\"").unwrap();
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
    Kernel { message: &'a str, json: &'a str },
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
}

fn options<'a>(args: &[&'a CStr], options: &mut Options<'a>) -> Result<(), Failure<'static>> {
    // The stock CLI diagnoses invalid argument encoding before looking for --json.
    if args.iter().any(|arg| arg.to_str().is_err()) {
        return Err(Failure::diagnostic(
            "Tessera command arguments must be Unicode text",
        ));
    }
    options.json = args.iter().any(|arg| arg.to_bytes() == b"--json");
    let mut seen_json = false;
    let mut work = None;
    let mut termination = false;
    for arg in args.iter().map(|arg| arg.to_str().unwrap()) {
        if arg == "--json" && !std::mem::replace(&mut seen_json, true) {
            continue;
        }
        if arg == "--require-termination" {
            if std::mem::replace(&mut termination, true) {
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
                &mut work
            };
            if slot.replace(limit).is_some() {
                return Err(Failure::diagnostic(format!("duplicate flag {key}")));
            }
            continue;
        }
        if arg.starts_with("--") || options.input.replace(arg).is_some() {
            return Err(Failure::diagnostic(
                "native scalar launcher expects [INPUT|-] [--max-memory=N] [--json]",
            ));
        }
    }
    if work.is_some() || termination {
        let option = if work.is_some() {
            "--max-work"
        } else {
            "--require-termination"
        };
        return Err(Failure {
            target: Some("native-ssa"),
            ..Failure::new(
                "unsupported_target",
                "execution limits",
                format!("{option} is not supported by the native scalar launcher"),
            )
        });
    }
    Ok(())
}

fn read_input(path: &str) -> Result<String, Failure<'static>> {
    if path == "-" {
        return read_bounded(io::stdin().lock(), path);
    }
    let input = File::open(path).map_err(|error| input_io(path, error))?;
    read_bounded(input, path)
}

fn input_io(path: &str, error: io::Error) -> Failure<'static> {
    Failure::diagnostic(format!("input {path}: {error}"))
}

fn read_bounded(input: impl Read, path: &str) -> Result<String, Failure<'static>> {
    let mut bytes = Vec::new();
    let mut input = input.take((MAX_INPUT_BYTES + 1) as u64);
    let mut chunk = [0; 8192];
    loop {
        let count = match input.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(input_io(path, error)),
        };
        let observed = bytes.len() + count;
        if observed > MAX_INPUT_BYTES {
            return Err(Failure::resource(
                "input",
                "bytes",
                observed,
                MAX_INPUT_BYTES,
            ));
        }
        bytes
            .try_reserve(count)
            .map_err(|_| Failure::internal("host allocator refused launcher input"))?;
        bytes.extend_from_slice(&chunk[..count]);
    }
    String::from_utf8(bytes).map_err(|_| {
        Failure::diagnostic(format!("input {path}: stream did not contain valid UTF-8"))
    })
}

fn parse(kind: Kind, word: &str) -> Result<u64, String> {
    let expected = || format!("expected {}, got '{word}'", kind.stock_name());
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
                .ok_or_else(|| "non-finite Real value".into())
        }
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

fn metadata() -> Result<Metadata<'static>, Failure<'static>> {
    // SAFETY: both symbols are emitted together by the trusted compiler. The
    // declared size addresses the complete read-only metadata allocation.
    let len = unsafe { tessera_launcher_metadata_size_v1 } as usize;
    if len > MAX_METADATA_BYTES {
        return Err(Failure::internal(
            "native launcher metadata exceeds its size limit",
        ));
    }
    let bytes = unsafe { slice::from_raw_parts(&raw const tessera_launcher_metadata_v1, len) };
    Metadata::decode(bytes).ok_or_else(|| Failure::internal("invalid native launcher metadata"))
}

fn run(options: Options<'_>) -> Result<String, Rejection<'static>> {
    let metadata = metadata()?;
    let raw = read_input(options.input.unwrap_or("-"))?;
    let precondition = |message: String| Failure {
        declaration: metadata.declaration,
        ..Failure::new(
            "precondition",
            "input",
            format!("{}{message}", metadata.message_prefix),
        )
    };
    let words = raw.split_whitespace();
    let actual = words.clone().count();
    let expected = metadata.params.len();
    if actual != expected {
        return Err(precondition(format!(
            "expected {expected} scalar arguments, got {actual}"
        ))
        .into());
    }
    let mut args = Vec::new();
    args.try_reserve_exact(expected)
        .map_err(|_| Failure::internal("host allocator refused scalar arguments"))?;
    for (i, (word, &tag)) in words.zip(metadata.params).enumerate() {
        let kind = Kind::decode(tag).expect("validated metadata");
        args.push(
            parse(kind, word).map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?,
        );
    }
    if let Some(permitted) = options.memory {
        // Scalar Meter::admit charges the slot table, then the argument
        // vector. The admitted primitive scalar subset has no dynamic units.
        let slot_units = 1 + metadata.slots;
        for observed in [slot_units, slot_units + 1 + expected] {
            if observed > permitted {
                let mut failure =
                    Failure::resource("memory_units", "memory_units", observed, permitted);
                failure.declaration = metadata.declaration;
                failure.message.insert_str(0, metadata.message_prefix);
                return Err(failure.into());
            }
        }
    }
    let input = if args.is_empty() {
        ptr::null()
    } else {
        args.as_ptr()
    };
    let mut result = 0;
    let mut failure = [0; 3];
    // SAFETY: The linked body signature is verified before metadata emission.
    // Its primitive arguments, one result slot and failure slots are disjoint.
    match unsafe { tessera_launcher_entry_v1(input, &mut result, failure.as_mut_ptr()) } {
        0 => {
            let value = format_result(metadata.result, result).ok_or_else(|| {
                Failure::internal("native kernel returned an invalid scalar word")
            })?;
            Ok(format!("⟨result: {value}⟩\n"))
        }
        1 if failure[1..] == [0, 0] => {
            let (message, json) = metadata.site(failure[0] as usize).ok_or_else(|| {
                Failure::internal("native kernel returned an unknown failure site")
            })?;
            Err(Rejection::Kernel { message, json })
        }
        _ => Err(Failure::internal("native kernel returned an invalid failure status").into()),
    }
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
    let message = match result {
        Ok(output) => match io::stdout().lock().write_all(output.as_bytes()) {
            Ok(()) => return 0,
            Err(error) => format!("output: {error}"),
        },
        Err(Rejection::Runtime(failure)) if json => failure.json(),
        Err(Rejection::Runtime(failure)) => failure.message,
        Err(Rejection::Kernel { json: failure, .. }) if json => failure.into(),
        Err(Rejection::Kernel { message, .. }) => message.into(),
    };
    let _ = writeln!(io::stderr().lock(), "{message}");
    1
}
