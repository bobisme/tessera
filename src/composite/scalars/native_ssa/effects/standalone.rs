//! Materialize the ordered stdio contract without embedding a source evaluator.
use super::*;
use crate::composite::scalars::host_value;
use crate::modules::{Capability, EffectGrants, IoError, StreamProvider, stdio::WriteError};
use crate::native_ssa::launcher::{
    Launcher, append_count, append_text, json, provider_wire as wire,
};
use std::io;

const ERRORS: [WriteError; 3] = [
    WriteError::Denied,
    WriteError::BrokenPipe,
    WriteError::Unavailable,
];

impl OrderedPlan<'_> {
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
        let (Layout::Leaf(slot), [output]) =
            (&source.result_layout, source.output_kinds.as_slice())
        else {
            return Err(unsupported(
                "entry",
                "standalone effects require one result",
            ));
        };
        let (output, returns_result) = match output {
            Kind::Result(ok, err) if **err == Kind::IoError => (ok.as_ref(), true),
            kind => (kind, false),
        };
        let unit = *output == Kind::Unit;
        let result = plain_type(output).or_else(|| unit.then_some(Type::BOOL)).ok_or_else(|| {
            unsupported("entry", "standalone effects require a primitive or Unit result, optionally wrapped in Result with IOError")
        })?;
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
        let mut payload = vec![u8::from(unit) | (u8::from(returns_result) << 1)];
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
            let failure = if returns_result {
                let mut values = vec![Scalar::Unit; slots];
                values[*slot] =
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
            let expected_results: Vec<_> = returns_result
                .then_some(Type::I64)
                .into_iter()
                .chain((!unit).then_some(result))
                .chain(returns_result.then_some(Type::I64))
                .collect();
            params.push(Type::I64);
            params.extend(std::iter::repeat_n(
                Type::TEXT,
                invocation.plan.literals.len(),
            ));
            if entry != FunctionId(0)
                || signature.params != params
                || signature.results != expected_results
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
                result,
            )?;
            Ok(consume(module, launcher))
        })?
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
