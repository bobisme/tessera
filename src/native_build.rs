//! Build driver for the first-party CLI's precompiled native launcher.

use crate::{
    ExecutionFailure,
    modules::Linked,
    native_link::{
        self, CpuPolicy, FinishRequest, LinkReport, LinkRequest, LinkerChoice, TARGET,
        runtime_package,
    },
    native_ssa::{
        Verified,
        launcher::{Launcher, explain::FusionBarrier},
        llvm,
    },
};
use std::{
    borrow::Cow,
    collections::BTreeSet,
    fs,
    path::Path,
    time::{Duration, Instant},
};

const CORE: &str = "cpu-core-v1";
pub const ABI: &str = "tessera-native-cpu-v1.0";
/// The program that compiles LLVM IR, and the feature of a package that has it.
/// Only `--release` and `--backend llvm` read or run it.
pub const LLVM_HELPER: &str = "tessera-llvm";
pub const LLVM_HELPER_FEATURE: &str = "llvm-helper-v1";
/// The package has an image of each launcher for the builtin linker.
pub const LAUNCHER_IMAGE_FEATURE: &str = "launcher-images-v3";
/// Every program names the form of the launcher that it needs.
pub const LAUNCHER_PARTS_FEATURE: &str = crate::native_ssa::launcher::wire::PARTS_FEATURE;
/// A launcher that lets a signal cancel the program.
pub const LAUNCHER_SIGNALS_FEATURE: &str = crate::native_ssa::launcher::wire::STOP_FEATURE;
/// Of a package whose launchers print the warnings of the compiler.
pub const LAUNCHER_WARNINGS_FEATURE: &str = crate::native_ssa::launcher::wire::WARNINGS_FEATURE;

/// The name in a package of the image of a launcher component.
pub fn launcher_image(component: &str) -> String {
    format!("{component}-image")
}
pub const LAUNCHER_COMPONENT: &str = "native-launcher-v1";
pub const PROVIDER_COMPONENT: &str = "native-provider-v1";
/// The provider launcher with sockets. Only programs that use them select it,
/// because parts of the code would stay in the others.
pub const NETWORK_COMPONENT: &str = "native-network-v1";
/// The network launcher with regular expressions, for every program that uses
/// them. In another launcher, their tables would stay in all programs.
pub const REGEX_COMPONENT: &str = "native-regex-v1";
pub const FLAT_COLLECTION_FEATURE: &str = crate::native_ssa::launcher::flat::FEATURE;
pub const FLAT_STRUCTURED_FEATURE: &str = crate::native_ssa::launcher::flat::STRUCTURED_FEATURE;
pub const FLAT_TEXT_FEATURE: &str = crate::native_ssa::launcher::flat::TEXT_FEATURE;
pub const FLAT_VALUES_FEATURE: &str = crate::native_ssa::launcher::flat::VALUES_FEATURE;
pub const FLAT_NESTED_FEATURE: &str = crate::native_ssa::launcher::flat::NESTED_FEATURE;
pub const FLAT_MOVES_FEATURE: &str = crate::native_ssa::launcher::flat::MOVES_FEATURE;
pub const FLAT_BYTES_FEATURE: &str = crate::native_ssa::launcher::flat::BYTES_FEATURE;
pub const BYTES_EXTEND_FEATURE: &str = crate::native_ssa::launcher::flat::BUILDER_FEATURE;
pub const TOKENS_FEATURE: &str = crate::native_ssa::launcher::flat::TOKENS_FEATURE;
pub const FROM_RUNES_FEATURE: &str = crate::native_ssa::launcher::flat::FROM_RUNES_FEATURE;
pub const JOIN_BYTES_FEATURE: &str = crate::native_ssa::launcher::flat::JOIN_BYTES_FEATURE;
pub const PACK_FEATURE: &str = crate::native_ssa::launcher::flat::PACK_FEATURE;
pub const LOSSY_FEATURE: &str = crate::native_ssa::launcher::flat::LOSSY_FEATURE;
pub const FIND_FEATURE: &str = crate::native_ssa::launcher::flat::FIND_FEATURE;
pub const SHA256_FEATURE: &str = crate::native_ssa::launcher::flat::SHA256_FEATURE;
/// The F64 functions of `std.math`.
pub const F64_MATH_FEATURE: &str = crate::native_ssa::launcher::flat::F64_MATH_FEATURE;
pub const UNICODE_FEATURE: &str = crate::native_ssa::launcher::flat::UNICODE_FEATURE;
/// `std.regex`.
pub const REGEX_FEATURE: &str = crate::native_ssa::launcher::flat::REGEX_FEATURE;
/// Functions that call themselves, on a stack of their own.
pub const RECURSION_FEATURE: &str = crate::native_ssa::launcher::flat::RECURSION_FEATURE;
pub const TIMESTAMP_TEXT_FEATURE: &str = crate::native_ssa::launcher::flat::TIMESTAMP_TEXT_FEATURE;
pub const RANDOM_FEATURE: &str = crate::native_ssa::launcher::flat::RANDOM_FEATURE;
/// The helpers that make, split, save and restore random keys.
pub const RANDOM_OPERATIONS_FEATURE: &str =
    crate::native_ssa::launcher::flat::RANDOM_OPERATIONS_FEATURE;
