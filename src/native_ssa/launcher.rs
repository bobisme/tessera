//! Metadata for the distribution-compiled native CPU launcher. No application
//! source or generated Rust is needed to link the metadata to a verified body.
use super::*;
use crate::{ExecutionFailure, modules::Linked};

#[path = "../../runtime/native_cpu/launcher_array_wire.rs"]
pub(crate) mod array_wire;
mod bench;
pub(crate) mod explain;
pub(crate) mod flat;
#[path = "../../runtime/native_cpu/launcher_lifetimes.rs"]
mod lifetimes;
pub(crate) mod object;
#[path = "../../runtime/native_cpu/provider_wire.rs"]
pub(crate) mod provider_wire;
#[path = "../../runtime/native_cpu/launcher_wire.rs"]
pub(crate) mod wire;

enum ScalarProfile {
    Primitive,
    Snapshot,
    Text {
        memory_refusal: Option<ExecutionFailure>,
    },
}

/// What every form of a scalar entry tells its launcher.
pub(crate) struct Admission {
    /// How a refused argument is reported, without the reason.
    pub(crate) input: ExecutionFailure,
    pub(crate) slots: usize,
    /// Warnings of the compiler, which each successful run prints.
    pub(crate) warnings: Vec<String>,
}

pub(crate) struct Launcher {
    entry: FunctionId,
    array_functions: Option<usize>,
    array_maps: bool,
    entry_axes: bool,
    /// An input of an array program has items with bounds.
    array_bounds: bool,
    /// The result of an array program has nested records or tuples.
    nested_results: bool,
    text: bool,
    snapshots: bool,
    flat: bool,
    /// The flat metadata uses a structured layout or a two-lane diagnostic.
    structured: bool,
    provider: Option<Vec<&'static str>>,
    /// The functions of spawned tasks, by number, if the entry has scopes.
    tasks: Option<Vec<usize>>,
    /// The entry returns an error set that may wrap an I/O error.
    error_set: bool,
    /// Some step makes a file stream.
    streams: bool,
    /// Some step opens a file with `withFile`.
    files: bool,
    warnings: Vec<String>,
    /// The two functions of a benchmark.
    bench: Option<[usize; 2]>,
    bytes: Vec<u8>,
}

impl Launcher {
    /// Whether the metadata has this text.
    pub(crate) fn mentions(&self, text: &str) -> bool {
        self.bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    }
}

impl Launcher {
    pub(crate) fn new(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: Admission,
    ) -> Result<Self, ExecutionFailure> {
        Self::scalar(module, entry, linked, admission, ScalarProfile::Primitive)
    }

    pub(crate) fn text(
        verified: storage::StorageVerified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: Admission,
        memory_refusal: Option<ExecutionFailure>,
    ) -> Result<Self, ExecutionFailure> {
        let contract = verified.contracts().get(&entry).ok_or_else(|| {
            unsupported("the text launcher requires a storage contract for its entry")
        })?;
        if contract
            .params
            .iter()
            .any(|mode| !matches!(mode, storage::Param::Scalar | storage::Param::Read))
            || !matches!(
                contract.results.as_slice(),
                [storage::ResultMode::Scalar] | [text::OWNED_TEXT]
            )
        {
            return Err(unsupported(
                "the text launcher requires read loans and independent results",
            ));
        }
        Self::scalar(
            verified.ssa(),
            entry,
            linked,
            admission,
            ScalarProfile::Text { memory_refusal },
        )
    }

    pub(crate) fn snapshots(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: Admission,
    ) -> Result<Self, ExecutionFailure> {
        Self::scalar(module, entry, linked, admission, ScalarProfile::Snapshot)
    }

