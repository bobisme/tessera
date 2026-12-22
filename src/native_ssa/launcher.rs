//! Metadata for the distribution-compiled native CPU launcher. No application
//! source or generated Rust is needed to link the metadata to a verified body.
use super::*;
use crate::{ExecutionFailure, modules::Linked};
use std::fmt::Write;

#[path = "../../runtime/native_cpu/launcher_array_wire.rs"]
pub(crate) mod array_wire;
pub(crate) mod explain;
pub(crate) mod flat;
#[path = "../../runtime/native_cpu/provider_wire.rs"]
pub(crate) mod provider_wire;
#[path = "../../runtime/native_cpu/launcher_reuse.rs"]
mod reuse;
#[path = "../../runtime/native_cpu/launcher_wire.rs"]
pub(crate) mod wire;

enum ScalarProfile<'a> {
    Primitive,
    Snapshot,
    Text {
        memory_refusal: Option<ExecutionFailure>,
    },
    Provider {
        payload: &'a [u8],
        inputs: usize,
        result: Type,
    },
}

pub(crate) struct Launcher {
    entry: FunctionId,
    array_functions: Option<usize>,
    text: bool,
    snapshots: bool,
    flat: bool,
    /// The flat metadata uses a structured layout or a two-lane diagnostic.
    structured: bool,
    provider: Option<Vec<&'static str>>,
    bytes: Vec<u8>,
}

impl Launcher {
    pub(crate) fn new(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: ExecutionFailure,
        slots: usize,
    ) -> Result<Self, ExecutionFailure> {
        Self::scalar(
            module,
            entry,
            linked,
            admission,
            slots,
            ScalarProfile::Primitive,
        )
    }

    pub(crate) fn text(
        verified: storage::StorageVerified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: ExecutionFailure,
        slots: usize,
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
            slots,
            ScalarProfile::Text { memory_refusal },
        )
    }

    pub(crate) fn snapshots(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: ExecutionFailure,
        slots: usize,
    ) -> Result<Self, ExecutionFailure> {
        Self::scalar(
            module,
            entry,
            linked,
            admission,
            slots,
            ScalarProfile::Snapshot,
        )
    }

    pub(crate) fn provider(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: ExecutionFailure,
        slots: usize,
        payload: &[u8],
        inputs: usize,
        result: Type,
    ) -> Result<Self, ExecutionFailure> {
        Self::scalar(
            module,
            entry,
            linked,
            admission,
            slots,
            ScalarProfile::Provider {
                payload,
                inputs,
                result,
            },
        )
    }

    fn scalar(
        module: Verified<'_>,
        entry: FunctionId,
        linked: &Linked,
        admission: ExecutionFailure,
        slots: usize,
        profile: ScalarProfile<'_>,
    ) -> Result<Self, ExecutionFailure> {
        let text = matches!(profile, ScalarProfile::Text { .. });
        let snapshots = matches!(profile, ScalarProfile::Snapshot);
        let function = module
            .functions
            .get(entry.0)
            .ok_or_else(|| unsupported("missing entry"))?;
        let host_effects = if let ScalarProfile::Provider {
            payload, result, ..
        } = profile
        {
            let sites = module.failure_sites.len();
            let provider = provider_wire::Provider::decode(payload, tag(result)?, slots, sites)
                .ok_or_else(|| unsupported("invalid standalone provider metadata"))?;
            if provider.result.words() != function.signature.results.len() {
                return Err(unsupported(
                    "provider result metadata does not match the verified ABI",
                ));
            }
            Some(
                ["io.stdout", "io.stderr", "fs.read", "fs.readFile"]
                    .into_iter()
                    .filter(|&name| {
                        let mut sites = provider.sites.iter().flatten();
                        sites.any(|site| site.op.effect() == Some(name))
                    })
                    .collect(),
            )
        } else {
            None
        };
        let provider = host_effects.is_some();
        let (params, result) = if let ScalarProfile::Provider { inputs, result, .. } = profile {
            (&function.signature.params[..inputs], result)
        } else {
            let [result] = function.signature.results.as_slice() else {
                return Err(unsupported("the launcher requires one scalar result"));
            };
            (function.signature.params.as_slice(), *result)
        };
        let mut bytes = match profile {
            ScalarProfile::Primitive => wire::MAGIC,
            ScalarProfile::Text { .. } => wire::TEXT_MAGIC,
            ScalarProfile::Snapshot => wire::SNAPSHOT_MAGIC,
            ScalarProfile::Provider { .. } => wire::PROVIDER_MAGIC,
        }
        .to_vec();
        append_count(&mut bytes, params.len())?;
        append_count(&mut bytes, slots)?;
        append_count(&mut bytes, module.failure_sites.len())?;
        let encode = |ty| {
            if (text || provider) && ty == Type::TEXT {
                Ok(wire::Kind::String)
            } else {
                tag(ty)
            }
        };
        bytes.push(encode(result)? as u8);
        for &param in params {
            bytes.push(encode(param)? as u8);
        }
        append_text(&mut bytes, &admission.message)?;
        let declaration = match admission.declaration {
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
        let admitted = if let ScalarProfile::Provider { payload, .. } = profile {
            append_count(&mut bytes, payload.len())?;
            bytes.extend_from_slice(payload);
            crate::composite::scalars::admitted_provider_imports(module)
        } else if text {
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
            if (!text && !snapshots && !provider && !function.signature.effects.is_empty())
                || ((snapshots || provider)
                    && function
                        .signature
                        .effects
                        .iter()
                        .any(|&effect| effect != Effect::Host))
                || body
                    .value_types
                    .iter()
                    .chain(&function.signature.results)
                    .any(|&ty| {
                        matches!(ty, Type::Buffer(_)) && (!(text || provider) || ty != Type::TEXT)
                    })
            {
                return Err(unsupported(
                    "the scalar launcher does not admit buffer or effectful functions",
                ));
            }
            if body.blocks.iter().any(|block| {
                matches!(
                    block.exit.as_ref().map(|exit| &exit.term),
                    Some(Terminator::Fail { lane: Some(_), .. } | Terminator::FailPair { .. }),
                )
            }) {
                return Err(unsupported(
                    "the scalar launcher does not admit dynamic failure lanes",
                ));
            }
        }
        for index in 0..module.failure_sites.len() {
            let failure = module
                .static_failure(SiteId(index))
                .or_else(|| {
                    provider
                        .then(|| {
                            module.failure_with_message(
                                SiteId(index),
                                "missing native provider diagnostic",
                            )
                        })
                        .flatten()
                })
                .ok_or_else(|| {
                    unsupported(
                        "the scalar launcher requires a static diagnostic at every failure site",
                    )
                })?;
            let failure = linked.execution_failure(failure);
            append_text(&mut bytes, &failure.to_string())?;
            append_text(&mut bytes, &json(failure)?)?;
        }
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(unsupported("launcher metadata exceeds its size limit"));
        }
        Ok(Self {
            entry,
            bytes,
            array_functions: None,
            text,
            snapshots,
            flat: false,
            structured: false,
            provider: host_effects,
        })
    }

    pub(crate) fn array(functions: usize, bytes: Vec<u8>) -> Result<Self, ExecutionFailure> {
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(unsupported("launcher metadata exceeds its size limit"));
        }
        Ok(Self {
            entry: FunctionId(0),
            array_functions: Some(functions),
            bytes,
            text: false,
            snapshots: false,
            flat: false,
            structured: false,
            provider: None,
        })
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

    pub(crate) fn uses_provider(&self) -> bool {
        self.provider.is_some()
    }

    /// File and stream entries need more than the original stdio launcher.
    pub(crate) fn uses_files(&self) -> bool {
        self.host_effects()
            .iter()
            .any(|effect| effect.starts_with("fs."))
    }

    pub(crate) fn host_effects(&self) -> Vec<&'static str> {
        self.provider.clone().unwrap_or_default()
    }

    /// Assemble this source into a metadata `.o` (e.g. `cc -c metadata.s`).
    /// All program data is numeric byte literals; only the verified dense
    /// entry ID can appear in assembler syntax or symbol names.
    pub(crate) fn assembly(&self) -> String {
        let mut out = String::from(concat!(
            ".text\n.globl tessera_launcher_entry_v1\n",
            ".type tessera_launcher_entry_v1,@function\n",
            "tessera_launcher_entry_v1:\n",
        ));
        match self.array_functions {
            None => writeln!(out, "  jmp tessera_fn_{}", self.entry.0).unwrap(),
            Some(0) => out.push_str("  mov $2,%eax\n  ret\n"),
            Some(count) => {
                writeln!(
                    out,
                    concat!(
                        "  mov (%rdi),%rax\n  cmp ${},%rax\n  jae .Lbad\n",
                        "  add $8,%rdi\n  lea .Ldispatch(%rip),%r8\n",
                        "  movslq (%r8,%rax,4),%rax\n  add %r8,%rax\n  jmp *%rax\n",
                        ".Lbad:\n  mov $2,%eax\n  ret\n.balign 4\n.Ldispatch:",
                    ),
                    count
                )
                .unwrap();
                for id in 0..count {
                    writeln!(out, "  .long .Lfn{id}-.Ldispatch").unwrap();
                }
                for id in 0..count {
                    writeln!(out, ".Lfn{id}:\n  jmp tessera_fn_{id}").unwrap();
                }
            }
        }
        out.push_str(".size tessera_launcher_entry_v1,.-tessera_launcher_entry_v1\n");
        metadata_assembly(&mut out, &self.bytes);
        out
    }
}

