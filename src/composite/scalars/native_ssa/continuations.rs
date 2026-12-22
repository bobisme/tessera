//! Lower effect-free task groups over an entry's Seq Int from linked typed
//! regions. Every runnable body is a verified scheduler-v1 entry. Scopes use
//! `concurrency.rs` instead.
#![allow(dead_code)] // The packaged launcher does not select this profile yet.

use super::*;
use crate::modules::{ChannelOp, TaskOp};
use crate::native_ssa::{BlockId, Op, Terminator, ValueId, builder::Builder};
use std::collections::BTreeMap;

#[path = "../../../../runtime/native_cpu/task_plan_v1.rs"]
pub(crate) mod plan;
#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[path = "../../../../runtime/native_cpu/task_continuations_v1.rs"]
mod runtime;
#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
mod tests;

use plan::Group;

const FINISH: i64 = 0;

pub(crate) struct Continuations {
    pub(crate) program: Group,
    pub(crate) module: Module,
    pub(crate) contracts: Contracts,
    pub(crate) literals: Vec<String>,
}

struct Compiler<'a> {
    source: &'a Plan,
    linked: &'a Linked,
    module: Module,
    contracts: Contracts,
    literals: Vec<String>,
}

enum Integer {
    Item,
    Constant(i64),
    Alias(usize),
    Checked(Math, usize, usize, SiteId),
}

struct PreparedInteger {
    slot: usize,
    instruction: Integer,
    metadata: Metadata,
}

impl Plan {
    pub(crate) fn lower_continuations(
        &self,
        linked: &Linked,
    ) -> Result<Continuations, ExecutionFailure> {
        self.check_disclosure(false)?;
        if !self.lints().is_empty() || self.extent_signature.is_some() {
            return Err(unsupported(
                "entry",
                "task continuations require a monomorphic entry without warnings",
            ));
        }
        // The launcher of tasks compares nothing with the declared result.
        if self.output_kinds.iter().any(super::extents::fixes) {
            return Err(unsupported("entry", super::extents::REFUSED));
        }
        let mut compiler = Compiler {
            source: self,
            linked,
            module: Module::default(),
            contracts: Contracts::new(),
            literals: vec![],
        };
        // Name the file resource itself, wherever it occurs, rather than an
        // entry shape that an effect-free program could also have.
        if let Some(index) = self.steps.iter().position(|step| {
            matches!(
                step.op,
                ScalarOp::WithFile { .. } | ScalarOp::Channel(ChannelOp::OpenFile, _)
            )
        }) {
            return Err(compiler.refuse(index, "task entries cannot hold files"));
        }
        let Layout::Leaf(result) = self.result_layout else {
            return Err(unsupported("entry", "expected one structured task result"));
        };
        let root = Block {
            steps: 0..self.steps.len(),
            result,
        };
        if !matches!(self.inputs.as_slice(), [Kind::Seq(item)] if **item == Kind::INT) {
            return Err(unsupported("entry", "expected Seq Int input"));
        }
        let program = compiler.group(&root, 0)?;
        compiler
            .module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&compiler.contracts)
            .map_err(text::invalid_storage)?;
        Ok(Continuations {
            program,
            module: compiler.module,
            contracts: compiler.contracts,
            literals: compiler.literals,
        })
    }
}

