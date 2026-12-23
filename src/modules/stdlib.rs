//! The toolchain owns these sources. Their URI-shaped identities cannot
//! collide with the canonical, absolute paths of user packages.
use super::{ChannelOp, CryptoOp, HostOp, NetworkOp, Package, ProcessOp, TaskOp, TimeOp};
use std::path::{Path, PathBuf};

pub const EDITION: &str = "1";
const ROOT: &str = concat!("tessera-std:/", env!("CARGO_PKG_VERSION"), "/1");

pub(super) fn root() -> &'static Path {
    Path::new(ROOT)
}

pub(super) fn package() -> Package {
    Package {
        name: "std".into(),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        edition: EDITION.into(),
        source: root().into(),
        library: Some(root().join("lib.tes")),
        main: None,
        dependencies: Default::default(),
        grants: None,
    }
}

pub fn source(path: &Path) -> Option<&'static str> {
    match path.strip_prefix(root()).ok()?.to_str()? {
        "lib.tes" => Some(include_str!("../../stdlib/1/lib.tes")),
        "fs.tes" => Some(include_str!("../../stdlib/1/fs.tes")),
        "io.tes" => Some(include_str!("../../stdlib/1/io.tes")),
        "net.tes" => Some(include_str!("../../stdlib/1/net.tes")),
        "parse.tes" => Some(include_str!("../../stdlib/1/parse.tes")),
        "http.tes" => Some(include_str!("../../stdlib/1/http.tes")),
        "cli.tes" => Some(include_str!("../../stdlib/1/cli.tes")),
        "env.tes" => Some(include_str!("../../stdlib/1/env.tes")),
        "path.tes" => Some(include_str!("../../stdlib/1/path.tes")),
        "json.tes" => Some(include_str!("../../stdlib/1/json.tes")),
        "array.tes" => Some(include_str!("../../stdlib/1/array.tes")),
        "array/reductions.tes" => Some(include_str!("../../stdlib/1/array/reductions.tes")),
        "bytes.tes" => Some(include_str!("../../stdlib/1/bytes.tes")),
        "collections.tes" => Some(include_str!("../../stdlib/1/collections.tes")),
        "crypto.tes" => Some(include_str!("../../stdlib/1/crypto.tes")),
        "csv.tes" => Some(include_str!("../../stdlib/1/csv.tes")),
        "error.tes" => Some(include_str!("../../stdlib/1/error.tes")),
        "linalg.tes" => Some(include_str!("../../stdlib/1/linalg.tes")),
        "machine.tes" => Some(include_str!("../../stdlib/1/machine.tes")),
        "seq/prefix.tes" => Some(include_str!("../../stdlib/1/seq/prefix.tes")),
        "math.tes" => Some(include_str!("../../stdlib/1/math.tes")),
        "math/whole.tes" => Some(include_str!("../../stdlib/1/math/whole.tes")),
        "math/order.tes" => Some(include_str!("../../stdlib/1/math/order.tes")),
        "math/numeric.tes" => Some(include_str!("../../stdlib/1/math/numeric.tes")),
        "nn.tes" => Some(include_str!("../../stdlib/1/nn.tes")),
        "observe.tes" => Some(include_str!("../../stdlib/1/observe.tes")),
        "origin.tes" => Some(include_str!("../../stdlib/1/origin.tes")),
        "random.tes" => Some(include_str!("../../stdlib/1/random.tes")),
        "refine.tes" => Some(include_str!("../../stdlib/1/refine.tes")),
        "schema.tes" => Some(include_str!("../../stdlib/1/schema.tes")),
        "seq.tes" => Some(include_str!("../../stdlib/1/seq.tes")),
        "segmented.tes" => Some(include_str!("../../stdlib/1/segmented.tes")),
        "sim.tes" => Some(include_str!("../../stdlib/1/sim.tes")),
        "stats.tes" => Some(include_str!("../../stdlib/1/stats.tes")),
        "table.tes" => Some(include_str!("../../stdlib/1/table.tes")),
        "task.tes" => Some(include_str!("../../stdlib/1/task.tes")),
        "test.tes" => Some(include_str!("../../stdlib/1/test.tes")),
        "text.tes" => Some(include_str!("../../stdlib/1/text.tes")),
        "time.tes" => Some(include_str!("../../stdlib/1/time.tes")),
        "valueOps.tes" => Some(include_str!("../../stdlib/1/valueOps.tes")),
        "workflow.tes" => Some(include_str!("../../stdlib/1/workflow.tes")),
        _ => None,
    }
}

/// The module of the standard library to suggest for an unknown name.
pub(super) fn exporter(name: &str) -> Option<&'static str> {
    const MODULES: [(&str, &str); 4] = [
        ("std.math", include_str!("../../stdlib/1/math.tes")),
        ("std.seq", include_str!("../../stdlib/1/seq.tes")),
        ("std.text", include_str!("../../stdlib/1/text.tes")),
        ("std.stats", include_str!("../../stdlib/1/stats.tes")),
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
    match file.strip_prefix(root()).ok().and_then(Path::to_str) {
        Some("text.tes") => matches!(
            name,
            "unicodeLower"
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
                | "realFromDecimal"
        ),
        Some("bytes.tes") => crate::composite::scalars::ByteOp::named(name).is_some(),
        Some("json.tes") => {
            name == "unicodeJoinLiteral" || crate::composite::scalars::JsonOp::named(name).is_some()
        }
        Some("schema.tes") => crate::composite::scalars::SchemaOp::named(name).is_some(),
        Some("random.tes") => crate::composite::scalars::RandomOp::named(name).is_some(),
        Some("seq.tes") => name == "concatSeq",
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
    match (file.strip_prefix(root()).ok()?.to_str()?, name) {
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
        ("origin.tes", name) => {
            crate::composite::scalars::origins::Intrinsic::named(name).map(HostOp::Origin)
        }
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
    if target.module != root().join("test.tes") {
        return None;
    }
    match target.definition.as_deref()? {
        "assertNear" => Some("assertNear"),
        "expectFailure" => Some("expectFailure"),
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

pub(super) fn local_file(relative: &Path) -> Option<PathBuf> {
    let path = if relative.as_os_str().is_empty() {
        root().join("lib.tes")
    } else {
        root().join(relative).with_extension("tes")
    };
    source(&path).map(|_| path)
}

/// Implicit names of edition 1. Operators and grammar tokens are syntax.
/// Some reserved types and primitives still need frontend support.
pub const PRELUDE: &[&str] = &[
    "Array",
    "Bool",
    "Continue",
    "Byte",
    "Bytes",
    "Duration",
    "Err",
    "ErrorSet",
    "F32",
    "F64",
    "IOError",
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
    "UInt8",
    "Unit",
    "Utf8Error",
    "Vec",
    "abs",
    "attention",
    "causalSoftmax",
    "cancelStream",
    "compact",
    "containsKey",
    "crossEntropy",
    "decodeUtf8",
    "decodeUtf8Lossy",
    "discard",
    "distinct",
    "equalEach",
    "einsum",
    "embedding",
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
    "grad",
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
    "toByte",
    "toF32",
    "toInt",
    "toReal",
    "toRunes",
    "tryFold",
    "transpose",
    "true",
    "unfoldStream",
    "utf8ErrorOffset",
    "utf8Or",
    "where",
    "windowSum",
];