pub const SHOW_FEATURE: &str = crate::native_ssa::launcher::flat::SHOW_FEATURE;
pub const SORTED_FEATURE: &str = crate::native_ssa::launcher::flat::SORTED_FEATURE;
pub const MATCH_FEATURE: &str = crate::native_ssa::launcher::flat::MATCH_FEATURE;
pub const BOXED_FEATURE: &str = crate::native_ssa::launcher::flat::BOXED_FEATURE;
pub const MEMBER_FEATURE: &str = crate::native_ssa::launcher::flat::MEMBER_FEATURE;
pub const DEEP_FEATURE: &str = crate::native_ssa::launcher::flat::DEEP_FEATURE;
pub const ELEMENTS_FEATURE: &str = crate::native_ssa::launcher::flat::ELEMENTS_FEATURE;
pub const CELLS_FEATURE: &str = crate::native_ssa::launcher::flat::CELLS_FEATURE;
pub const SCHEMA_FEATURE: &str = crate::native_ssa::launcher::flat::SCHEMA_FEATURE;
pub const COMPOSITE_KEY_FEATURE: &str = crate::native_ssa::launcher::flat::COMPOSITE_KEY_FEATURE;
pub const TEXT_EXTEND_FEATURE: &str = crate::native_ssa::launcher::flat::TEXT_EXTEND_FEATURE;
pub const ROWS_GROW_FEATURE: &str = crate::native_ssa::launcher::flat::ROWS_GROW_FEATURE;
pub const BYTE_ROWS_FEATURE: &str = crate::native_ssa::launcher::flat::BYTE_ROWS_FEATURE;
pub const TIMESTAMP_FEATURE: &str = crate::native_ssa::launcher::flat::TIMESTAMP_FEATURE;
pub const DURATION_FEATURE: &str = crate::native_ssa::launcher::flat::DURATION_FEATURE;
pub const EXTENT_FEATURE: &str = crate::native_ssa::launcher::flat::EXTENT_FEATURE;
pub const ARRAY_FEATURE: &str = crate::native_ssa::launcher::flat::ARRAY_FEATURE;
pub const SHAPE_FEATURE: &str = crate::native_ssa::launcher::flat::SHAPE_FEATURE;
/// Advertised by a launcher that can read equal failure sites which are stored once.
pub const REPEATED_FEATURE: &str = crate::native_ssa::launcher::flat::REPEATED_FEATURE;
/// Advertised by a launcher that runs `map` and `mapRows` over dense arrays.
pub const ARRAY_MAPS_FEATURE: &str = crate::native_ssa::launcher::array_wire::MAPS_FEATURE;
/// Advertised by a launcher that can reshape to a dimension which only occurs
/// in a product, such as `b` in `Vec F32 b*c`.
pub const ENTRY_AXES_FEATURE: &str = crate::native_ssa::launcher::array_wire::ENTRY_AXES_FEATURE;
/// Advertised by a launcher that prints nested records and tuples of arrays.
pub const NESTED_RESULTS_FEATURE: &str = crate::native_ssa::launcher::array_wire::NESTED_FEATURE;
/// Advertised by a launcher that compares the items of an array argument with
/// the bounds of their type, such as `Int[0..9]`.
pub const ARRAY_BOUNDS_FEATURE: &str = crate::native_ssa::launcher::wire::BOUNDS_FEATURE;
/// Advertised by a package whose array programs can use F32 `exp` and `ln`.
pub const FLOAT_MATH_FEATURE: &str = crate::native_ssa::launcher::array_wire::FLOAT_MATH_FEATURE;
/// Advertised by a provider launcher that takes general values at the entry.
pub const EFFECTS_FEATURE: &str = crate::native_ssa::launcher::provider_wire::FEATURE;
/// Advertised by a provider launcher that runs structured tasks and channels.
pub const TASK_STACK_FEATURE: &str = crate::native_ssa::launcher::provider_wire::TASK_FEATURE;
/// Advertised by a provider launcher whose tasks can print and read files.
pub const TASK_EFFECT_FEATURE: &str =
    crate::native_ssa::launcher::provider_wire::TASK_EFFECT_FEATURE;
/// `task.bracket`.
pub const TASK_BRACKET_FEATURE: &str = crate::native_ssa::launcher::provider_wire::BRACKET_FEATURE;
/// `task.serve`, `clock.every` and `task.requestStop`.
pub const SERVE_LOOPS_FEATURE: &str = crate::native_ssa::launcher::provider_wire::LOOPS_FEATURE;
/// File streams in brackets, in serve loops and beside tasks.
pub const TASK_STREAM_FEATURE: &str =
    crate::native_ssa::launcher::provider_wire::TASK_STREAM_FEATURE;
