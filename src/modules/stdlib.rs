//! The toolchain owns these sources. Their URI-shaped identities cannot
//! collide with the canonical, absolute paths of user packages.
use super::{ChannelOp, CryptoOp, HostOp, NetworkOp, Package, ProcessOp, TaskOp, TimeOp};
use crate::language::Language;
use std::path::{Path, PathBuf};

pub const EDITION: &str = "1";
const ROOT: &str = concat!("tessera-std:/", env!("CARGO_PKG_VERSION"), "/1");

/// The library of today. Where a file is known, ask [`root_for`] or [`is_root`]:
/// a file calls the library in its own language.
pub(super) fn root() -> &'static Path {
    root_for(Language::Today)
}

const LANGUAGES: [Language; 1] = [Language::Today];

/// The library for the files of a language.
pub(super) fn root_for(language: Language) -> &'static Path {
    Path::new(match language {
        Language::Today => ROOT,
    })
}

/// The libraries, each in its own language.
pub(super) fn roots() -> impl Iterator<Item = &'static Path> {
    LANGUAGES.into_iter().map(root_for)
}

pub(super) fn is_root(root: &Path) -> bool {
    roots().any(|library| library == root)
}

/// The library that a file is part of, and its place there.
fn inside(file: &Path) -> Option<(&'static Path, &Path)> {
    roots().find_map(|root| Some((root, file.strip_prefix(root).ok()?)))
}

/// What the tables below call a function of a library, by its file and name.
fn known<'a>(file: &'a Path, name: &'a str) -> Option<(&'a str, &'a str)> {
    let (_, file) = inside(file)?;
    Some((file.to_str()?, name))
}

/// Functions whose signature says Int and that work on I64 as well. In a call
/// with an I64, their signature has I64 for each Int. Until a signature can say
/// this itself (bn-1bol6).
const EITHER_WHOLE: [(&str, &[&str]); 2] = [
    (
        "math/whole.tes",
        &["remainder", "modulo", "gcd", "powerInt"],
    ),
    ("seq.tes", &["range", "rangeThrough", "offsets", "doubled"]),
];

pub(super) fn takes_either_whole(file: &Path, name: &str) -> bool {
    known(file, name).is_some_and(|(file, name)| {
        let mut modules = EITHER_WHOLE.iter();
        modules.any(|(module, names)| file == *module && names.contains(&name))
    })
}

/// Whether `file` is part of the standard library.
pub(crate) fn in_library(file: &Path) -> bool {
    inside(file).is_some()
}

pub(super) fn package(root: &Path) -> Package {
    Package {
        name: "std".into(),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        edition: EDITION.into(),
        source: root.into(),
        library: Some(root.join("lib.tes")),
        main: None,
        dependencies: Default::default(),
        grants: None,
        permissions: Default::default(),
        needed_before: None,
    }
}

