//! Lower from typed scalar slots, never from Tessera source text.
use super::{Binary, Block, Kind, Plan, Scalar, ScalarOp, Step, Unary};
use crate::composite::native_entry::{invalid_ssa, unsupported};
use crate::modules::Linked;
use crate::native_ssa::{
    Compare, Constant, FailureSite, FunctionId, Math, Metadata, Module, Origin, Signature, SiteId,
    Terminator, Type,
};
use crate::products::Layout;
use crate::{ExecutionFailure, SourceSpan};

mod lower;

#[derive(Clone, Copy)]
enum Operation<'a> {
    Argument(usize),
    Constant(Constant),
    Alias,
    I64ToF64,
    Negate(Type),
    Not,
    Binary {
        rhs: usize,
        op: BinaryOp,
    },
    Select {
        arms: &'a [Block; 2],
        ty: Type,
        lazy: bool,
    },
    ShortCircuit {
        parts: &'a [Block],
        continue_on: bool,
    },
}

#[derive(Clone, Copy)]
enum BinaryOp {
    Compare(Compare),
    Math {
        op: Math,
        ty: Type,
        promote: [bool; 2],
    },
}

struct Prepared<'a> {
    op: Operation<'a>,
    metadata: Metadata,
    failure: Option<SiteId>,
    divide_by_zero: Option<SiteId>,
}

impl Plan {
    #[allow(dead_code)] // Used by the precompiled launcher metadata path.
    pub(in crate::composite) fn launcher_admission(
        &self,
        linked: &Linked,
    ) -> Result<(ExecutionFailure, usize), ExecutionFailure> {
        if !self.lints().is_empty() {
            return Err(unsupported(
                "launcher",
                "the launcher does not admit scalar plans with warnings",
            ));
        }
        Ok((
            linked.execution_failure(self.input_failure(String::new())),
            self.slots.len(),
        ))
    }

