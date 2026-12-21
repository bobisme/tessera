//! Dedicated compiler-side task metadata adapter. This profile never enters
//! the scalar, array or ordered-provider launcher admission paths.
use super::*;
use crate::composite::scalars::native_ssa::continuations::{
    Continuations,
    plan::{self, Group, OwnerAction, Program},
};
use crate::native_ssa::{
    Signature, SiteId, Terminator, Type,
    launcher::{append_count, append_text, json, metadata_assembly, wire},
    storage::{Param, ResultMode},
};
use std::fmt::Write;

#[path = "../../../runtime/native_cpu/launcher_task_wire.rs"]
#[allow(dead_code)] // Compiler validates the wire; the launcher reads its fields.
mod task_wire;

pub(crate) struct TaskLauncher {
    bytes: Vec<u8>,
    kernels: usize,
}

impl Linked {
    pub(crate) fn with_task_launcher<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, TaskLauncher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let ordered = self.scalar_plan()?;
        let source = ordered.scalar_plan();
        let (admission, _) = source.launcher_admission(self)?;
        let compiled = source.lower_continuations(self)?;
        let module = compiled.module.verify().map_err(invalid_ssa)?;
        let storage = module
            .verify_storage(&compiled.contracts)
            .map_err(|error| {
                ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "native SSA storage",
                    error.to_string(),
                )
            })?;
        let launcher = TaskLauncher::new(storage, &compiled, self, admission)?;
        Ok(consume(module, launcher))
    }
}

impl TaskLauncher {
    pub(crate) const FEATURE: &str = task_wire::FEATURE;

    fn new(
        storage: StorageVerified<'_>,
        compiled: &Continuations,
        linked: &Linked,
        admission: ExecutionFailure,
    ) -> Result<Self, ExecutionFailure> {
        let module = storage.ssa();
        let params = [Type::I64, Type::TEXT, Type::I64, Type::TEXT, Type::I64];
        let modes = [
            Param::Scalar,
            Param::Read,
            Param::Scalar,
            Param::Read,
            Param::Scalar,
        ];
        let results = [ResultMode::Scalar; 5];
        for (i, function) in module.functions.iter().enumerate() {
            let Signature {
                params: actual,
                results: out,
                effects,
                ..
            } = &function.signature;
            let Some(contract) = storage.contracts().get(&FunctionId(i)) else {
                return Err(unsupported(
                    "launcher",
                    "task entry lacks a storage contract",
                ));
            };
            if actual != &params
                || out != &[Type::I64; 5]
                || !effects.is_empty()
                || contract.params != modes
                || contract.results != results
                || !function.body.as_ref().is_some_and(|body| {
                    body.blocks.iter().all(|block| {
                        !matches!(
                            block.exit.as_ref().map(|exit| &exit.term),
                            Some(
                                Terminator::Fail { lane: Some(_), .. }
                                    | Terminator::FailPair { .. }
                            )
                        )
                    })
                })
            {
                return Err(unsupported(
                    "launcher",
                    "task entry does not match the effect-free resume ABI",
                ));
            }
        }
        let mut bytes = task_wire::MAGIC.to_vec();
        let declaration = admission
            .declaration
            .map(|span| json(*span))
            .transpose()?
            .unwrap_or_default();
        append_text(&mut bytes, &declaration)?;
        append_count(&mut bytes, compiled.literals.len())?;
        for literal in &compiled.literals {
            append_text(&mut bytes, literal)?;
        }
        append_count(&mut bytes, module.failure_sites.len())?;
        for index in 0..module.failure_sites.len() {
            let failure = module.static_failure(SiteId(index)).ok_or_else(|| {
                unsupported(
                    "launcher",
                    "task entry requires static checked failure diagnostics",
                )
            })?;
            let failure = linked.execution_failure(failure);
            append_text(&mut bytes, &failure.to_string())?;
            append_text(&mut bytes, &json(failure)?)?;
        }
        match &compiled.program {
            Program::Group(root) => {
                bytes.push(0);
                encode_group(&mut bytes, root)?;
            }
            Program::Scope {
                actions,
                result,
                single_yielding_child,
            } => {
                bytes.push(1);
                append_count(&mut bytes, *result)?;
                bytes.push(u8::from(*single_yielding_child));
                append_count(&mut bytes, actions.len())?;
                for action in actions {
                    let (tag, word) = match *action {
                        OwnerAction::Spawn(kernel) => (0, kernel),
                        OwnerAction::Yield => (1, 0),
                        OwnerAction::Cancel(task) => (2, task),
                        OwnerAction::Join(task) => (3, task),
                    };
                    bytes.push(tag);
                    append_count(&mut bytes, word)?;
                }
            }
        }
        let kernels = module.functions.len();
        if task_wire::Metadata::decode(&bytes, kernels).is_none() {
            return Err(unsupported(
                "launcher",
                "invalid or oversized task launcher metadata",
            ));
        }
        Ok(Self { bytes, kernels })
    }

    pub(crate) fn assembly(&self) -> String {
        let mut out = String::from(concat!(
            ".text\n.globl main\n.type main,@function\nmain:\n",
            "  jmp tessera_task_launcher_main_v1\n.size main,.-main\n",
            ".section .rodata\n.balign 8\n.globl tessera_task_entry_count_v1\n",
            ".type tessera_task_entry_count_v1,@object\n",
            ".size tessera_task_entry_count_v1,8\ntessera_task_entry_count_v1:\n",
        ));
        writeln!(out, "  .quad {}", self.kernels).unwrap();
        out.push_str(concat!(
            ".section .data.rel.ro,\"aw\",@progbits\n.balign 8\n",
            ".globl tessera_task_entries_v1\n.type tessera_task_entries_v1,@object\n",
            "tessera_task_entries_v1:\n",
        ));
        for id in 0..self.kernels {
            writeln!(out, "  .quad tessera_fn_{id}").unwrap();
        }
        out.push_str(".size tessera_task_entries_v1,.-tessera_task_entries_v1\n");
        metadata_assembly(&mut out, &self.bytes);
        out
    }
}

fn encode_group(bytes: &mut Vec<u8>, group: &Group) -> Result<(), ExecutionFailure> {
    match group {
        Group::Map { kernel, limit } => {
            bytes.push(0);
            append_count(bytes, *kernel)?;
            append_count(bytes, *limit)
        }
        Group::Both { literal, other } => {
            bytes.push(1);
            append_count(bytes, *literal)?;
            encode_group(bytes, other)
        }
    }
}