/// `withFile` in brackets, in serve loops and beside tasks.
pub const TASK_FILE_FEATURE: &str = crate::native_ssa::launcher::provider_wire::TASK_FILE_FEATURE;
/// Advertised by a provider launcher that reports I/O errors in error sets.
pub const ERROR_SET_FEATURE: &str = crate::native_ssa::launcher::provider_wire::ERROR_SET_FEATURE;
/// `std.io.readText` and `readBytes`.
pub const STDIN_FEATURE: &str = crate::native_ssa::launcher::provider_wire::STDIN_FEATURE;
/// `std.env.get`.
pub const ENV_FEATURE: &str = crate::native_ssa::launcher::provider_wire::ENV_FEATURE;
/// `std.fs.writeText` and `tryWriteText`.
pub const WRITES_FEATURE: &str = crate::native_ssa::launcher::provider_wire::WRITES_FEATURE;
/// `std.fs.rename` and `tryRename`.
pub const RENAME_FEATURE: &str = crate::native_ssa::launcher::provider_wire::RENAME_FEATURE;
/// `std.random.systemSeed`, and `seedKey` of its result.
pub const SEED_FEATURE: &str = crate::native_ssa::launcher::provider_wire::SEED_FEATURE;
/// `std.path.join` and `display`.
pub const PATH_FEATURE: &str = crate::native_ssa::launcher::provider_wire::PATH_FEATURE;
/// What the runtime of this source tree can do, in a package or contained.
pub const RUNTIME_FEATURES: &[&str] = &[
    "base",
    "array",
    "scalar",
    "text",
    "snapshot",
    ARRAY_MAPS_FEATURE,
    FLOAT_MATH_FEATURE,
    ENTRY_AXES_FEATURE,
    NESTED_RESULTS_FEATURE,
    ARRAY_BOUNDS_FEATURE,
    FLAT_COLLECTION_FEATURE,
    FLAT_STRUCTURED_FEATURE,
    FLAT_TEXT_FEATURE,
    FLAT_VALUES_FEATURE,
    FLAT_NESTED_FEATURE,
    FLAT_MOVES_FEATURE,
    FLAT_BYTES_FEATURE,
    BYTES_EXTEND_FEATURE,
    TOKENS_FEATURE,
    FROM_RUNES_FEATURE,
    COMPOSITE_KEY_FEATURE,
    JOIN_BYTES_FEATURE,
    PACK_FEATURE,
    LOSSY_FEATURE,
    FIND_FEATURE,
    SHA256_FEATURE,
    F64_MATH_FEATURE,
    UNICODE_FEATURE,
    REGEX_FEATURE,
    RECURSION_FEATURE,
    TIMESTAMP_TEXT_FEATURE,
    RANDOM_FEATURE,
    RANDOM_OPERATIONS_FEATURE,
    SHOW_FEATURE,
    SORTED_FEATURE,
    MATCH_FEATURE,
    SCHEMA_FEATURE,
    TEXT_EXTEND_FEATURE,
    ROWS_GROW_FEATURE,
    BOXED_FEATURE,
    MEMBER_FEATURE,
    DEEP_FEATURE,
    ELEMENTS_FEATURE,
    CELLS_FEATURE,
    BYTE_ROWS_FEATURE,
    TIMESTAMP_FEATURE,
    DURATION_FEATURE,
    EXTENT_FEATURE,
    ARRAY_FEATURE,
    SHAPE_FEATURE,
    REPEATED_FEATURE,
    EFFECTS_FEATURE,
    ERROR_SET_FEATURE,
    LAUNCHER_IMAGE_FEATURE,
    LAUNCHER_PARTS_FEATURE,
    LAUNCHER_SIGNALS_FEATURE,
    LAUNCHER_WARNINGS_FEATURE,
    TASK_STACK_FEATURE,
    TASK_EFFECT_FEATURE,
    TASK_BRACKET_FEATURE,
    SERVE_LOOPS_FEATURE,
    TASK_STREAM_FEATURE,
    TASK_FILE_FEATURE,
    STDIN_FEATURE,
    ENV_FEATURE,
    WRITES_FEATURE,
    RENAME_FEATURE,
    SEED_FEATURE,
    PATH_FEATURE,
];
const SYSV: &str = "x86_64-linux-gnu-sysv";

