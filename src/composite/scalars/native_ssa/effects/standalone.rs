//! Materialize the ordered stdio contract without embedding a source evaluator.
use super::*;
use crate::composite::scalars::{host_value, native_effects, origins};
use crate::modules::{Capability, EffectGrants, IoError, StreamProvider, stdio::WriteError};
use crate::native_ssa::launcher::{
    Launcher, append_count, append_text, json, provider_wire as wire, tag,
};
use std::io;

const ERRORS: [WriteError; 3] = [
    WriteError::Denied,
    WriteError::BrokenPipe,
    WriteError::Unavailable,
];

impl OrderedPlan<'_> {
    /// Locate the refusal of an effect-free build. Name an operation that no
    /// CPU backend can build if there is one, otherwise the first effect.
    pub(crate) fn effect_free_refusal(&self, message: &str) -> Option<ExecutionFailure> {
        let effects = || {
            self.scalar_plan()
                .steps
                .iter()
                .filter(|step| match &step.op {
                    ScalarOp::Origin(op @ origins::Op::Scope { .. }) => !op.native_supported(),
                    op => matches!(
                        op,
                        ScalarOp::Host(..)
                            | ScalarOp::WithFile { .. }
                            | ScalarOp::Stream(_)
                            | ScalarOp::Task(..)
                            | ScalarOp::TaskGroup(_)
                            | ScalarOp::Channel(..)
                    ),
                })
        };
        let step = effects()
            .find(|step| !native_effects::supports(&step.op))
            .or_else(|| effects().next())?;
        let mut failure = unsupported(step.op.name(), message);
        failure.declaration = step.origin.clone().map(Box::new);
        failure.call = step.call.clone().map(Box::new);
        Some(self.linked().execution_failure(failure))
    }

    pub(crate) fn with_standalone_provider<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let linked = self.linked();
        let source = self.scalar_plan();
        let refuse = |step: &Step| {
            let mut failure = unsupported(
                step.op.name(),
                "standalone native effects support only stdout and stderr",
            );
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            linked.execution_failure(failure)
        };
        for step in &source.steps {
            match step.op {
                ScalarOp::Host(
                    HostOp::Print | HostOp::TryPrint | HostOp::PrintOrFail | HostOp::PrintError,
                    _,
                ) => {}
                ScalarOp::Host(..)
                | ScalarOp::WithFile { .. }
                | ScalarOp::ReadUpTo { .. }
                | ScalarOp::Stream(_)
                | ScalarOp::Task(..)
                | ScalarOp::TaskGroup(_)
                | ScalarOp::Channel(..) => return Err(refuse(step)),
                _ => {}
            }
        }
        let mut payload = Vec::new();
        let result = Output::encode(source, &mut payload)?;
        let mut params = source
            .inputs
            .iter()
            .map(|kind| {
                plain_type(kind)
                    .or_else(|| (*kind == Kind::String).then_some(Type::TEXT))
                    .ok_or_else(|| {
                        unsupported(
                            "entry",
                            "standalone effects require primitive or String inputs",
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (admission, slots) = source.launcher_admission(linked)?;
        self.check_disclosure(false)?;
        let allowed = with_stdio(wire::STDOUT | wire::STDERR, |bindings| {
            self.with_bindings(bindings, |bindings| {
                source.check_flow(bindings, false)?;
                let permits =
                    |capability| bindings.preflight_grant(capability, &[], [None; 2]).is_ok();
                Ok((u8::from(permits(Capability::Stdout)) * wire::STDOUT)
                    | (u8::from(permits(Capability::Stderr)) * wire::STDERR))
            })
        })?;
        payload.push(allowed);
        for mask in 0..=wire::STDOUT | wire::STDERR {
            let failure = with_stdio(mask, |bindings| self.preflight(bindings)).err();
            append_diagnostic(&mut payload, failure.as_ref())?;
        }
        for error in ERRORS {
            let failure = if let Some(slot) = result.error_slot {
                let mut values = vec![Scalar::Unit; slots];
                values[slot] =
                    host_value(HostOp::TryPrint, Err(IoError::from(error).into()), |()| {
                        Scalar::Unit
                    })?;
                source
                    .check_entry_result(&values)
                    .err()
                    .map(|f| linked.execution_failure(f))
            } else {
                None
            };
            append_diagnostic(&mut payload, failure.as_ref())?;
        }

        self.with_native_effects(|verified, entry, invocation| {
            let module = verified.ssa();
            append_count(&mut payload, invocation.plan.literals.len())?;
            for literal in &invocation.plan.literals {
                append_text(&mut payload, literal)?;
            }
            for (index, step) in source.steps.iter().enumerate() {
                let ScalarOp::Host(op, _) = step.op else {
                    payload.push(0);
                    continue;
                };
                payload.push(match op {
                    HostOp::PrintOrFail => 1,
                    HostOp::Print | HostOp::TryPrint => 2,
                    HostOp::PrintError => 3,
                    _ => return Err(refuse(step)),
                });
                let site = module
                    .failure_sites
                    .iter()
                    .position(|site| {
                        site.operation == op.name()
                            && site.message.is_none()
                            && site.origin.is_some_and(|origin| {
                                module.origins[origin.0].graph_slot == Some(index + 1)
                            })
                    })
                    .ok_or_else(|| unsupported(op.name(), "missing typed stdio failure site"))?;
                append_count(&mut payload, site)?;
                for error in ERRORS {
                    // Unmodeled writes abort at this exact typed site. Modeled
                    // writes carry the I/O code and only fail if propagated.
                    let failure =
                        host_value(op, Err(IoError::from(error).into()), |()| Scalar::Unit)
                            .err()
                            .map(|mut failure| {
                                failure.declaration = step.origin.clone().map(Box::new);
                                failure.call = step.call.clone().map(Box::new);
                                linked.execution_failure(failure)
                            });
                    append_diagnostic(&mut payload, failure.as_ref())?;
                }
            }
            let signature = &module.functions[entry.0].signature;
            params.push(Type::I64);
            params.extend(std::iter::repeat_n(
                Type::TEXT,
                invocation.plan.literals.len(),
            ));
            if entry != FunctionId(0)
                || signature.params != params
                || signature.results != result.words
                || !verified.contracts()[&entry]
                    .results
                    .iter()
                    .all(|&mode| mode == ResultMode::Scalar)
            {
                return Err(unsupported(
                    "entry",
                    "invalid standalone provider entry ABI",
                ));
            }
            let launcher = Launcher::provider(
                module,
                entry,
                linked,
                admission,
                slots,
                &payload,
                source.inputs.len(),
                result.header_type,
            )?;
            Ok(consume(module, launcher))
        })?
    }
}

struct Output {
    header_type: Type,
    error_slot: Option<usize>,
    words: Vec<Type>,
}

impl Output {
    fn encode(source: &Plan, payload: &mut Vec<u8>) -> Result<Self, ExecutionFailure> {
        let primitive = |kind: &Kind| {
            if *kind == Kind::Unit {
                Ok(None)
            } else {
                plain_type(kind).map(Some).ok_or_else(|| {
                    unsupported(
                        "entry",
                        "standalone effects require unrefined primitive or Unit results",
                    )
                })
            }
        };
        match (&source.result_layout, source.output_kinds.as_slice()) {
            (Layout::Leaf(slot), [kind]) => {
                let (kind, error_slot) = match kind {
                    Kind::Result(ok, error) if **error == Kind::IoError => {
                        (ok.as_ref(), Some(*slot))
                    }
                    kind => (kind, None),
                };
                let word = primitive(kind)?;
                let returns_result = error_slot.is_some();
                payload.push(u8::from(word.is_none()) | (u8::from(returns_result) << 1));
                Ok(Self {
                    header_type: word.unwrap_or(Type::BOOL),
                    error_slot,
                    words: returns_result
                        .then_some(Type::I64)
                        .into_iter()
                        .chain(word)
                        .chain(returns_result.then_some(Type::I64))
                        .collect(),
                })
            }
            (Layout::Record(fields), kinds)
                if !fields.is_empty()
                    && fields.len() == kinds.len()
                    && fields.iter().all(|(_, layout)| layout.leaf().is_some()) =>
            {
                payload.push(wire::FIELD_LAYOUT);
                append_count(payload, fields.len())?;
                let mut words = Vec::new();
                for ((name, _), kind) in fields.iter().zip(kinds) {
                    append_text(payload, name)?;
                    let word = primitive(kind)?;
                    payload.push(match word {
                        Some(ty) => tag(ty)? as u8,
                        None => wire::UNIT_FIELD,
                    });
                    words.extend(word);
                }
                Ok(Self {
                    header_type: Type::BOOL,
                    error_slot: None,
                    words,
                })
            }
            _ => Err(unsupported(
                "entry",
                "standalone effects require a scalar result or a flat named record",
            )),
        }
    }
}

fn with_stdio<T>(mask: u8, use_bindings: impl FnOnce(&mut EffectBindings<'_>) -> T) -> T {
    let mut grants = EffectGrants::default();
    if mask & wire::STDOUT != 0 {
        grants = grants.stdout();
    }
    let mut provider = StreamProvider::new((mask & wire::STDOUT != 0).then(io::sink));
    if mask & wire::STDERR != 0 {
        grants = grants.stderr();
        provider = provider.with_stderr(io::sink());
    }
    use_bindings(&mut EffectBindings::new(
        &mut provider,
        &grants,
        &grants,
        &grants,
    ))
}

fn append_diagnostic(
    bytes: &mut Vec<u8>,
    failure: Option<&ExecutionFailure>,
) -> Result<(), ExecutionFailure> {
    if let Some(failure) = failure {
        append_text(bytes, &failure.to_string())?;
        append_text(bytes, &json(failure)?)
    } else {
        append_text(bytes, "")?;
        append_text(bytes, "")
    }
}
