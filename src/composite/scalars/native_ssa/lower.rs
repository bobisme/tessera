use super::{BinaryOp, Block, Operation, Plan, Prepared, text};
use crate::native_ssa::builder::Builder;
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Math, Metadata, Op, SiteId, Terminator, Type, ValueId,
};
use std::ops::Range;

pub(super) struct Lowering<'a> {
    plan: &'a Plan,
    steps: &'a [Prepared<'a>],
    params: Vec<ValueId>,
    slots: Vec<Option<ValueId>>,
    text_presence: Vec<Option<ValueId>>,
}

impl<'a> Lowering<'a> {
    pub(super) fn new(plan: &'a Plan, steps: &'a [Prepared<'a>], params: &[ValueId]) -> Self {
        let mut slots = vec![None; plan.slots.len()];
        slots[0] = params.first().copied();
        Self {
            plan,
            steps,
            params: params.to_vec(),
            slots,
            text_presence: vec![None; plan.slots.len()],
        }
    }

    pub(super) fn region(
        &mut self,
        builder: &mut Builder<'_>,
        block: BlockId,
        range: Range<usize>,
        result: usize,
    ) -> Result<(BlockId, ValueId), Error> {
        let block = self.bindings(builder, block, range)?;
        Ok((block, self.value(result)))
    }

    pub(super) fn value(&self, slot: usize) -> ValueId {
        self.slots[slot].expect("typed region defines the source slot")
    }

    fn step(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
    ) -> Result<ValueId, Error> {
        let step = &self.steps[index];
        let source = self.plan.steps[index].src;
        let metadata = &step.metadata;
        let emit = |builder: &mut Builder<'_>, block, op| one(builder, block, op, metadata);
        match step.op {
            Operation::Argument(index) => Ok(self.params[index]),
            Operation::Constant(value) => emit(builder, *block, Op::Const(value)),
            Operation::Alias => Ok(self.value(source)),
            Operation::I64ToF64 => emit(builder, *block, Op::I64ToF64(self.value(source))),
            Operation::Not => {
                let no = emit(builder, *block, Op::Const(Constant::Bool(false)))?;
                emit(
                    builder,
                    *block,
                    Op::Compare(Compare::Eq, self.value(source), no),
                )
            }
            Operation::Negate(ty) => {
                // A negative zero minuend implements unary minus even for
                // signed zeros: -0 - (+0) is -0; -0 - (-0) is +0.
                let zero = emit(
                    builder,
                    *block,
                    Op::Const(if ty == Type::I64 {
                        Constant::I64(0)
                    } else if ty == Type::F32 {
                        Constant::F32((-0.0_f32).to_bits())
                    } else {
                        Constant::F64((-0.0_f64).to_bits())
                    }),
                )?;
                checked(builder, block, Math::Sub, [zero, self.value(source)], step)
            }
            Operation::Binary {
                rhs,
                op: BinaryOp::Compare(compare),
            } => emit(
                builder,
                *block,
                Op::Compare(compare, self.value(source), self.value(rhs)),
            ),
            Operation::Binary {
                rhs,
                op: BinaryOp::Math { op, ty, promote },
            } => {
                let mut args = [self.value(source), self.value(rhs)];
                for (arg, promote) in args.iter_mut().zip(promote) {
                    if promote {
                        *arg = emit(builder, *block, Op::I64ToF64(*arg))?;
                    }
                }
                if let Some(site) = step.divide_by_zero {
                    let zero = emit(
                        builder,
                        *block,
                        Op::Const(match ty {
                            Type::I64 => Constant::I64(0),
                            Type::F32 => Constant::F32(0),
                            Type::F64 => Constant::F64(0),
                            _ => unreachable!("typed division"),
                        }),
                    )?;
                    let bad = emit(builder, *block, Op::Compare(Compare::Eq, args[1], zero))?;
                    guard(builder, block, bad, site, metadata)?;
                }
                checked(builder, block, op, args, step)
            }
            Operation::Select {
                arms: [yes, no],
                lazy: false,
                ..
            } => emit(
                builder,
                *block,
                Op::Select(
                    self.value(source),
                    self.value(yes.result),
                    self.value(no.result),
                ),
            ),
            Operation::Select {
                arms,
                ty,
                lazy: true,
            } => self.select(builder, block, self.value(source), arms, ty, metadata),
            Operation::ShortCircuit { parts, continue_on } => self.short_circuit(
                builder,
                block,
                self.value(source),
                parts,
                continue_on,
                metadata,
            ),
            Operation::Call {
                callee,
                args,
                result,
                can_fail,
            } => {
                let args = args.iter().map(|&slot| self.value(slot)).collect();
                if !can_fail {
                    return emit(builder, *block, Op::Call(callee, args));
                }
                let success = builder.block(&[result], metadata.clone())?;
                builder.terminate(
                    *block,
                    Terminator::TryCall {
                        callee,
                        args,
                        success,
                    },
                    metadata.clone(),
                )?;
                *block = success;
                Ok(builder.params(success)?[0])
            }
            Operation::Text(op) => text::emit_op(
                op,
                self,
                builder,
                block,
                text::Location {
                    source,
                    destination: index + 1,
                    metadata,
                },
            ),
        }
    }

    pub(super) fn set_text_presence(&mut self, slot: usize, presence: ValueId) {
        self.text_presence[slot] = Some(presence);
    }

    pub(super) fn text_presence(&self, slot: usize) -> ValueId {
        self.text_presence[slot].expect("typed byte slice defines presence")
    }

    pub(super) fn bindings(
        &mut self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        range: Range<usize>,
    ) -> Result<BlockId, Error> {
        for index in self.plan.block_steps(range) {
            if !matches!(
                self.steps[index].op,
                Operation::Text(text::Operation::Elided)
            ) {
                self.slots[index + 1] = Some(self.step(builder, &mut block, index)?);
            }
        }
        Ok(block)
    }

    fn select(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        condition: ValueId,
        arms: &[Block; 2],
        ty: Type,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let yes = builder.block(&[], Metadata::default())?;
        let no = builder.block(&[], Metadata::default())?;
        let join = builder.block(&[ty], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(condition, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        for (arm, entry) in arms.iter().zip([yes, no]) {
            let (end, result) = self.region(builder, entry, arm.steps.clone(), arm.result)?;
            builder.terminate(
                end,
                Terminator::Jump(Edge::new(join, [result])),
                metadata.clone(),
            )?;
        }
        *block = join;
        Ok(builder.params(join)?[0])
    }

    // Logical operators and comparison chains both run the rest of the
    // expression only while the preceding result matches `continue_on`.
    fn short_circuit(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        mut condition: ValueId,
        parts: &[Block],
        continue_on: bool,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let join = builder.block(&[Type::BOOL], metadata.clone())?;
        for part in parts {
            let entry = builder.block(&[], Metadata::default())?;
            let next = Edge::new(entry, []);
            let stop = Edge::new(join, [condition]);
            let (yes, no) = if continue_on {
                (next, stop)
            } else {
                (stop, next)
            };
            builder.terminate(
                *block,
                Terminator::Branch(condition, yes, no),
                metadata.clone(),
            )?;
            (*block, condition) = self.region(builder, entry, part.steps.clone(), part.result)?;
        }
        builder.terminate(
            *block,
            Terminator::Jump(Edge::new(join, [condition])),
            metadata.clone(),
        )?;
        *block = join;
        Ok(builder.params(join)?[0])
    }
}

fn one(
    builder: &mut Builder<'_>,
    block: BlockId,
    op: Op,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    Ok(builder.emit(block, op, metadata.clone())?[0])
}

fn checked(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    op: Math,
    [lhs, rhs]: [ValueId; 2],
    step: &Prepared<'_>,
) -> Result<ValueId, Error> {
    let values = builder.emit(*block, Op::Checked(op, lhs, rhs), step.metadata.clone())?;
    if let Some(site) = step.failure {
        guard(builder, block, values[1], site, &step.metadata)?;
    }
    Ok(values[0])
}

pub(super) fn guard(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    bad: ValueId,
    site: SiteId,
    metadata: &Metadata,
) -> Result<(), Error> {
    let failure = builder.block(&[], Metadata::default())?;
    let next = builder.block(&[], Metadata::default())?;
    builder.terminate(
        *block,
        Terminator::Branch(bad, Edge::new(failure, []), Edge::new(next, [])),
        metadata.clone(),
    )?;
    builder.terminate(
        failure,
        Terminator::Fail { site, lane: None },
        metadata.clone(),
    )?;
    *block = next;
    Ok(())
}