mod bench;
pub use bench::{Bench, BenchRefused};
mod contained;
mod large_ints;
pub use large_ints::{LargeInts, SECOND_RUN_COMPONENT, SECOND_RUN_FEATURE};
pub mod refusal;
#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
mod task_probe;
mod tasks;
pub use tasks::build_tasks;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Cranelift,
    Llvm,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cranelift => "cranelift",
            Self::Llvm => "llvm",
        }
    }

    /// Whether native builds exist for this platform.
    pub const PLATFORM: bool = cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu",
        target_pointer_width = "64"
    ));

    /// The backend of a build that names none. It is none, so Rust, where this
    /// compiler has no native backend and runtime of its own.
    pub const DEFAULT: Option<Self> =
        if Self::PLATFORM && cfg!(all(feature = "native-cranelift", feature = "native-images")) {
            Some(Self::Cranelift)
        } else {
            None
        };

    pub fn check(self) -> Result<(), ExecutionFailure> {
        if !Self::PLATFORM {
            return Err(refusal::platform());
        }
        if self == Self::Cranelift && !cfg!(feature = "native-cranelift") {
            return Err(self.unavailable("compiler was built without the native-cranelift feature"));
        }
        Ok(())
    }

    fn unavailable(self, reason: impl std::fmt::Display) -> ExecutionFailure {
        ExecutionFailure::unsupported_target(
            "build",
            "cpu",
            format!("{} backend unavailable: {reason}", self.name()),
        )
    }
}

/// Where the launchers come from.
#[derive(Clone, Copy)]
pub enum Runtime<'a> {
    /// This binary, which has images and nothing else.
    Contained,
    /// A package, and the requirement that says which one to trust.
    Package {
        directory: &'a Path,
        requirement: &'a Path,
    },
}

pub struct Options<'a> {
    pub backend: Backend,
    pub destination: &'a Path,
    pub runtime: Runtime<'a>,
    pub dump_ssa: Option<&'a Path>,
    pub source_root: Option<&'a Path>,
    pub linker: LinkerChoice,
    /// Keep what debuggers and profilers read about the runtime.
    pub symbols: bool,
    /// Contain the evaluator if an Int may leave 64 bits.
    pub large_ints: bool,
}

#[derive(Default)]
pub struct Timings {
    pub lower_verify: Duration,
    pub runtime_validate: Duration,
    pub toolchain_probe: Duration,
    pub object_emit: Duration,
    pub metadata_write: Duration,
    pub link_publish: Duration,
}

pub fn scalar(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    build_entry(linked, options, Mode::Scalar)
}

/// Build with the launcher that the program needs.
pub fn build(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    let mode = if linked.needs_provider() {
        Mode::Provider
    } else {
        Mode::Ordered
    };
    build_entry(linked, options, mode)
}

/// Try loop fusion on eligible array regions, retaining ordered replay.
pub fn build_fused(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    build_entry(linked, options, Mode::Fused)
}

/// Preserve completed typed scalar slots for optional artifact inspection.
pub fn build_snapshots(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    build_entry(linked, options, Mode::Snapshot)
}

/// Build an ordered entry whose stream and file effects need launch grants.
pub fn build_effects(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    build_entry(linked, options, Mode::Provider)
}

enum Mode<'a> {
    Scalar,
    Ordered,
    Fused,
    Snapshot,
    Provider,
    /// The functions of a benchmark, which are lowered already.
    Bench(&'a Bench),
}