/// Every module with its source and the number of variant types it declares,
/// private ones included. `the_module_table_matches_the_sources` checks it.
const SOURCES: [(&str, &str, usize); 46] = [
    ("array.tes", include_str!("../../stdlib/1/array.tes"), 0),
    (
        "array/reductions.tes",
        include_str!("../../stdlib/1/array/reductions.tes"),
        0,
    ),
    ("bits.tes", include_str!("../../stdlib/1/bits.tes"), 0),
    ("bytes.tes", include_str!("../../stdlib/1/bytes.tes"), 6),
    ("cli.tes", include_str!("../../stdlib/1/cli.tes"), 0),
    (
        "collections.tes",
        include_str!("../../stdlib/1/collections.tes"),
        0,
    ),
    ("crypto.tes", include_str!("../../stdlib/1/crypto.tes"), 0),
    ("csv.tes", include_str!("../../stdlib/1/csv.tes"), 3),
    ("date.tes", include_str!("../../stdlib/1/date.tes"), 0),
    ("env.tes", include_str!("../../stdlib/1/env.tes"), 0),
    ("error.tes", include_str!("../../stdlib/1/error.tes"), 0),
    ("option.tes", include_str!("../../stdlib/1/option.tes"), 0),
    ("fs.tes", include_str!("../../stdlib/1/fs.tes"), 0),
    ("http.tes", include_str!("../../stdlib/1/http.tes"), 0),
    ("io.tes", include_str!("../../stdlib/1/io.tes"), 0),
    ("json.tes", include_str!("../../stdlib/1/json.tes"), 4),
    ("lib.tes", include_str!("../../stdlib/1/lib.tes"), 0),
    ("linalg.tes", include_str!("../../stdlib/1/linalg.tes"), 0),
    ("machine.tes", include_str!("../../stdlib/1/machine.tes"), 0),
    ("math.tes", include_str!("../../stdlib/1/math.tes"), 0),
    (
        "math/numeric.tes",
        include_str!("../../stdlib/1/math/numeric.tes"),
        0,
    ),
    (
        "math/order.tes",
        include_str!("../../stdlib/1/math/order.tes"),
        0,
    ),
    (
        "math/f64.tes",
        include_str!("../../stdlib/1/math/f64.tes"),
        0,
    ),
    (
        "math/whole.tes",
        include_str!("../../stdlib/1/math/whole.tes"),
        0,
    ),
    ("net.tes", include_str!("../../stdlib/1/net.tes"), 0),
    ("nn.tes", include_str!("../../stdlib/1/nn.tes"), 0),
    ("observe.tes", include_str!("../../stdlib/1/observe.tes"), 0),
    ("parse.tes", include_str!("../../stdlib/1/parse.tes"), 0),
    ("path.tes", include_str!("../../stdlib/1/path.tes"), 0),
    ("random.tes", include_str!("../../stdlib/1/random.tes"), 0),
    ("regex.tes", include_str!("../../stdlib/1/regex.tes"), 0),
    ("refine.tes", include_str!("../../stdlib/1/refine.tes"), 1),
    ("schema.tes", include_str!("../../stdlib/1/schema.tes"), 0),
    (
        "segmented.tes",
        include_str!("../../stdlib/1/segmented.tes"),
        2,
    ),
    ("seq.tes", include_str!("../../stdlib/1/seq.tes"), 0),
    (
        "seq/prefix.tes",
        include_str!("../../stdlib/1/seq/prefix.tes"),
        0,
    ),
    ("sim.tes", include_str!("../../stdlib/1/sim.tes"), 0),
    ("stats.tes", include_str!("../../stdlib/1/stats.tes"), 0),
    ("table.tes", include_str!("../../stdlib/1/table.tes"), 0),
    ("task.tes", include_str!("../../stdlib/1/task.tes"), 2),
    ("test.tes", include_str!("../../stdlib/1/test.tes"), 0),
    ("text.tes", include_str!("../../stdlib/1/text.tes"), 6),
    ("time.tes", include_str!("../../stdlib/1/time.tes"), 0),
    ("url.tes", include_str!("../../stdlib/1/url.tes"), 0),
    (
        "valueOps.tes",
        include_str!("../../stdlib/1/valueOps.tes"),
        0,
    ),
    (
        "workflow.tes",
        include_str!("../../stdlib/1/workflow.tes"),
        3,
    ),
];

fn module(path: &Path) -> Option<&'static (&'static str, &'static str, usize)> {
    let (_, relative) = inside(path)?;
    let relative = relative.to_str()?;
    SOURCES.iter().find(|(name, ..)| *name == relative)
}

pub fn source(path: &Path) -> Option<&'static str> {
    module(path).map(|(_, source, _)| *source)
}

pub(super) fn modules(root: &Path) -> impl Iterator<Item = PathBuf> {
    SOURCES.iter().map(move |(name, ..)| root.join(name))
}

pub(super) fn nominal_types(path: &Path) -> usize {
    module(path).map_or(0, |(.., types)| *types)
}

/// Is this `lib.tes`, which exports the other modules?
pub(super) fn is_library(path: &Path) -> bool {
    inside(path).is_some_and(|(_, file)| file == Path::new("lib.tes"))
}

/// Whether `use std.NAME` imports a module.
pub(super) fn is_module(name: &str) -> bool {
    let library = source(&root().join("lib.tes")).unwrap_or_default();
    let mut modules = library
        .lines()
        .filter_map(|line| line.strip_prefix("pub use self."));
    modules.any(|module| module == name)
}

/// What a module of the standard library calls a function that many know by
/// another name.
pub(super) fn known_as(file: &Path, name: &str) -> Option<&'static str> {
    match known(file, name)? {
        ("option.tes", "map") => Some("; std.option calls it 'mapSome'"),
        _ => None,
    }
}

/// The module of the standard library to suggest for an unknown name.
pub(super) fn exporter(name: &str) -> Option<&'static str> {
    const MODULES: [(&str, &str); 6] = [
        ("std.math", include_str!("../../stdlib/1/math.tes")),
        ("std.seq", include_str!("../../stdlib/1/seq.tes")),
        ("std.text", include_str!("../../stdlib/1/text.tes")),
        ("std.stats", include_str!("../../stdlib/1/stats.tes")),
        ("std.option", include_str!("../../stdlib/1/option.tes")),
        (
            "std.collections",
            include_str!("../../stdlib/1/collections.tes"),
        ),
    ];
    let exports = |line: &str| match line.strip_prefix("pub ") {
        Some(names) if names.starts_with("use ") => names
            .split_once('(')
            .into_iter()
            .flat_map(|(_, names)| names.trim_end_matches(')').split(','))
            .any(|item| item.rsplit(" as ").next().map(str::trim) == Some(name)),
        Some(definition) => definition
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('(')),
        None => false,
    };
    MODULES
        .into_iter()
        .find(|(_, source)| source.lines().any(exports))
        .map(|(module, _)| module)
}

