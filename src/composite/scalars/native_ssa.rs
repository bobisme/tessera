//! Lower from typed scalar slots, never from Tessera source text.
use super::{Binary, Block, Kind, Plan, Scalar, ScalarOp, Step, Unary};
use crate::composite::arrays::ArrayCall;
use crate::composite::native_entry::{invalid_ssa, unsupported};
use crate::modules::Linked;
use crate::native_ssa::{
    Compare, Constant, FailureSite, FunctionId, Math, Metadata, Module, Origin, Signature, SiteId,
    Terminator, Type,
    storage::{Contract, Contracts, Param, ResultMode},
};
use crate::products::Layout;
use crate::{ExecutionFailure, SourceSpan};

mod lower;
#[cfg(test)]
mod tests;
pub(in crate::composite) mod text;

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
    Call {
        callee: FunctionId,
        args: &'a [usize],
        result: Type,
        can_fail: bool,
    },
    Text(text::Operation<'a>),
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

/// A specialization request for an existing ranked helper. The adapter must
/// bind the ranked plan with these shapes, declare and define a private SSA
/// function, and register its storage contract. Inputs are admitted fixed-shape
/// buffers, in argument order, with one ABI value per argument. Any result uses
/// one ABI value as well. Callee failure sites must use the callee's authored
/// declaration and this invocation's mapped call context.
pub(in crate::composite) struct RetainedArrayCall<'a> {
    pub(in crate::composite) callee: &'a ArrayCall,
    pub(in crate::composite) args: &'a [&'a Kind],
    pub(in crate::composite) result: &'a Kind,
    pub(in crate::composite) origin: &'a Origin,
    pub(in crate::composite) invocation: Option<&'a SourceSpan>,
    pub(in crate::composite) caller: Option<&'a SourceSpan>,
}