    pub(in crate::composite) fn lower_native_ssa(
        &self,
        linked: Option<&Linked>,
    ) -> Result<(Module, FunctionId), ExecutionFailure> {
        self.check_disclosure(false)?;
        let signature_error = |message: String| {
            let mut failure = unsupported("entry", message);
            failure.declaration = self.signature.clone().map(Box::new);
            remap(linked, failure)
        };
        let (Layout::Leaf(result), [output]) = (&self.result_layout, self.output_kinds.as_slice())
        else {
            return Err(signature_error(
                "native SSA requires one scalar result".into(),
            ));
        };
        let result_type = plain_type(output).ok_or_else(|| {
            signature_error(format!("native SSA does not support result type {output}"))
        })?;
        let params = self
            .inputs
            .iter()
            .map(|kind| {
                plain_type(kind).ok_or_else(|| {
                    signature_error(format!("native SSA does not support input type {kind}"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        // Classify the entire typed plan, including every lazy region, before
        // starting code generation. Folding must not hide unsupported work.
        let steps = self
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                self.native_step(index, step).map_err(|why| {
                    let mut failure = unsupported(
                        step.op.name(),
                        format!(
                            "native SSA does not support scalar operation '{}': {why}",
                            step.op.name(),
                        ),
                    );
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                    remap(linked, failure)
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut module = Module::default();
        let entry_metadata = Metadata {
            origin: Some(module.add_origin(mapped_origin(
                linked,
                (!params.is_empty()).then_some(0),
                self.signature.clone(),
                vec![],
            ))),
            reason: None,
        };
        let steps = self
            .steps
            .iter()
            .zip(steps)
            .enumerate()
            .map(|(index, (step, op))| {
                let origin = module.add_origin(mapped_origin(
                    linked,
                    Some(index + 1),
                    step.origin.clone(),
                    step.call.iter().cloned().collect(),
                ));
                let mut site = |message: &str| {
                    module
                        .add_failure_site(FailureSite {
                            class: step.op.failure_class(),
                            operation: step.op.name().into(),
                            message: Some(message.into()),
                            origin: Some(origin),
                        })
                        .map_err(invalid_ssa)
                };
                let (failure, divide_by_zero) = op.failures();
                Ok(Prepared {
                    op,
                    metadata: Metadata {
                        origin: Some(origin),
                        reason: None,
                    },
                    failure: failure.map(&mut site).transpose()?,
                    divide_by_zero: divide_by_zero.map(&mut site).transpose()?,
                })
            })
            .collect::<Result<Vec<_>, ExecutionFailure>>()?;
        let name = linked
            .and_then(|source| source.entry_name.as_deref())
            .unwrap_or("entry");
        let entry = module
            .declare(
                name,
                Signature {
                    params,
                    results: vec![result_type],
                    can_fail: !module.failure_sites.is_empty(),
                    ..Signature::default()
                },
            )
            .map_err(invalid_ssa)?;
        module
            .define(entry, entry_metadata.clone(), |builder| {
                let start = builder.entry();
                let mut lowering = lower::Lowering::new(self, &steps, builder.params(start)?);
                let (block, value) = lowering.region(builder, start, 0..steps.len(), *result)?;
                let metadata = result.checked_sub(1).map_or_else(
                    || entry_metadata.clone(),
                    |index| steps[index].metadata.clone(),
                );
                builder.terminate(block, Terminator::Return(vec![value]), metadata)
            })
            .map_err(invalid_ssa)?;
        Ok((module, entry))
    }

    fn native_step<'a>(&self, index: usize, step: &'a Step) -> Result<Operation<'a>, &'static str> {
        let source = &self.slots[step.src];
        let kind = &self.slots[index + 1];
        let result = || scalar_type(kind).ok_or("result is not a native scalar");
        Ok(match &step.op {
            ScalarOp::Argument(index) => Operation::Argument(*index),
            ScalarOp::Constant(Scalar::Int(value), _) => Operation::Constant(Constant::I64(*value)),
            ScalarOp::Constant(Scalar::Bool(value), _) => {
                Operation::Constant(Constant::Bool(*value))
            }
            ScalarOp::Constant(Scalar::Real(value), _) => {
                Operation::Constant(Constant::F64(value.to_bits()))
            }
            ScalarOp::Constant(Scalar::F32(value), _) => {
                Operation::Constant(Constant::F32(value.to_bits()))
            }
            ScalarOp::Ascribe(..)
                if plain_type(kind).is_some() && scalar_type(source) == plain_type(kind) =>
            {
                Operation::Alias
            }
            ScalarOp::Unary(Unary::Neg) => Operation::Negate(result()?),
            ScalarOp::Unary(Unary::Not) => Operation::Not,
            ScalarOp::Unary(Unary::ToReal) if source.integer() => Operation::I64ToF64,
            ScalarOp::Unary(Unary::ToReal) if *source == Kind::Real => Operation::Alias,
            ScalarOp::Binary(op, rhs) => {
                let lhs = step.src;
                let types = [source, &self.slots[*rhs]].map(scalar_type);
                if let Some(cmp) = comparison(*op) {
                    if types[0].is_none() || types[0] != types[1] {
                        return Err("comparison needs two native scalars of the same type");
                    }
                    Operation::Binary {
                        rhs: *rhs,
                        op: BinaryOp::Compare(cmp),
                    }
                } else {
                    let math = match op {
                        Binary::Add => Math::Add,
                        Binary::Sub => Math::Sub,
                        Binary::Mul => Math::Mul,
                        Binary::Div | Binary::Quotient => Math::Div,
                        _ => return Err("operation is outside the native scalar subset"),
                    };
                    let ty = result()?;
                    let promote =
                        types.map(|operand| ty == Type::F64 && operand == Some(Type::I64));
                    for (slot, cast) in [lhs, *rhs].into_iter().zip(promote) {
                        if cast && !self.exact_real_promotion(slot) {
                            return Err(
                                "implicit Int to Real conversion could issue a precision warning",
                            );
                        }
                    }
                    Operation::Binary {
                        rhs: *rhs,
                        op: BinaryOp::Math {
                            op: math,
                            ty,
                            promote,
                        },
                    }
                }
            }
            ScalarOp::Select { arms, lazy } => Operation::Select {
                arms,
                ty: result()?,
                lazy: *lazy,
            },
            ScalarOp::Logical { rhs, and } => Operation::ShortCircuit {
                parts: std::slice::from_ref(rhs),
                continue_on: *and,
            },
            ScalarOp::Chain(parts) => Operation::ShortCircuit {
                parts,
                continue_on: true,
            },
            _ => return Err("operation is outside the native scalar subset"),
        })
    }

    fn exact_real_promotion(&self, slot: usize) -> bool {
        const LIMIT: i64 = 1 << 53;
        if let Kind::Int(Some((min, max))) = self.slots[slot] {
            return min >= -LIMIT && max <= LIMIT;
        }
        slot.checked_sub(1).is_some_and(|i| {
            matches!(self.steps[i].op, ScalarOp::Constant(Scalar::Int(value), _) if (-LIMIT..=LIMIT).contains(&value))
        })
    }
}

impl Operation<'_> {
    fn failures(self) -> (Option<&'static str>, Option<&'static str>) {
        match self {
            Self::Negate(Type::I64) => (Some("integer overflow"), None),
            Self::Binary {
                op: BinaryOp::Math { op, ty, .. },
                ..
            } => {
                let message = match ty {
                    Type::I64 => "integer overflow",
                    Type::F32 => "non-finite F32 value",
                    Type::F64 => "non-finite Real value",
                    _ => unreachable!("typed arithmetic result"),
                };
                (
                    Some(message),
                    (op == Math::Div).then_some("division by zero"),
                )
            }
            _ => (None, None),
        }
    }
}

fn comparison(op: Binary) -> Option<Compare> {
    Some(match op {
        Binary::Equal => Compare::Eq,
        Binary::Unequal => Compare::Ne,
        Binary::Less => Compare::Lt,
        Binary::LessEqual => Compare::Le,
        Binary::Greater => Compare::Gt,
        Binary::GreaterEqual => Compare::Ge,
        _ => return None,
    })
}

fn plain_type(kind: &Kind) -> Option<Type> {
    if matches!(kind, Kind::Int(Some(_))) {
        return None;
    }
    scalar_type(kind)
}

fn scalar_type(kind: &Kind) -> Option<Type> {
    match kind {
        Kind::Int(_) => Some(Type::I64),
        Kind::Bool => Some(Type::BOOL),
        Kind::Real => Some(Type::F64),
        Kind::F32 => Some(Type::F32),
        _ => None,
    }
}

fn remap(linked: Option<&Linked>, failure: ExecutionFailure) -> ExecutionFailure {
    match linked {
        Some(linked) => linked.execution_failure(failure),
        None => failure,
    }
}

fn mapped_origin(
    linked: Option<&Linked>,
    graph_slot: Option<usize>,
    operation: Option<SourceSpan>,
    inlined_at: Vec<SourceSpan>,
) -> Origin {
    match linked {
        Some(linked) => Origin::from_linked(linked, graph_slot, operation, inlined_at),
        None => Origin {
            graph_slot,
            operation,
            inlined_at,
        },
    }
}