/// Where to find a function for other values that shares its name with a
/// built-in operation on arrays.
pub(crate) fn std_alternative(name: &str) -> Option<String> {
    let module = exporter(name).filter(|_| crate::names::builtin(name))?;
    let short = module.strip_prefix("std.")?;
    Some(format!(
        "the built-in '{name}' does not apply here; for the library function of that name, write `use {module} as {short}` and call `{short}.{name}`"
    ))
}

pub(super) fn private_primitive(file: &Path, name: &str) -> bool {
    match known(file, name).map(|(file, _)| file) {
        Some("text.tes") => matches!(
            name,
            "unicodeLower"
                | "unicodeUpper"
                | "unicodeIs"
                | "unicodeWords"
                | "unicodeWordFrequencies"
                | "unicodeTrim"
                | "unicodeRune"
                | "unicodeNormalize"
                | "unicodeScalarOffsets"
                | "unicodeGraphemeOffsets"
                | "unicodeSliceBytes"
                | "unicodeSplitLiteral"
                | "unicodeJoinLiteral"
                | "f64FromDecimal"
                | "byteFind"
        ),
        Some("bits.tes") => name == "intAnd",
        Some("stats.tes") => matches!(name, "vectorOnly" | "floatItems"),
        Some("math/f64.tes") => name == "f64Call",
        Some("bytes.tes") => {
            name == "concatSeq" || crate::composite::scalars::ByteOp::named(name).is_some()
        }
        Some("json.tes") => {
            name == "unicodeJoinLiteral" || crate::composite::scalars::JsonOp::named(name).is_some()
        }
        Some("schema.tes") => crate::composite::scalars::SchemaOp::named(name).is_some(),
        Some("random.tes") => crate::composite::scalars::RandomOp::named(name).is_some(),
        Some("seq.tes" | "option.tes") => name == "concatSeq",
        Some("regex.tes") => matches!(
            name,
            "regexSpans" | "unicodeSliceBytes" | "unicodeJoinLiteral"
        ),
        Some("csv.tes") => matches!(
            name,
            "unicodeSliceBytes" | "unicodeSplitLiteral" | "unicodeJoinLiteral"
        ),
        Some("segmented.tes") => {
            matches!(name, "badSegmentOffset" | "reduceSegments" | "scanSegments")
        }
        Some("collections.tes") => matches!(name, "groupEntries" | "storeOptionalEntry"),
        _ => false,
    }
}

/// Only toolchain-owned declarations can introduce these intrinsics.
pub(super) fn host_op(file: &Path, name: &str) -> Option<HostOp> {
    match known(file, name)? {
        ("fs.tes", "readText") => Some(HostOp::ReadText),
        ("fs.tes", "withFile") => Some(HostOp::WithFile),
        ("fs.tes", "readUpTo") => Some(HostOp::ReadUpTo),
        ("fs.tes", "streamFile") => Some(HostOp::StreamFile),
        ("fs.tes", "writeText") => Some(HostOp::WriteText),
        ("fs.tes", "rename") => Some(HostOp::Rename),
        ("io.tes", "print") => Some(HostOp::Print),
        ("io.tes", "printOrFail") => Some(HostOp::PrintOrFail),
        ("io.tes", "printError") => Some(HostOp::PrintError),
        ("path.tes", "fromText" | "fromNative" | "join" | "display")
        | ("cli.tes", "args" | "decode")
        | ("env.tes", "get") => ProcessOp::named(name).map(HostOp::Process),
        ("fs.tes", "tryReadText") => Some(HostOp::TryReadText),
        ("fs.tes", "readBytes") => Some(HostOp::ReadBytes),
        ("fs.tes", "tryReadBytes") => Some(HostOp::TryReadBytes),
        ("io.tes", "readText") => Some(HostOp::ReadStdinText),
        ("io.tes", "readBytes") => Some(HostOp::ReadStdinBytes),
        ("fs.tes", "tryWriteText") => Some(HostOp::TryWriteText),
        ("fs.tes", "tryRename") => Some(HostOp::TryRename),
        ("fs.tes", "replaceFileAtomic") => Some(HostOp::ReplaceFileAtomic),
        ("io.tes", "tryPrint") => Some(HostOp::TryPrint),
        ("random.tes", "systemSeed") => Some(HostOp::SystemSeed),
        ("crypto.tes", name) => CryptoOp::named(name).map(HostOp::Crypto),
        ("time.tes", name) => TimeOp::named(name).map(HostOp::Time),
        ("net.tes", "resolve" | "connect" | "listen" | "accept" | "read" | "write" | "close")
        | ("http.tes", "get" | "receive" | "respond") => {
            NetworkOp::named(name).map(HostOp::Network)
        }
        ("task.tes", name) => TaskOp::named(name)
            .map(HostOp::Task)
            .or_else(|| ChannelOp::named(name).map(HostOp::Channel)),
        _ => None,
    }
}

