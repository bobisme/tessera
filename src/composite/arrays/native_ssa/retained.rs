//! Specialize read-only ranked plans for calls inside a verified scalar body.
//! No materialized intermediate or escaping dense result is needed here.
use super::{Beyond, Kernel, kernel, ranked_kernel};
use crate::composite::arrays::{
    ArrayCall, ArrayOp, ArrayPrecision, Step, TensorFailure, volume_checked,
};
use crate::composite::native_entry::{invalid_ssa, unsupported};
use crate::composite::scalars::{Kind, native_ssa::RetainedArrayCall};
use crate::modules::Linked;
use crate::native_ssa::{
    Compare, Constant, Edge, FailureSite, FunctionId, Metadata, Module, Op, Origin, Scalar,
    Signature, SiteId, Terminator, Type, ValueId, Verified,
    storage::{Contract, Contracts, Param, ResultMode},
};
use crate::products::Layout;
use crate::{ExecutionFailure, FailureClass};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct RankedFailures(BTreeMap<SiteId, IndexedFailure>);

struct IndexedFailure {
    prefix: ExecutionFailure,
    reason: &'static str,
    len: usize,
}

impl RankedFailures {
    /// Expand the private status words without inventing an index for a
    /// static diagnostic or accepting a lane outside a specialized extent.
    pub(crate) fn decode(
        &self,
        module: Verified<'_>,
        site: SiteId,
        lane: Option<i64>,
    ) -> Option<ExecutionFailure> {
        let Some(indexed) = self.0.get(&site) else {
            return module.static_failure(site);
        };
        let index = usize::try_from(lane?)
            .ok()
            .filter(|&lane| lane < indexed.len)?;
        let mut failure = indexed.prefix.clone();
        failure.message.push_str(
            &TensorFailure::ArithmeticAt {
                reason: indexed.reason,
                index,
            }
            .to_string(),
        );
        Some(failure)
    }
}

pub(in crate::composite) struct RankedAdapter<'a> {
    caller: &'a Linked,
    failures: RankedFailures,
}

enum Action {
    Argument(usize),
    Alias(usize),
    Literal(Constant),
    CheckedCall { id: FunctionId, args: Vec<usize> },
}

struct Prepared {
    action: Action,
    metadata: Metadata,
}

impl<'a> RankedAdapter<'a> {
    pub(in crate::composite) fn new(caller: &'a Linked) -> Self {
        Self {
            caller,
            failures: RankedFailures::default(),
        }
    }

    pub(in crate::composite) fn failures(&self) -> &RankedFailures {
        &self.failures
    }