    fn scalar(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: Admission,
        profile: ScalarProfile,
    ) -> Result<Self, ExecutionFailure> {
        let text = matches!(profile, ScalarProfile::Text { .. });
        let snapshots = matches!(profile, ScalarProfile::Snapshot);
        let function = module
            .functions
            .get(entry.0)
            .ok_or_else(|| unsupported("missing entry"))?;
        let [result] = function.signature.results.as_slice() else {
            return Err(unsupported("the launcher requires one scalar result"));
        };
        let params = &function.signature.params;
        let mut bytes = match profile {
            ScalarProfile::Primitive => wire::MAGIC,
            ScalarProfile::Text { .. } => wire::TEXT_MAGIC,
            ScalarProfile::Snapshot => wire::SNAPSHOT_MAGIC,
        }
        .to_vec();
        append_count(&mut bytes, params.len())?;
        append_count(&mut bytes, admission.slots)?;
        append_count(&mut bytes, module.failure_sites.len())?;
        let encode = |ty| {
            if text && ty == Type::TEXT {
                Ok(wire::Kind::String)
            } else {
                tag(ty)
            }
        };
        bytes.push(encode(*result)? as u8);
        for &param in params {
            bytes.push(encode(param)? as u8);
        }
        append_text(&mut bytes, &admission.input.message)?;
        let declaration = match admission.input.declaration {
            Some(span) => json(*span)?,
            None => String::new(),
        };
        append_text(&mut bytes, &declaration)?;
        if let ScalarProfile::Text { memory_refusal } = &profile {
            if let Some(failure) = memory_refusal {
                append_text(&mut bytes, &failure.to_string())?;
                append_text(&mut bytes, &json(failure)?)?;
            } else {
                append_text(&mut bytes, "")?;
                append_text(&mut bytes, "")?;
            }
        }
        if snapshots {
            let locations: Vec<_> = module
                .origins
                .iter()
                .enumerate()
                .filter_map(|(i, origin)| {
                    origin.graph_slot.map(|slot| {
                        serde_json::json!({
                            "slot": slot,
                            "origin": i,
                            "declaration": origin.operation,
                            "inlined_at": origin.inlined_at,
                        })
                    })
                })
                .collect();
            append_text(&mut bytes, &json(locations)?)?;
        }
        let admitted = if text {
            text::admitted(module)
        } else if snapshots {
            snapshot::admitted(module)
        } else {
            Vec::new()
        };
        for function in &module.functions {
            let Some(body) = &function.body else {
                if admitted.contains(&(function.name.as_str(), &function.signature)) {
                    continue;
                }
                return Err(unsupported(
                    "the launcher does not admit this external call",
                ));
            };
            if (!text && !snapshots && !function.signature.effects.is_empty())
                || (snapshots
                    && function
                        .signature
                        .effects
                        .iter()
                        .any(|&effect| effect != Effect::Host))
                || body
                    .value_types
                    .iter()
                    .chain(&function.signature.results)
                    .any(|&ty| matches!(ty, Type::Buffer(_)) && (!text || ty != Type::TEXT))
            {
                return Err(unsupported(
                    "the scalar launcher does not admit buffer or effectful functions",
                ));
            }
            if body.blocks.iter().any(|block| {
                let failure = block.exit.as_ref().and_then(|exit| exit.term.failure());
                failure.is_some_and(|(_, lanes)| !lanes.is_empty())
            }) {
                return Err(unsupported(
                    "the scalar launcher does not admit dynamic failure lanes",
                ));
            }
        }
        for index in 0..module.failure_sites.len() {
            let failure = module.static_failure(SiteId(index)).ok_or_else(|| {
                unsupported(
                    "the scalar launcher requires a static diagnostic at every failure site",
                )
            })?;
            let failure = linked.execution_failure(failure);
            append_text(&mut bytes, &failure.to_string())?;
            append_text(&mut bytes, &json(failure)?)?;
        }
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(metadata_too_large());
        }
        Ok(Self {
            entry,
            bytes,
            array_functions: None,
            array_maps: false,
            entry_axes: false,
            array_bounds: false,
            nested_results: false,
            text,
            snapshots,
            flat: false,
            structured: false,
            provider: None,
            tasks: None,
            error_set: false,
            streams: false,
            files: false,
            warnings: admission.warnings,
            bench: None,
        })
    }

    pub(crate) fn array(
        functions: usize,
        [maps, entry_axes, array_bounds, nested_results]: [bool; 4],
        bytes: Vec<u8>,
    ) -> Result<Self, ExecutionFailure> {
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(metadata_too_large());
        }
        Ok(Self {
            entry: FunctionId(0),
            array_functions: Some(functions),
            array_maps: maps,
            entry_axes,
            array_bounds,
            nested_results,
            bytes,
            text: false,
            snapshots: false,
            flat: false,
            structured: false,
            provider: None,
            tasks: None,
            error_set: false,
            streams: false,
            files: false,
            // The interpreter has none for these entries either.
            warnings: Vec::new(),
            bench: None,
        })
    }

    pub(crate) fn uses_array_maps(&self) -> bool {
        self.array_maps
    }

    pub(crate) fn uses_entry_axes(&self) -> bool {
        self.entry_axes
    }

    pub(crate) fn uses_nested_results(&self) -> bool {
        self.nested_results
    }

    pub(crate) fn uses_text(&self) -> bool {
        self.text
    }

    pub(crate) fn uses_snapshots(&self) -> bool {
        self.snapshots
    }

    pub(crate) fn uses_flat(&self) -> bool {
        self.flat
    }

    pub(crate) fn uses_structured(&self) -> bool {
        self.structured
    }

    pub(crate) fn uses_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    pub(crate) fn uses_error_set(&self) -> bool {
        self.error_set
    }

    pub(crate) fn uses_provider(&self) -> bool {
        self.provider.is_some()
    }

    pub(crate) fn uses_network(&self) -> bool {
        self.host_effects()
            .iter()
            .any(|name| name.starts_with("net."))
    }

    pub(crate) fn with_tasks(self, tasks: Option<Vec<usize>>) -> Self {
        Self { tasks, ..self }
    }

    /// The same program in a launcher that handles signals.
    pub(crate) fn with_signals(mut self) -> Self {
        assert!(self.bytes.starts_with(wire::PROVIDER_MAGIC));
        self.bytes[..wire::STOP_MAGIC.len()].copy_from_slice(wire::STOP_MAGIC);
        self
    }

    pub(crate) fn uses_signals(&self) -> bool {
        self.bytes.starts_with(wire::STOP_MAGIC)
    }

    pub(crate) fn uses_tasks(&self) -> bool {
        self.tasks.is_some()
    }

    /// Whether a bracket, a serve loop or a task may read a file stream.
    pub(crate) fn uses_task_streams(&self) -> bool {
        self.streams && self.uses_tasks()
    }

    /// The same for `withFile`.
    pub(crate) fn uses_task_files(&self) -> bool {
        self.files && self.uses_tasks()
    }

    pub(crate) fn host_effects(&self) -> Vec<&'static str> {
        self.provider.clone().unwrap_or_default()
    }

    /// The object that links this metadata and its entry shim to a kernel.
    /// This is where function numbers become calls of the launcher.
    pub(crate) fn object(
        &self,
        module: Verified<'_>,
        second_run: Option<&object::SecondRun>,
    ) -> Result<Vec<u8>, String> {
        let called = match (self.bench, self.array_functions) {
            (Some(functions), _) => functions.to_vec(),
            (None, None) => vec![self.entry.0],
            (None, Some(count)) => (0..count).collect(),
        };
        let called = called.iter().chain(self.tasks.iter().flatten());
        module
            .openings(called.map(|&id| FunctionId(id)))
            .map_err(|error| error.to_string())?;
        let shim = match (self.bench, self.array_functions) {
            (Some(functions), _) => object::Shim::Pair(functions),
            (None, None) => object::Shim::Entry(self.entry.0),
            (None, Some(count)) => object::Shim::Select(count),
        };
        // A launcher with a provider always refers to the bodies of tasks, and
        // programs with regular expressions have such a launcher.
        let bodies = self.tasks.as_deref().unwrap_or_default();
        let provider = self.uses_provider() || super::rows::uses_regex(module);
        let bodies = provider.then_some(bodies);
        if !self.uses_warnings() {
            return object::write(shim, bodies, &self.bytes, second_run);
        }
        let metadata = wire::join_warnings(&self.warnings.join("\n"), &self.bytes);
        if metadata.len() > wire::MAX_METADATA_BYTES {
            return Err(metadata_too_large().message);
        }
        object::write(shim, bodies, &metadata, second_run)
    }
}