pub(in crate::composite) type ArrayLowering<'a> = dyn FnMut(
        RetainedArrayCall<'_>,
        &mut Module,
        &mut Contracts,
    ) -> Result<FunctionId, ExecutionFailure>
    + 'a;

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
        let (module, entry, _) = self.lower_native_ssa_with_arrays(linked, None)?;
        Ok((module, entry))
    }

    pub(in crate::composite) fn lower_native_ssa_with_arrays(
        &self,
        linked: Option<&Linked>,
        array_lowering: Option<&mut ArrayLowering<'_>>,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(linked, array_lowering, false)
    }

    /// Already-admitted immutable UTF-8 arguments. The caller links only
    /// `native_ssa::text::admitted` and releases any returned owned text.
    #[allow(dead_code)] // The standalone scalar launcher does not admit text.
    pub(crate) fn lower_native_text(
        &self,
        linked: Option<&Linked>,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(linked, None, true)
    }

    fn lower_native(
        &self,
        linked: Option<&Linked>,
        mut array_lowering: Option<&mut ArrayLowering<'_>>,
        with_text: bool,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.check_disclosure(false)?;
        let with_arrays = array_lowering.is_some();
        let scalar_or_text = |kind: &Kind| {
            plain_type(kind).or_else(|| {
                if with_text && *kind == Kind::String {
                    Some(Type::TEXT)
                } else {
                    None
                }
            })
        };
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
        let result_type = scalar_or_text(output).ok_or_else(|| {
            signature_error(format!("native SSA does not support result type {output}"))
        })?;
        let params = self
            .inputs
            .iter()
            .map(|kind| {
                scalar_or_text(kind)
                    .or_else(|| if with_arrays { dense_type(kind) } else { None })
                    .ok_or_else(|| {
                        signature_error(format!("native SSA does not support input type {kind}"))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut module = Module::default();
        let mut contracts = Contracts::new();
        let mut effects = std::collections::BTreeSet::new();
        let mut can_fail = false;
        let text = with_text.then(|| text::Plan::new(self));
        let entry_metadata = Metadata {
            origin: Some(module.add_origin(mapped_origin(
                linked,
                (!params.is_empty()).then_some(0),
                self.signature.clone(),
                vec![],
            ))),
            reason: None,
        };
        // Prepare every typed step, even in lazy regions unreachable at run time.
        let steps = self
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let origin = mapped_origin(
                    linked,
                    Some(index + 1),
                    step.origin.clone(),
                    step.call.iter().cloned().collect(),
                );
                let refuse = |why: &str| {
                    let mut failure = unsupported(
                        step.op.name(),
                        format!(
                            "native SSA does not support scalar operation '{}': {why}",
                            step.op.name()
                        ),
                    );
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                    remap(linked, failure)
                };
                let op = if let Some(op) = text
                    .as_ref()
                    .map(|text| text.operation(index, step, &origin, &mut module, &mut contracts))
                    .transpose()?
                    .flatten()
                {
                    Operation::Text(op)
                } else if let ScalarOp::ArrayCall(callee, args) = &step.op {
                    let lower = array_lowering.as_deref_mut().ok_or_else(|| {
                        refuse("retained dense array helper calls require array lowering")
                    })?;
                    let args_kinds: Vec<_> = args.iter().map(|&id| &self.slots[id]).collect();
                    let params = args_kinds
                        .iter()
                        .map(|kind| dense_type(kind))
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(|| {
                            refuse("retained helper inputs need fixed-shape dense values")
                        })?;
                    let result = &self.slots[index + 1];
                    let ty = plain_type(result)
                        .or_else(|| dense_type(result))
                        .ok_or_else(|| {
                            refuse("retained helper needs one scalar or fixed-shape dense result")
                        })?;
                    let id = lower(
                        RetainedArrayCall {
                            callee,
                            args: &args_kinds,
                            result,
                            origin: &origin,
                            invocation: step.origin.as_ref(),
                            caller: step.call.as_ref(),
                        },
                        &mut module,
                        &mut contracts,
                    )?;
                    let function = module
                        .functions
                        .get(id.0)
                        .filter(|function| {
                            function.body.is_some()
                                && function.signature.params == params
                                && function.signature.results == [ty]
                        })
                        .ok_or_else(|| {
                            refuse("ranked helper adapter returned an incompatible SSA function")
                        })?;
                    if !contracts.get(&id).is_some_and(|contract| {
                        contract.params.iter().all(|mode| *mode == Param::Read)
                    }) {
                        return Err(refuse("ranked helper arguments must be read-only loans"));
                    }
                    effects.extend(&function.signature.effects);
                    can_fail |= function.signature.can_fail;
                    Operation::Call {
                        callee: id,
                        args,
                        result: ty,
                        can_fail: function.signature.can_fail,
                    }
                } else {
                    self.native_step(index, step, with_text).map_err(refuse)?
                };
                let origin = module.add_origin(origin);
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
                can_fail |= failure.is_some() || divide_by_zero.is_some();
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
        let publication = (result_type == Type::TEXT)
            .then(|| text::Publication::new(&mut module, &mut contracts, &entry_metadata))
            .transpose()?;
        if with_text {
            effects.extend(
                module
                    .functions
                    .iter()
                    .flat_map(|f| f.signature.effects.iter().copied()),
            );
            can_fail |= !module.failure_sites.is_empty();
        }
        let entry = module
            .declare(
                name,
                Signature {
                    params,
                    results: vec![result_type],
                    effects,
                    can_fail,
                },
            )
            .map_err(invalid_ssa)?;
        module
            .define(entry, entry_metadata.clone(), |builder| {
                let start = builder.entry();
                let mut lowering = lower::Lowering::new(self, &steps, builder.params(start)?);
                let (mut block, mut value) =
                    lowering.region(builder, start, 0..steps.len(), *result)?;
                let metadata = result.checked_sub(1).map_or_else(
                    || entry_metadata.clone(),
                    |index| steps[index].metadata.clone(),
                );
                if let Some(publication) = publication {
                    value = publication.emit(builder, &mut block, value, &metadata)?;
                }
                builder.terminate(block, Terminator::Return(vec![value]), metadata)
            })
            .map_err(invalid_ssa)?;
        if with_arrays || with_text {
            let params = module.functions[entry.0]
                .signature
                .params
                .iter()
                .map(|ty| {
                    if matches!(ty, Type::Buffer(_)) {
                        Param::Read
                    } else {
                        Param::Scalar
                    }
                })
                .collect();
            contracts.insert(
                entry,
                Contract {
                    params,
                    results: vec![if publication.is_some() {
                        crate::native_ssa::text::OWNED_TEXT
                    } else {
                        ResultMode::Scalar
                    }],
                },
            );
            if let Some(publication) = publication {
                module = crate::native_ssa::storage::cleanup::insert(
                    module.verify().map_err(invalid_ssa)?,
                    &contracts,
                    &[publication.release],
                    &Default::default(),
                )
                .map_err(text::storage_failure)?;
            }
            module
                .verify()
                .map_err(invalid_ssa)?
                .verify_storage(&contracts)
                .map_err(text::invalid_storage)?;
        }
        Ok((module, entry, contracts))
    }

    fn native_step<'a>(
        &self,
        index: usize,
        step: &'a Step,
        with_text: bool,
    ) -> Result<Operation<'a>, &'static str> {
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
                if (plain_type(kind).is_some() && scalar_type(source) == plain_type(kind))
                    || (with_text && *kind == Kind::String && *source == Kind::String) =>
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
                ty: if with_text && *kind == Kind::String {
                    Type::TEXT
                } else {
                    result()?
                },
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

fn dense_type(kind: &Kind) -> Option<Type> {
    let Kind::Dense(cell, shape) = kind else {
        return None;
    };
    if shape.is_empty() || shape.len() > 8 {
        return None;
    }
    let extents = shape.iter().copied().collect::<Option<Vec<_>>>()?;
    crate::array_view::element_count(&extents).ok()?;
    match plain_type(cell)? {
        Type::Scalar(element) => Some(Type::Buffer(element)),
        Type::Buffer(_) => None,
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