    pub(in crate::composite) fn lower(
        &mut self,
        call: RetainedArrayCall<'_>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, ExecutionFailure> {
        let refuse = |why: &str| {
            let mut failure = unsupported(
                "array_call",
                format!("native ranked helper '{}': {why}", call.callee.name()),
            );
            failure.declaration = call.origin.operation.clone().map(Box::new);
            failure.call = call.origin.inlined_at.first().cloned().map(Box::new);
            failure
        };
        let shapes = call
            .args
            .iter()
            .map(|kind| match kind {
                Kind::Dense(_, extents) => extents.iter().copied().collect::<Option<Vec<_>>>(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| refuse("requires fixed dense argument shapes"))?;
        let (plan, linked) = call
            .callee
            .bind_fixed(&shapes)
            .map_err(|why| refuse(&why))?;
        if plan.inputs.iter().any(|input| input.range.is_some()) {
            return Err(refuse("refined dense elements require runtime admission"));
        }
        let Layout::Leaf(result) = plan.result_layout else {
            return Err(refuse("requires a scalar result"));
        };
        let element = match plan.precision() {
            ArrayPrecision::Int64 => Scalar::I64,
            ArrayPrecision::Float32 => Scalar::F32,
            ArrayPrecision::Float64 => Scalar::F64,
        };
        if !matches!(
            (element, call.result),
            (Scalar::I64, Kind::Int(None) | Kind::I64) | (Scalar::F32, Kind::F32) | (Scalar::F64, Kind::Real)
        ) || !plan.slots[result].is_empty()
        {
            return Err(refuse(
                "requires one scalar result; dense results need owned staging",
            ));
        }
        let lengths = shapes
            .iter()
            .map(|shape| volume_checked(shape))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| refuse(&error.to_string()))?;

        let prefix = format!("ranked{}_{}", module.functions.len(), call.callee.name());
        let mut slot_shapes = vec![shapes[0].clone()];
        let mut steps = Vec::with_capacity(plan.steps.len());
        let mut effects = BTreeSet::new();
        let caller = self.caller;
        for (index, step) in plan.execution_boundaries() {
            plan.check_guards(index, &|slot, axis| slot_shapes[slot][axis])
                .map_err(|failure| refuse(&failure.message))?;
            let Some(step) = step else { break };
            let failure = crossed_failure(&call, caller, linked, step);
            let origin = failure_origin(index + 1, &failure);
            let metadata = Metadata {
                origin: Some(module.add_origin(origin.clone())),
                reason: None,
            };
            let source_shape = &slot_shapes[step.src];
            let (action, shape) = match step.op {
                ArrayOp::Argument(i) => (Action::Argument(i), shapes[i].clone()),
                ArrayOp::Flatten => {
                    let len =
                        volume_checked(source_shape).map_err(|error| refuse(&error.to_string()))?;
                    (Action::Alias(step.src), vec![len])
                }
                ArrayOp::Compact => (Action::Alias(step.src), source_shape.clone()),
                _ => {
                    let (operation, args) = ranked_kernel(plan, index, element).map_err(refuse)?;
                    let action = match operation {
                        Kernel::Literal(value) => Action::Literal(value),
                        Kernel::Length => {
                            let len = source_shape[0];
                            Action::Literal(match element {
                                Scalar::I64 => Constant::I64(len as i64),
                                Scalar::F32 => Constant::F32((len as f32).to_bits()),
                                Scalar::F64 => Constant::F64((len as f64).to_bits()),
                                Scalar::Bool | Scalar::Utf8 | Scalar::Rows | Scalar::Byte => {
                                    unreachable!("ranked numeric signature")
                                }
                            })
                        }
                        Kernel::Sum | Kernel::Binary { rank: 0, .. } | Kernel::Exp { rank: 0 } => {
                            let (id, sites) = kernel::compile(
                                module,
                                &kernel::Plain {
                                    kernel: operation,
                                    element,
                                    scalar_sum: matches!(operation, Kernel::Sum)
                                        && source_shape.is_empty(),
                                    operation: step.operation(),
                                },
                                &format!("{prefix}_slot{}", index + 1),
                                origin,
                            )
                            .map_err(invalid_ssa)?;
                            register_reads(module, contracts, id);
                            let signature = &module.functions[id.0].signature;
                            effects.extend(signature.effects.iter().copied());
                            let len = if matches!(operation, Kernel::Sum) {
                                volume_checked(source_shape).expect("admitted shape")
                            } else {
                                1
                            };
                            let reason = operation.indexed_failure_reason();
                            let (mut prefix, mut words) = (failure, reason);
                            if element == Scalar::I64 {
                                let beyond = Beyond::sized(plan.inputs[0].sized);
                                prefix.class = beyond.class(prefix.class);
                                words = beyond.says(reason);
                            }
                            self.failures.0.insert(
                                sites.arithmetic.expect("checked operation"),
                                IndexedFailure {
                                    prefix,
                                    reason: words,
                                    len,
                                },
                            );
                            Action::CheckedCall { id, args }
                        }
                        _ => {
                            return Err(refuse(
                                "operation needs a materialized dense intermediate",
                            ));
                        }
                    };
                    (action, vec![])
                }
            };
            slot_shapes.push(shape);
            steps.push(Prepared { action, metadata });
        }
        let ty = Type::Scalar(element);
        let id = module
            .declare(
                prefix,
                Signature {
                    params: vec![Type::Buffer(element); lengths.len()],
                    results: vec![ty],
                    effects,
                    can_fail: true,
                },
            )
            .map_err(invalid_ssa)?;
        let origin = module.add_origin(call.origin.clone());
        let metadata = Metadata {
            origin: Some(origin),
            reason: None,
        };
        let bad_extent = module
            .add_failure_site(FailureSite {
                class: FailureClass::Diagnostic,
                operation: "array_call".into(),
                message: Some("invalid native ranked helper buffer extent".into()),
                origin: Some(origin),
            })
            .map_err(invalid_ssa)?;
        module
            .define(id, metadata.clone(), |b| {
                let mut block = b.entry();
                let args = b.params(block)?.to_vec();
                for (&arg, len) in args.iter().zip(lengths) {
                    let got = b.emit(block, Op::Len(arg), metadata.clone())?[0];
                    let expected = b.emit(
                        block,
                        Op::Const(Constant::I64(len as i64)),
                        metadata.clone(),
                    )?[0];
                    let ok = b.emit(
                        block,
                        Op::Compare(Compare::Eq, got, expected),
                        metadata.clone(),
                    )?[0];
                    let good = b.block(&[], metadata.clone())?;
                    let bad = b.block(&[], metadata.clone())?;
                    b.terminate(
                        block,
                        Terminator::Branch(ok, Edge::new(good, []), Edge::new(bad, [])),
                        metadata.clone(),
                    )?;
                    b.terminate(
                        bad,
                        Terminator::Fail {
                            site: bad_extent,
                            lane: None,
                        },
                        metadata.clone(),
                    )?;
                    block = good;
                }
                let mut slots = vec![args[0]];
                for Prepared { action, metadata } in steps {
                    let value = match action {
                        Action::Argument(index) => args[index],
                        Action::Alias(index) => slots[index],
                        Action::Literal(value) => b.emit(block, Op::Const(value), metadata)?[0],
                        Action::CheckedCall { id, args } => {
                            let actual: Vec<ValueId> = args.into_iter().map(|i| slots[i]).collect();
                            let success = b.block(&[ty], metadata.clone())?;
                            b.terminate(
                                block,
                                Terminator::TryCall {
                                    callee: id,
                                    args: actual,
                                    success,
                                    cleanup: None,
                                    sites: None,
                                },
                                metadata,
                            )?;
                            block = success;
                            b.params(success)?[0]
                        }
                    };
                    slots.push(value);
                }
                b.terminate(block, Terminator::Return(vec![slots[result]]), metadata)
            })
            .map_err(invalid_ssa)?;
        register_reads(module, contracts, id);
        Ok(id)
    }
}

fn register_reads(module: &Module, contracts: &mut Contracts, id: FunctionId) {
    let signature = &module.functions[id.0].signature;
    contracts.insert(
        id,
        Contract {
            params: signature
                .params
                .iter()
                .map(|ty| match ty {
                    Type::Scalar(_) => Param::Scalar,
                    Type::Buffer(_) => Param::Read,
                })
                .collect(),
            results: vec![ResultMode::Scalar],
        },
    );
}

fn crossed_failure(
    call: &RetainedArrayCall<'_>,
    caller: &Linked,
    callee: &Linked,
    step: &Step,
) -> ExecutionFailure {
    let failure = ArrayCall::at_scalar_call(
        callee.remap_execution_failure(step.failure(TensorFailure::arithmetic(""))),
        call.invocation.cloned(),
        call.caller.cloned(),
    );
    caller.execution_failure(failure)
}

fn failure_origin(slot: usize, failure: &ExecutionFailure) -> Origin {
    Origin {
        graph_slot: Some(slot),
        operation: failure.declaration.as_deref().cloned(),
        inlined_at: failure
            .call
            .as_deref()
            .into_iter()
            .chain(failure.related.iter())
            .cloned()
            .collect(),
    }
}