fn unsupported(message: &str) -> ExecutionFailure {
    ExecutionFailure::unsupported_target("launcher", "native-ssa", message)
}

pub(crate) fn tag(ty: Type) -> Result<wire::Kind, ExecutionFailure> {
    match ty {
        Type::I64 => Ok(wire::Kind::I64),
        Type::F32 => Ok(wire::Kind::F32),
        Type::F64 => Ok(wire::Kind::F64),
        Type::BOOL => Ok(wire::Kind::Bool),
        Type::Buffer(_)
        | Type::Scalar(super::Scalar::Utf8 | super::Scalar::Rows | super::Scalar::Byte) => Err(
            unsupported("the scalar launcher does not admit buffer input or output"),
        ),
    }
}

fn metadata_too_large() -> ExecutionFailure {
    unsupported(&format!(
        "this program is too large for the native backends: the diagnostics of its possible failures take more than {} bytes. Every call is expanded in place, so calling large functions from fewer places helps. The Rust backend has no such limit",
        wire::MAX_METADATA_BYTES
    ))
}

pub(crate) fn append_count(bytes: &mut Vec<u8>, count: usize) -> Result<(), ExecutionFailure> {
    let count =
        u32::try_from(count).map_err(|_| unsupported("launcher metadata count is out of range"))?;
    bytes.extend_from_slice(&count.to_le_bytes());
    Ok(())
}

pub(crate) fn append_text(bytes: &mut Vec<u8>, text: &str) -> Result<(), ExecutionFailure> {
    if text.len() > wire::MAX_METADATA_BYTES.saturating_sub(bytes.len() + 4) {
        return Err(metadata_too_large());
    }
    append_count(bytes, text.len())?;
    bytes.extend_from_slice(text.as_bytes());
    Ok(())
}

pub(crate) fn json(value: impl serde::Serialize) -> Result<String, ExecutionFailure> {
    serde_json::to_value(value)
        .map(|value| value.to_string())
        .map_err(|error| unsupported(&format!("cannot encode launcher diagnostic: {error}")))
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;