fn build_entry(
    linked: &Linked,
    options: &Options<'_>,
    mode: Mode<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    let backend = options.backend;
    backend.check()?;
    let linker = match options.runtime {
        Runtime::Contained => contained::check(backend, options.linker)?,
        Runtime::Package { .. } => options.linker,
    };
    let mut timings = Timings::default();
    let start = Instant::now();
    let emit = |module: Verified<'_>, launcher: Launcher, barriers: &[FusionBarrier]| {
        timings.lower_verify = start.elapsed();
        let stage = |name: &str, error: &dyn std::fmt::Display| {
            format!("{} backend {name}: {error}", backend.name())
        };
        let start = Instant::now();
        let mut requirement = match options.runtime {
            Runtime::Contained => contained::requirement(),
            Runtime::Package { requirement, .. } => {
                load_requirement(requirement).map_err(|e| stage("runtime", &e))?
            }
        };
        for (used, feature, message) in [
            (
                true,
                LAUNCHER_PARTS_FEATURE,
                "launchers whose form a program names",
            ),
            (
                launcher.uses_signals(),
                LAUNCHER_SIGNALS_FEATURE,
                "programs that handle signals",
            ),
            (
                launcher.uses_signals(),
                TASK_BRACKET_FEATURE,
                "task.bracket",
            ),
            (
                crate::composite::scalars::uses_loops(module),
                SERVE_LOOPS_FEATURE,
                "task.serve and task.requestStop",
            ),
            (
                launcher.uses_warnings(),
                LAUNCHER_WARNINGS_FEATURE,
                "programs with warnings",
            ),
            (launcher.uses_text(), "text", "text"),
            (launcher.uses_snapshots(), "snapshot", "snapshots"),
            (
                launcher.uses_array_maps(),
                ARRAY_MAPS_FEATURE,
                "maps over arrays",
            ),
            (
                launcher.uses_entry_axes(),
                ENTRY_AXES_FEATURE,
                "reshapes to a factor of an input axis",
            ),
            (
                launcher.uses_nested_results(),
                NESTED_RESULTS_FEATURE,
                "nested results of array programs",
            ),
            (
                module.libm().contains_key("expf"),
                FLOAT_MATH_FEATURE,
                "F32 softmax",
            ),
            (
                launcher.uses_flat(),
                FLAT_COLLECTION_FEATURE,
                "flat collections",
            ),
            (
                launcher.uses_structured(),
                FLAT_STRUCTURED_FEATURE,
                "structured flat results",
            ),
            (
                // A table inside the program needs the runtime too.
                launcher.uses_flat_text() || !crate::native_ssa::rows::admitted(module).is_empty(),
                FLAT_TEXT_FEATURE,
                "flat text collections and tables",
            ),
            (
                launcher.uses_flat_values() || crate::native_ssa::rows::uses_values(module),
                FLAT_VALUES_FEATURE,
                "variants, Result and nested values",
            ),
            (
                launcher.uses_flat_nested() || crate::native_ssa::rows::uses_nested(module),
                FLAT_NESTED_FEATURE,
                "nested collections and updates in place",
            ),
            (
                crate::native_ssa::rows::uses_moves(module),
                FLAT_MOVES_FEATURE,
                "nested values that move out of their collection",
            ),
            (
                launcher.uses_flat_bytes()
                    || crate::native_ssa::bytes::uses_extended(module, launcher.uses_provider()),
                FLAT_BYTES_FEATURE,
                "operations between String and Bytes",
            ),
            (
                crate::native_ssa::bytes::uses_builder(module),
                BYTES_EXTEND_FEATURE,
                "byte builders",
            ),
            (
                crate::native_ssa::bytes::uses_tokens(module)
                    || crate::native_ssa::rows::uses_join(module),
                TOKENS_FEATURE,
                "joined text and JSON tokens",
            ),
            (
                crate::native_ssa::rows::uses_from_runes(module),
                FROM_RUNES_FEATURE,
                "text made of runes",
            ),
            (
                crate::native_ssa::rows::uses_join_bytes(module),
                JOIN_BYTES_FEATURE,
                "joined Bytes",
            ),
            (
                crate::native_ssa::rows::uses_pack(module),
                PACK_FEATURE,
                "conversions between Bytes and a sequence",
            ),
            (
                crate::native_ssa::bytes::uses_lossy(module),
                LOSSY_FEATURE,
                "replacement of malformed UTF-8",
            ),
            (
                crate::native_ssa::bytes::uses_find(module),
                FIND_FEATURE,
                "a search in Bytes or String",
            ),
            (
                crate::native_ssa::bytes::uses_sha256(module),
                SHA256_FEATURE,
                "SHA-256 digests",
            ),
            (
                !crate::native_ssa::f64_math::admitted(module).is_empty(),
                F64_MATH_FEATURE,
                "the F64 functions of std.math",
            ),
            (
                crate::native_ssa::text::uses_unicode(module),
                UNICODE_FEATURE,
                "upper case, letters, normal forms or graphemes",
            ),
            (
                crate::native_ssa::rows::uses_regex(module),
                REGEX_FEATURE,
                "regular expressions",
            ),
            (
                crate::native_ssa::groups::uses_stack(module),
                RECURSION_FEATURE,
                "functions that call themselves",
            ),
            (
                crate::native_ssa::bytes::uses_timestamp_text(module),
                TIMESTAMP_TEXT_FEATURE,
                "the text of a Timestamp",
            ),
            (
                launcher.uses_keys() || crate::native_ssa::bytes::uses_random(module),
                RANDOM_FEATURE,
                "random keys",
            ),
            (
                crate::native_ssa::bytes::uses_random_operations(module),
                RANDOM_OPERATIONS_FEATURE,
                "making, splitting and saving random keys",
            ),
            (
                crate::native_ssa::rows::uses_show(module),
                SHOW_FEATURE,
                "the text of structured values",
            ),
            (
                crate::native_ssa::rows::uses_sorted(module),
                SORTED_FEATURE,
                "serializeSorted of composite keys and nested values",
            ),
            (
                crate::native_ssa::rows::uses_match(module),
                MATCH_FEATURE,
                "joins of rows by key",
            ),
            (
                launcher.uses_boxes() || module.shared_rows,
                BOXED_FEATURE,
                "recursive types",
            ),
            (
                module.boxed_members,
                MEMBER_FEATURE,
                "recursive errors in error sets",
            ),
            (
                crate::native_ssa::rows::uses_deep(module),
                DEEP_FEATURE,
                "comparisons of recursive values",
            ),
            (
                launcher.uses_elements(),
                ELEMENTS_FEATURE,
                "calls of numeric array helpers",
            ),
            (
                crate::native_ssa::rows::uses_cells(module),
                CELLS_FEATURE,
                "floats and matrix products in array helpers",
            ),
            (
                crate::native_ssa::rows::uses_schema(module),
                SCHEMA_FEATURE,
                "the codecs of std.schema",
            ),
            (
                launcher.uses_composite_keys()
                    || crate::native_ssa::rows::uses_composite_keys(module),
                COMPOSITE_KEY_FEATURE,
                "tables with other keys than Int, Rune or String",
            ),
            (
                crate::native_ssa::text::uses_extend(module),
                TEXT_EXTEND_FEATURE,
                "appending to a String",
            ),
            (
                crate::native_ssa::rows::uses_places(module),
                ROWS_GROW_FEATURE,
                "writing rows in place",
            ),
            (
                launcher.uses_byte_rows() || crate::native_ssa::rows::uses_byte_rows(module),
                BYTE_ROWS_FEATURE,
                "Bytes in collections",
            ),
            (
                launcher.uses_timestamps(),
                TIMESTAMP_FEATURE,
                "Timestamp arguments and results",
            ),
            (
                launcher.uses_durations(),
                DURATION_FEATURE,
                "Duration and Instant at the entry",
            ),
            (
                launcher.uses_named_extents(),
                EXTENT_FEATURE,
                "arguments with a named extent",
            ),
            (
                launcher.uses_arrays(),
                ARRAY_FEATURE,
                "arrays of elements other than Int as arguments",
            ),
            (
                launcher.uses_repeated_sites(),
                REPEATED_FEATURE,
                "failure sites that are stored once",
            ),
            (
                launcher.uses_shapes(),
                SHAPE_FEATURE,
                "arrays of rank two or more and their diagnostics",
            ),
            (
                launcher.uses_bounds(),
                ARRAY_BOUNDS_FEATURE,
                "array arguments whose items have bounds",
            ),
            (
                launcher.uses_error_set(),
                ERROR_SET_FEATURE,
                "error sets that contain IOError",
            ),
            (
                launcher.uses_tasks(),
                TASK_STACK_FEATURE,
                "structured tasks and channels",
            ),
            (
                launcher.uses_tasks() && !launcher.host_effects().is_empty(),
                TASK_EFFECT_FEATURE,
                "effects in programs with tasks",
            ),
            (
                launcher.uses_task_streams(),
                TASK_STREAM_FEATURE,
                "file streams in brackets, serve loops or beside tasks",
            ),
            (
                launcher.uses_task_files(),
                TASK_FILE_FEATURE,
                "withFile in a program with brackets, serve loops or tasks",
            ),
            (
                launcher.host_effects().contains(&"io.stdin"),
                STDIN_FEATURE,
                "standard input",
            ),
            (
                launcher.host_effects().contains(&"env.get"),
                ENV_FEATURE,
                "the environment",
            ),
            (
                launcher.host_effects().contains(&"fs.write"),
                WRITES_FEATURE,
                "std.fs.writeText and tryWriteText",
            ),
            (
                launcher.host_effects().contains(&"fs.rename"),
                RENAME_FEATURE,
                "std.fs.rename and tryRename",
            ),
            (
                launcher.host_effects().contains(&"random.system"),
                SEED_FEATURE,
                "std.random.systemSeed",
            ),
            (
                crate::composite::scalars::uses_paths(module),
                PATH_FEATURE,
                "std.path.join and display",
            ),
        ] {
            if used && !requirement.identity.features.contains(feature) {
                return Err(backend
                    .unavailable(format!("the packaged runtime does not advertise {message}")));
            }
        }
        let launcher_component = if launcher.uses_provider() {
            if !requirement.identity.features.contains(EFFECTS_FEATURE) {
                return Err(backend.unavailable(
                    "the packaged runtime does not advertise ordered effects with general values",
                ));
            }
            if crate::native_ssa::rows::uses_regex(module) {
                REGEX_COMPONENT
            } else if launcher.uses_network() {
                NETWORK_COMPONENT
            } else {
                PROVIDER_COMPONENT
            }
        } else if crate::native_ssa::rows::uses_regex(module) {
            REGEX_COMPONENT
        } else {
            LAUNCHER_COMPONENT
        };
        let ordinary = match mode {
            _ if launcher_component == REGEX_COMPONENT => Err("a program with std.regex"),
            _ if launcher_component != LAUNCHER_COMPONENT => {
                Err("a program with effects, tasks or std.time")
            }
            Mode::Snapshot => Err("a build with --native-snapshots"),
            Mode::Bench(_) => Err("a benchmark"),
            _ => Ok(()),
        };
        let (large_ints, second_run) = large_ints::decide(
            linked,
            module,
            &launcher,
            options.large_ints,
            ordinary,
            || {
                if !requirement.identity.features.contains(SECOND_RUN_FEATURE) {
                    return Err(match options.runtime {
                        Runtime::Contained => contained::NO_SECOND_RUN.into(),
                        Runtime::Package { .. } => "the runtime package has no evaluator".into(),
                    });
                }
                let size = |component| match options.runtime {
                    Runtime::Contained => native_link::loaded_size(contained::image(component)?),
                    Runtime::Package { directory, .. } => {
                        let name = launcher_image(component);
                        let image = runtime_package::verified_bytes(directory, &requirement, &name);
                        native_link::loaded_size(&image?)
                    }
                };
                Ok(size(SECOND_RUN_COMPONENT)?.saturating_sub(size(LAUNCHER_COMPONENT)?))
            },
        );
        let launcher_component = match second_run {
            Some(_) => SECOND_RUN_COMPONENT,
            None => launcher_component,
        };
        requirement.components = BTreeSet::from([launcher_component.into()]);
        let mut launcher_objects = match options.runtime {
            Runtime::Package { directory, .. } if linker != LinkerChoice::Builtin => {
                runtime_package::verified_components(directory, &requirement)
                    .map_err(|e| stage("runtime", &e))?
            }
            _ => Vec::new(),
        };
        requirement.components = BTreeSet::from([CORE.into()]);
        // The builtin linker reads one image instead of the objects.
        let image = if linker == LinkerChoice::Builtin {
            if !requirement
                .identity
                .features
                .contains(LAUNCHER_IMAGE_FEATURE)
            {
                return Err(backend.unavailable(
                    "the runtime package has no launcher images, which --linker builtin needs; use a package that includes them, or another linker",
                ));
            }
            let image = match options.runtime {
                Runtime::Contained => contained::image(launcher_component).map(Cow::Borrowed),
                Runtime::Package { directory, .. } => {
                    let name = launcher_image(launcher_component);
                    runtime_package::verified_bytes(directory, &requirement, &name).map(Cow::Owned)
                }
            };
            Some(image.map_err(|e| stage("runtime", &e))?)
        } else {
            None
        };
        timings.runtime_validate = start.elapsed();

        let start = Instant::now();
        let helper = match (backend, options.runtime) {
            (Backend::Llvm, Runtime::Package { directory, .. }) => {
                if !requirement.identity.features.contains(LLVM_HELPER_FEATURE) {
                    return Err(backend.unavailable(format!(
                        "the runtime package has no {LLVM_HELPER}; use a package that includes it, or --backend cranelift"
                    )));
                }
                let program = runtime_package::verified_tool(directory, &requirement, LLVM_HELPER)
                    .map_err(|e| stage("runtime", &e))?;
                Some(llvm::toolchain::Helper::new(program))
            }
            (Backend::Llvm, Runtime::Contained) => {
                let program = contained::helper().map_err(|why| backend.unavailable(why))?;
                Some(llvm::toolchain::Helper::new(program))
            }
            (Backend::Cranelift, _) => None,
        };
        timings.toolchain_probe = start.elapsed();
        if let Some(path) = options.dump_ssa {
            if same_destination(path, options.destination)? {
                return Err("--dump-ssa and -o must name separate files".into());
            }
            // Keep the project and any preexisting dumps intact.
            let mut dump = module.dump(options.source_root);
            launcher.explain(module, matches!(mode, Mode::Fused), barriers, &mut dump)?;
            write_dump(path, &dump)?;
        }

        let work = tempfile::tempdir().map_err(|e| e.to_string())?;
        let scratch = work
            .path()
            .canonicalize()
            .map_err(|e| stage("resolve build directory", &e))?;
        let scratch_error = |name: &str, error: &dyn std::fmt::Display| {
            stage(
                name,
                &error
                    .to_string()
                    .replace(&*scratch.to_string_lossy(), "<build>"),
            )
        };
        let kernel = scratch.join("kernel.o");
        let admitted = match &launcher {
            launcher if launcher.uses_provider() => {
                crate::composite::scalars::admitted_provider_imports(module)
            }
            launcher if launcher.uses_snapshots() => crate::native_ssa::snapshot::admitted(module),
            launcher if launcher.uses_flat() => crate::native_ssa::launcher::flat::admitted(module),
            launcher if launcher.uses_text() => crate::native_ssa::text::admitted(module),
            _ => Vec::new(),
        };
        let start = Instant::now();
        match helper {
            Some(helper) => {
                let ir = llvm::emit(module, &admitted).map_err(|e| stage("lower LLVM IR", &e))?;
                let path = scratch.join("kernel.ll");
                fs::write(&path, ir).map_err(|e| stage("stage LLVM IR", &e))?;
                helper
                    .compile_object(&path, &kernel, llvm::toolchain::Optimization::O3)
                    .map_err(|e| scratch_error("compile LLVM IR", &e))?;
            }
            None => {
                #[cfg(feature = "native-cranelift")]
                {
                    let bytes = crate::native_ssa::clif::emit(module, &admitted)
                        .map_err(|e| stage("emit object", &e))?;
                    fs::write(&kernel, bytes).map_err(|e| stage("stage object", &e))?;
                }
                #[cfg(not(feature = "native-cranelift"))]
                return Err(
                    backend.unavailable("compiler was built without the native-cranelift feature")
                );
            }
        }
        timings.object_emit = start.elapsed();

        let start = Instant::now();
        let metadata_object = scratch.join("metadata.o");
        let object = launcher.object(module, second_run.as_ref());
        let object = object.map_err(|e| stage("write metadata", &e))?;
        fs::write(&metadata_object, object).map_err(|e| stage("stage metadata", &e))?;
        timings.metadata_write = start.elapsed();

        let start = Instant::now();
        let report = match (&image, options.runtime) {
            (Some(image), _) => native_link::finish(&FinishRequest {
                image,
                emitter_object: &kernel,
                metadata_object: &metadata_object,
                runtime_requirement: &requirement,
                destination: options.destination,
                symbols: options.symbols,
            }),
            (None, Runtime::Contained) => unreachable!("a contained runtime has only images"),
            (None, Runtime::Package { directory, .. }) => {
                launcher_objects.push(metadata_object);
                native_link::link(&LinkRequest {
                    target: TARGET,
                    cpu_policy: CpuPolicy::X86_64Baseline,
                    emitter_object: &kernel,
                    launcher_objects: &launcher_objects,
                    runtime_directory: directory,
                    runtime_requirement: &requirement,
                    destination: options.destination,
                    cc: Path::new("cc"),
                    linker,
                    symbols: options.symbols,
                })
            }
        };
        let mut report = report.map_err(|e| scratch_error("link", &e))?;
        report.launcher = launcher_component;
        report.host_effects = launcher.host_effects();
        report.large_ints = large_ints;
        timings.link_publish = start.elapsed();
        Ok((report, timings))
    };
    match mode {
        Mode::Scalar => {
            linked.with_native_ssa_launcher(|module, _, launcher| emit(module, launcher, &[]))?
        }
        Mode::Snapshot => {
            linked.with_snapshot_launcher(|module, launcher| emit(module, launcher, &[]))?
        }
        Mode::Provider => {
            let mut ordered = linked.ordered_plan()?.ok_or_else(|| {
                ExecutionFailure::unsupported_target(
                    "entry",
                    "native-ssa",
                    "--native-effects requires an ordered host entry",
                )
            })?;
            ordered.erase_origins();
            ordered.with_standalone_provider(|module, launcher| emit(module, launcher, &[]))?
        }
        Mode::Bench(bench) => {
            bench.with_launcher(|module, launcher| emit(module, launcher, &[]))?
        }
        Mode::Ordered | Mode::Fused => linked.with_native_launcher(
            matches!(mode, Mode::Fused),
            options.dump_ssa.is_some(),
            |module, launcher, barriers| emit(module, launcher, barriers),
        )?,
    }
}