pub(crate) fn metadata_assembly(out: &mut String, bytes: &[u8]) {
    writeln!(
        out,
        concat!(
            ".section .rodata\n.balign 8\n",
            ".globl tessera_launcher_metadata_size_v1\n",
            ".type tessera_launcher_metadata_size_v1,@object\n",
            "tessera_launcher_metadata_size_v1:\n  .quad {}\n",
            ".size tessera_launcher_metadata_size_v1,8\n",
            ".globl tessera_launcher_metadata_v1\n",
            ".type tessera_launcher_metadata_v1,@object\n",
            "tessera_launcher_metadata_v1:",
        ),
        bytes.len()
    )
    .unwrap();
    for chunk in bytes.chunks(24) {
        out.push_str("  .byte ");
        for (index, byte) in chunk.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            write!(out, "{byte}").unwrap();
        }
        out.push('\n');
    }
    out.push_str(concat!(
        ".size tessera_launcher_metadata_v1,.-tessera_launcher_metadata_v1\n",
        ".section .note.GNU-stack,\"\",@progbits\n",
    ));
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
        Type::Buffer(_) | Type::Scalar(super::Scalar::Utf8 | super::Scalar::Rows) => Err(
            unsupported("the scalar launcher does not admit buffer input or output"),
        ),
    }
}

pub(crate) fn append_count(bytes: &mut Vec<u8>, count: usize) -> Result<(), ExecutionFailure> {
    let count =
        u32::try_from(count).map_err(|_| unsupported("launcher metadata count is out of range"))?;
    bytes.extend_from_slice(&count.to_le_bytes());
    Ok(())
}

pub(crate) fn append_text(bytes: &mut Vec<u8>, text: &str) -> Result<(), ExecutionFailure> {
    if text.len() > wire::MAX_METADATA_BYTES.saturating_sub(bytes.len() + 4) {
        return Err(unsupported("launcher metadata exceeds its size limit"));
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