pub(super) fn test_intrinsic(target: &super::Target) -> Option<&'static str> {
    match known(&target.module, target.definition.as_deref()?)? {
        ("test.tes", "assertNear") => Some("assertNear"),
        ("test.tes", "expectFailure") => Some("expectFailure"),
        _ => None,
    }
}

/// The embedded identity of a toolchain source checked out on disk as
/// `…/stdlib/1/REL.tes`, with the directory that holds the edition. Lets an
/// editor check the standard library while it is being changed.
pub fn embedded_path(file: &Path) -> Option<(PathBuf, PathBuf)> {
    let edition = file.ancestors().find(|dir| {
        dir.file_name().is_some_and(|name| name == EDITION)
            && dir
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "stdlib")
    })?;
    let embedded = root().join(file.strip_prefix(edition).ok()?);
    source(&embedded)?;
    Some((edition.to_owned(), embedded))
}

/// Where an embedded source lives under a checkout's edition directory.
pub fn disk_path(edition: &Path, embedded: &Path) -> Option<PathBuf> {
    Some(edition.join(embedded.strip_prefix(root()).ok()?))
}

pub(super) fn local_file(root: &Path, relative: &Path) -> Option<PathBuf> {
    let path = if relative.as_os_str().is_empty() {
        root.join("lib.tes")
    } else {
        root.join(relative).with_extension("tes")
    };
    source(&path).map(|_| path)
}

/// Implicit names of edition 1. Operators and grammar tokens are syntax.
/// Some reserved types and primitives still need frontend support.
pub const PRELUDE: &[&str] = &[
    "Array",
    "Bool",
    "Continue",
    "Bytes",
    "Duration",
    "Err",
    "ErrorSet",
    "F32",
    "F64",
    "IOError",
    "I64",
    "Int",
    "Instant",
    "Map",
    "Matrix",
    "NativeString",
    "NetHandle",
    "Never",
    "None",
    "Ok",
    "Option",
    "OwnedFile",
    "Path",
    "Real",
    "ReadOnly",
    "Result",
    "Rune",
    "Secret",
    "Seq",
    "Set",
    "Some",
    "String",
    "Stream",
    "Timestamp",
    "Stop",
    "Transition",
    "U8",
    "Unit",
    "Utf8Error",
    "Vec",
    "abs",
    "attention",
    "causalSoftmax",
    "cancelStream",
    "compact",
    "containsKey",
    "decodeUtf8",
    "decodeUtf8Lossy",
    "discard",
    "distinct",
    "equalEach",
    "einsum",
    "encodeUtf8",
    "exp",
    "false",
    "filter",
    "flatten",
    "fold",
    "foldWhile",
    "frequencies",
    "fromRunes",
    "getOr",
    "graphemes",
    "isOk",
    "ioTextOk",
    "iterate",
    "loopDecreasing",
    "loopFuel",
    "keysByCount",
    "lagDiff",
    "layerNorm",
    "length",
    "map",
    "mapErr",
    "mapRows",
    "mapStream",
    "must",
    "mapEntries",
    "mapFromEntries",
    "mapGet",
    "mapInsert",
    "mapRemove",
    "none",
    "not",
    "pair",
    "parMap",
    "parSum",
    "positive",
    "product",
    "quotient",
    "quotientResult",
    "reshape",
    "reverse",
    "rowSum",
    "runeIds",
    "scan",
    "scanSum",
    "selectRank",
    "serializeSorted",
    "setFromItems",
    "setInsert",
    "setItems",
    "setRemove",
    "sha256Hex",
    "sign",
    "slice",
    "sliceAxis",
    "softmax",
    "some",
    "sort",
    "sortBy",
    "sqrt",
    "stack",
    "streamFrom",
    "sum",
    "sumAxis",
    "swapAxes",
    "take",
    "takeUpTo",
    "toF32",
    "toI64",
    "toInt",
    "toF64",
    "toRunes",
    "toU8",
    "tryFold",
    "transpose",
    "true",
    "unfoldStream",
    "utf8ErrorOffset",
    "utf8Or",
    "windowSum",
];