fn output_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn write_dump(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let error = |e| format!("write SSA dump {}: {e}", path.display());
    let mut staged = tempfile::NamedTempFile::new_in(output_parent(path)).map_err(error)?;
    staged.write_all(text.as_bytes()).map_err(error)?;
    staged.persist_noclobber(path).map_err(|e| error(e.error))?;
    Ok(())
}

fn same_destination(first: &Path, second: &Path) -> Result<bool, String> {
    fn location(path: &Path) -> Result<std::path::PathBuf, String> {
        let parent = output_parent(path);
        let name = path
            .file_name()
            .ok_or_else(|| format!("invalid output path {}", path.display()))?;
        Ok(parent
            .canonicalize()
            .map_err(|e| format!("{}: {e}", parent.display()))?
            .join(name))
    }
    Ok(location(first)? == location(second)?)
}

fn load_requirement(path: &Path) -> Result<runtime_package::Requirement, String> {
    let bytes =
        fs::read(path).map_err(|e| format!("read trusted requirement {}: {e}", path.display()))?;
    let requirement: runtime_package::Requirement = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid runtime requirement {}: {e}", path.display()))?;
    let identity = &requirement.identity;
    let prefix = concat!("tessera-build:", env!("TESSERA_BUILD_ID"), ";");
    if identity.target != TARGET
        || identity.abi != ABI
        || !identity.features.contains("scalar")
        || !identity.features.contains("array")
        || !identity.toolchain.starts_with(prefix)
    {
        return Err("requirement is not for this Tessera build and the native v1 runtime".into());
    }
    if requirement.components != BTreeSet::from([CORE.into(), LAUNCHER_COMPONENT.into()]) {
        return Err(format!(
            "native runtime requirement must select {CORE} and {LAUNCHER_COMPONENT}"
        ));
    }
    if requirement.available_system_requirements != BTreeSet::from([SYSV.into()]) {
        return Err(format!("native runtime requires system capability {SYSV}"));
    }
    Ok(requirement)
}