impl Compiler<'_> {
    fn refuse(&self, index: usize, why: &str) -> ExecutionFailure {
        let step = &self.source.steps[index];
        let mut failure = unsupported(step.op.name(), why);
        failure.declaration = step.origin.clone().map(Box::new);
        failure.call = step.call.clone().map(Box::new);
        self.linked.execution_failure(failure)
    }

    fn metadata(&mut self, index: usize) -> Metadata {
        let step = &self.source.steps[index];
        Metadata {
            origin: Some(self.module.add_origin(mapped_origin(
                Some(self.linked),
                Some(index + 1),
                step.origin.clone(),
                step.call.iter().cloned().collect(),
            ))),
            reason: None,
        }
    }

    fn is_constant(&self, index: usize) -> bool {
        matches!(
            &self.source.steps[index].op,
            ScalarOp::Constant(Scalar::Unit | Scalar::Int(_) | Scalar::String(_), _)
        ) || self.empty_rights(index + 1)
            || self.unit_ascription(index)
    }

    fn unit_ascription(&self, index: usize) -> bool {
        let step = &self.source.steps[index];
        matches!(&step.op, ScalarOp::Ascribe(_, None))
            && self.source.slots[index + 1] == Kind::Unit
            && self.source.slots[step.src] == Kind::Unit
    }

    fn empty_rights(&self, slot: usize) -> bool {
        slot.checked_sub(1).is_some_and(
            |i| matches!(&self.source.steps[i].op, ScalarOp::Collection(items) if items.is_empty()),
        )
    }

    fn result_step(&self, block: &Block) -> Result<usize, ExecutionFailure> {
        let mut steps = self.source.block_steps(block.steps.clone()).peekable();
        while let Some(index) = steps.next() {
            if index + 1 == block.result && steps.peek().is_none() {
                return Ok(index);
            }
            if !self.is_constant(index)
                && !matches!(&self.source.steps[index].op, ScalarOp::Argument(0))
            {
                return Err(self.refuse(index, "task group prelude must be static"));
            }
        }
        Err(unsupported(
            "entry",
            "expected a task region with a local result",
        ))
    }

    fn group(&mut self, block: &Block, depth: usize) -> Result<Group, ExecutionFailure> {
        let index = self.result_step(block)?;
        if depth >= 64 {
            return Err(self.refuse(index, "task group nesting exceeds the task path limit"));
        }
        let step = &self.source.steps[index];
        let ScalarOp::TaskGroup(group) = &step.op else {
            return Err(self.refuse(index, "expected a task group result"));
        };
        if group.deadline.is_some() || !self.empty_rights(group.rights) {
            return Err(self.refuse(
                index,
                "task continuations require empty delegated rights and no deadline",
            ));
        }
        match (group.op, group.bodies.as_slice(), group.limit, group.item) {
            (TaskOp::Both, [left, right], None, None) => {
                let literal = self.result_step(left)?;
                let ScalarOp::Constant(Scalar::String(text), _) = &self.source.steps[literal].op
                else {
                    return Err(self.refuse(
                        literal,
                        "the left task of both must be a total String literal",
                    ));
                };
                let token = self.literals.len();
                self.literals.push(text.to_string());
                let function = self.declare(false)?;
                let metadata = self.metadata(literal);
                self.module
                    .define(function, metadata.clone(), |b| {
                        let block = b.entry();
                        let word = constant(b, block, token as i64, &metadata)?;
                        reply(b, block, FINISH, word, &metadata)
                    })
                    .map_err(invalid_ssa)?;
                Ok(Group::Both {
                    literal: function.0,
                    other: Box::new(self.group(right, depth + 1)?),
                })
            }
            (TaskOp::MapConcurrent, [worker], Some(limit), Some(item)) => {
                if step.src != 0
                    && !matches!(&self.source.steps[step.src - 1].op, ScalarOp::Argument(0))
                {
                    return Err(self.refuse(index, "mapConcurrent must consume the entry Seq Int"));
                }
                let limit = match limit.checked_sub(1).map(|i| &self.source.steps[i].op) {
                    Some(ScalarOp::Constant(Scalar::Int(limit), _))
                        if (1..=256).contains(limit) =>
                    {
                        *limit as usize
                    }
                    _ => {
                        return Err(self.refuse(
                            index,
                            "mapConcurrent requires a static concurrency limit in 1..=256",
                        ));
                    }
                };
                let kernel = self.integer_body(worker, item)?;
                Ok(Group::Map {
                    kernel: kernel.0,
                    limit,
                })
            }
            _ => Err(self.refuse(index, "unsupported task group continuation")),
        }
    }

    fn declare(&mut self, can_fail: bool) -> Result<FunctionId, ExecutionFailure> {
        // Scheduler v1: PC, capture span, inbox tag, inbox span, inbox word.
        // Both spans are unused by this immediate-value profile.
        let id = self
            .module
            .declare(
                format!("task_resume_{}", self.module.functions.len()),
                Signature {
                    params: vec![Type::I64, Type::TEXT, Type::I64, Type::TEXT, Type::I64],
                    results: vec![Type::I64; 5],
                    can_fail,
                    ..Signature::default()
                },
            )
            .map_err(invalid_ssa)?;
        self.contracts.insert(
            id,
            Contract {
                params: vec![
                    Param::Scalar,
                    Param::Read,
                    Param::Scalar,
                    Param::Read,
                    Param::Scalar,
                ],
                results: vec![ResultMode::Scalar; 5],
            },
        );
        Ok(id)
    }

    fn integer_body(&mut self, body: &Block, item: usize) -> Result<FunctionId, ExecutionFailure> {
        let mut steps = Vec::new();
        let mut live = std::collections::BTreeSet::new();
        let mut can_fail = false;
        for index in self.source.block_steps(body.steps.clone()) {
            let step = &self.source.steps[index];
            let operand = |slot| {
                live.contains(&slot).then_some(slot).ok_or_else(|| {
                    self.refuse(
                        index,
                        "task worker may only read its item or local integers",
                    )
                })
            };
            let slot = index + 1;
            let instruction = match &step.op {
                ScalarOp::MapItem if item == slot => Integer::Item,
                ScalarOp::Constant(Scalar::Unit, _) => continue,
                ScalarOp::Ascribe(_, None) if self.unit_ascription(index) => continue,
                _ => match self
                    .source
                    .native_step(index, step, false, false, false, false)
                {
                    Ok(Operation::Constant(Constant::I64(value))) => Integer::Constant(value),
                    Ok(Operation::Alias)
                        if matches!(step.op, ScalarOp::Ascribe(_, None))
                            && self.source.slots[slot] == Kind::INT =>
                    {
                        Integer::Alias(operand(step.src)?)
                    }
                    Ok(Operation::Binary {
                        rhs,
                        op:
                            BinaryOp::Math {
                                op: op @ (Math::Add | Math::Sub | Math::Mul),
                                ty: Type::I64,
                                promote: [false, false],
                            },
                    }) => {
                        let args = [operand(step.src)?, operand(rhs)?];
                        let metadata = self.metadata(index);
                        let site = self
                            .module
                            .add_failure_site(FailureSite {
                                class: step.op.failure_class(),
                                operation: step.op.name().into(),
                                message: Some("integer overflow".into()),
                                origin: metadata.origin,
                            })
                            .map_err(invalid_ssa)?;
                        can_fail = true;
                        steps.push(PreparedInteger {
                            slot,
                            instruction: Integer::Checked(op, args[0], args[1], site),
                            metadata,
                        });
                        live.insert(slot);
                        continue;
                    }
                    _ => {
                        return Err(self
                            .refuse(index, "unsupported integer worker operation or suspension"));
                    }
                },
            };
            live.insert(slot);
            steps.push(PreparedInteger {
                slot,
                instruction,
                metadata: self.metadata(index),
            });
        }
        if !live.contains(&body.result) {
            return Err(unsupported(
                "task worker",
                "expected a local Int worker result",
            ));
        }
        let function = self.declare(can_fail)?;
        self.module
            .define(function, Default::default(), |b| {
                let mut block = b.entry();
                let pc = b.params(block)?[0];
                let mut values = BTreeMap::new();
                for step in steps {
                    let metadata = &step.metadata;
                    let value = match step.instruction {
                        Integer::Item => pc,
                        Integer::Constant(word) => constant(b, block, word, metadata)?,
                        Integer::Alias(slot) => values[&slot],
                        Integer::Checked(op, lhs, rhs, site) => {
                            let values = b.emit(
                                block,
                                Op::Checked(op, values[&lhs], values[&rhs]),
                                metadata.clone(),
                            )?;
                            lower::guard(b, &mut block, values[1], site, metadata)?;
                            values[0]
                        }
                    };
                    values.insert(step.slot, value);
                }
                reply(b, block, FINISH, values[&body.result], &Metadata::default())
            })
            .map_err(invalid_ssa)?;
        Ok(function)
    }
}

fn constant(
    b: &mut Builder<'_>,
    block: BlockId,
    word: i64,
    metadata: &Metadata,
) -> Result<ValueId, crate::native_ssa::Error> {
    Ok(b.emit(block, Op::Const(Constant::I64(word)), metadata.clone())?[0])
}

fn reply(
    b: &mut Builder<'_>,
    block: BlockId,
    action: i64,
    word: ValueId,
    metadata: &Metadata,
) -> Result<(), crate::native_ssa::Error> {
    let action = constant(b, block, action, metadata)?;
    let zero = constant(b, block, 0, metadata)?;
    b.terminate(
        block,
        Terminator::Return(vec![action, word, zero, zero, zero]),
        metadata.clone(),
    )
}
