//! Materialize the packaged provider contract without embedding a source
//! evaluator: typed sites, package ceilings and complete diagnostics.
use super::*;
use crate::FailureClass;
use crate::composite::scalars::{
    IoFailure, Scalar, host_value, native_effects, origins,
    resources::{at, modeled},
    streams::CONSUMED_STREAM,
};
use crate::modules::{Capability, EffectGrants, EffectProvider, IoError};
use crate::native_ssa::launcher::{
    Launcher, append_count, append_text, json, provider_wire as wire, tag,
};

/// Every modeled error the packaged provider can return, in both spellings.
const ERRORS: [(IoError, wire::IoError); 12] = [
    (IoError::Denied, wire::IoError::Denied),
    (IoError::NotFound, wire::IoError::NotFound),
    (IoError::Unavailable, wire::IoError::Unavailable),
    (IoError::InvalidLimit, wire::IoError::InvalidLimit),
    (IoError::LimitExceeded, wire::IoError::LimitExceeded),
    (IoError::InvalidUtf8(7), wire::IoError::InvalidUtf8(7)),
    (IoError::NoProgress, wire::IoError::NoProgress),
    (IoError::Interrupted, wire::IoError::Interrupted),
    (
        IoError::CommitDurabilityUnknown,
        wire::IoError::CommitDurabilityUnknown,
    ),
    (IoError::BrokenPipe, wire::IoError::BrokenPipe),
    (IoError::InvalidText, wire::IoError::InvalidText),
    (IoError::DiskFull, wire::IoError::DiskFull),
];

/// Describes a launch's bindings to preflight. It never dispatches.
struct Bound(u8);

impl EffectProvider for Bound {
    fn supports(&self, capability: Capability) -> bool {
        let binding = match capability {
            Capability::Stdout => wire::STDOUT,
            Capability::Stderr => wire::STDERR,
            Capability::ReadText | Capability::ReadFile => wire::FILES,
            _ => return false,
        };
        self.0 & binding != 0
    }

    fn supports_bounded_read(&self) -> bool {
        self.0 & wire::FILES != 0
    }
}

/// The packaged operation of a typed step. `Ok(None)` marks a step without a
/// provider site; `Err` marks an effect the packaged provider refuses.
fn operation(source: &Plan, step: &Step) -> Result<Option<wire::Op>, ()> {
    let text_key = source.slots[step.src] == Kind::String;
    Ok(Some(match step.op {
        ScalarOp::Host(op, _) => match op {
            HostOp::PrintOrFail => wire::Op::PrintOrFail,
            HostOp::Print | HostOp::TryPrint => wire::Op::Print,
            HostOp::PrintError => wire::Op::PrintError,
            HostOp::ReadBytes if text_key => wire::Op::ReadBytes,
            HostOp::TryReadBytes if text_key => wire::Op::TryReadBytes,
            _ => return Err(()),
        },
        ScalarOp::WithFile { .. } if text_key => wire::Op::WithFile,
        ScalarOp::ReadUpTo { .. } => wire::Op::ReadUpTo,
        ScalarOp::Stream(StreamOp::File { .. }) if text_key => wire::Op::StreamFile,
        ScalarOp::Stream(StreamOp::Take(_)) if file_stream(&source.slots[step.src]) => {
            wire::Op::TakeUpTo
        }
        ScalarOp::Stream(StreamOp::Cancel) if file_stream(&source.slots[step.src]) => {
            wire::Op::CancelStream
        }
        ScalarOp::Text(TextOp::Length, _)
            if source.slots[step.src] == Kind::Bytes || byte_sequence(&source.slots[step.src]) =>
        {
            wire::Op::Length
        }
        // The transform that owns this callback input is refused below.
        ScalarOp::Stream(StreamOp::Item | StreamOp::State) => return Ok(None),
        ScalarOp::WithFile { .. }
        | ScalarOp::Stream(_)
        | ScalarOp::Task(..)
        | ScalarOp::TaskGroup(_)
        | ScalarOp::Channel(..) => return Err(()),
        _ => return Ok(None),
    }))
}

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
                "standalone native effects support stdout, stderr and explicit file reads by String key",
            );
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            linked.execution_failure(failure)
        };
        let operations = source
            .steps
            .iter()
            .map(|step| operation(source, step).map_err(|()| refuse(step)))
            .collect::<Result<Vec<_>, _>>()?;
        // Stdio entries keep the layout that older launchers understand.
        let extended = operations.iter().flatten().any(|op| !op.is_stdio());
        let mut payload = Vec::new();
        if extended {
            payload.push(wire::EXTENDED);
        }
        let result = Output::encode(source, extended, &mut payload)?;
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
        let allowed = with_bindings(wire::STDOUT | wire::STDERR | wire::FILES, |bindings| {
            self.with_bindings(bindings, |bindings| {
                source.check_flow(bindings, false)?;
                let permits =
                    |capability| bindings.preflight_grant(capability, &[], [None; 2]).is_ok();
                Ok((u8::from(permits(Capability::Stdout)) * wire::STDOUT)
                    | (u8::from(permits(Capability::Stderr)) * wire::STDERR))
            })
        })?;
        payload.push(allowed);
        if extended {
            let ceilings = self.read_ceilings();
            append_count(&mut payload, ceilings.len())?;
            for keys in ceilings {
                append_count(&mut payload, keys.len())?;
                for key in keys {
                    let key = key.to_str().ok_or_else(|| {
                        unsupported("entry", "a package read ceiling needs Unicode file keys")
                    })?;
                    append_text(&mut payload, key)?;
                }
            }
        }
        let bindings = if extended {
            wire::BINDINGS as u8
        } else {
            wire::FILES
        };
        for mask in 0..bindings {
            let failure = with_bindings(mask, |bindings| self.preflight(bindings)).err();
            append_diagnostic(&mut payload, failure.as_ref())?;
        }
        if extended {
            payload.push(u8::from(result.error_slot.is_some()));
        } else if result.error_slot.is_none() {
            append_no_errors(&mut payload)?;
        }
        if let Some(slot) = result.error_slot {
            append_errors(&mut payload, extended, |error| {
                let mut values = vec![Scalar::Unit; slots];
                values[slot] = Scalar::Result(Err(Scalar::IoError(IoFailure {
                    error,
                    diagnostic: None,
                    report_at_entry: false,
                })
                .into()));
                let failure = source.check_entry_result(&values).err()?;
                Some(linked.execution_failure(failure))
            })?;
        }

        let last_uses = last_uses(source, &operations);
        self.with_native_effects(|verified, entry, invocation| {
            let module = verified.ssa();
            check_sites_run_once(&module, entry)?;
            append_count(&mut payload, invocation.plan.literals.len())?;
            for literal in &invocation.plan.literals {
                append_text(&mut payload, literal)?;
            }
            for (index, (step, op)) in source.steps.iter().zip(&operations).enumerate() {
                let Some(op) = *op else {
                    payload.push(0);
                    continue;
                };
                payload.push(op as u8);
                let site = module
                    .failure_sites
                    .iter()
                    .position(|site| {
                        site.operation == step.op.name()
                            && site.message.is_none()
                            && site.origin.is_some_and(|origin| {
                                module.origins[origin.0].graph_slot == Some(index + 1)
                            })
                    })
                    .ok_or_else(|| {
                        unsupported(step.op.name(), "missing typed provider failure site")
                    })?;
                append_count(&mut payload, site)?;
                if extended {
                    let scope = match step.op {
                        ScalarOp::WithFile { scope, .. } | ScalarOp::ReadUpTo { scope } => scope,
                        _ => 0,
                    };
                    append_count(&mut payload, scope)?;
                    if op.makes_value() {
                        append_count(&mut payload, last_uses[index])?;
                    }
                } else if op != wire::Op::PrintOrFail {
                    append_no_errors(&mut payload)?;
                    continue;
                }
                for phase in op.io() {
                    let operation = match *phase {
                        "" => step.op.name().to_string(),
                        phase => format!("{}.{phase}", step.op.name()),
                    };
                    append_errors(&mut payload, extended, |error| {
                        let failure = match step.op {
                            // An unmodeled operation aborts at this exact site.
                            ScalarOp::Host(op, _) if !op.returns_result() => {
                                let failure =
                                    host_value(op, Err(error.into()), |()| Scalar::Unit).err()?;
                                at(step, op.name(), failure)
                            }
                            _ => modeled(step, &operation, error),
                        };
                        Some(linked.execution_failure(failure))
                    })?;
                }
                let checks: &[&str] = match op {
                    wire::Op::ReadUpTo => &["readUpTo expects a nonnegative byte count"],
                    wire::Op::StreamFile => &["streamFile needs a positive chunk size"],
                    wire::Op::TakeUpTo => &[
                        "takeUpTo needs a nonnegative bound in range",
                        CONSUMED_STREAM,
                    ],
                    wire::Op::CancelStream => &[CONSUMED_STREAM],
                    _ => &[],
                };
                debug_assert_eq!(checks.len(), op.checks());
                for message in checks {
                    let failure =
                        ExecutionFailure::new(FailureClass::Precondition, step.op.name(), *message);
                    let failure = linked.execution_failure(at(step, step.op.name(), failure));
                    append_diagnostic(&mut payload, Some(&failure))?;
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
    fn encode(
        source: &Plan,
        extended: bool,
        payload: &mut Vec<u8>,
    ) -> Result<Self, ExecutionFailure> {
        let published = |kind: &Kind| {
            Ok::<_, ExecutionFailure>(match kind {
                Kind::Unit => (wire::Value::Unit, None),
                Kind::Bytes => (wire::Value::Bytes, Some(Type::I64)),
                kind if byte_sequence(kind) => (wire::Value::Chunks, Some(Type::I64)),
                kind => {
                    let ty = plain_type(kind).ok_or_else(|| {
                        unsupported(
                            "entry",
                            "standalone effects require unrefined primitive, Bytes, Seq Bytes or Unit results",
                        )
                    })?;
                    (wire::Value::Word(tag(ty)?), Some(ty))
                }
            })
        };
        match (&source.result_layout, source.output_kinds.as_slice()) {
            (Layout::Leaf(slot), [kind]) => {
                let (kind, error_slot) = match kind {
                    Kind::Result(ok, error) if **error == Kind::IoError => {
                        (ok.as_ref(), Some(*slot))
                    }
                    kind => (kind, None),
                };
                let (value, word) = published(kind)?;
                let returns_result = error_slot.is_some();
                payload.push(
                    u8::from(word.is_none()) * wire::UNIT_RESULT
                        | u8::from(returns_result) * wire::RETURNS_RESULT,
                );
                if extended && word.is_some() {
                    payload.push(value.encode());
                }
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
                    let (value, word) = published(kind)?;
                    payload.push(value.encode());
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

fn with_bindings<T>(mask: u8, use_bindings: impl FnOnce(&mut EffectBindings<'_>) -> T) -> T {
    let mut grants = EffectGrants::default();
    if mask & wire::STDOUT != 0 {
        grants = grants.stdout();
    }
    if mask & wire::STDERR != 0 {
        grants = grants.stderr();
    }
    use_bindings(&mut EffectBindings::new(
        &mut Bound(mask),
        &grants,
        &grants,
        &grants,
    ))
}

/// Refuse a module that could dispatch one provider site twice. `last_uses`
/// frees values in step order, which is only sound without repetition: the
/// entry must be acyclic, hold every dispatch, and name each site once.
pub(super) fn check_sites_run_once(
    module: &Module,
    entry: FunctionId,
) -> Result<(), ExecutionFailure> {
    use crate::native_ssa::{Op, Terminator};
    let refuse = || {
        unsupported(
            "entry",
            "a packaged provider site must run at most once; repeated effects need a different release rule",
        )
    };
    let dispatches = |id: FunctionId| {
        let function = &module.functions[id.0];
        function.body.is_none() && function.signature.effects.contains(&Effect::Host)
    };
    let mut seen = std::collections::BTreeSet::new();
    for (index, function) in module.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        let mut constants = std::collections::BTreeMap::new();
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            match &instruction.op {
                Op::Const(Constant::I64(value)) => {
                    constants.insert(instruction.results[0], *value);
                }
                Op::Call(callee, _) if *callee == entry => return Err(refuse()),
                Op::Call(callee, args) if dispatches(*callee) => {
                    // A control call's phase separates metering, use and close.
                    let site = constants.get(&args[1]).copied().ok_or_else(refuse)?;
                    let phase = constants.get(&args[2]).copied();
                    if index != entry.0 || !seen.insert((*callee, site, phase)) {
                        return Err(refuse());
                    }
                }
                _ => {}
            }
        }
        if body.blocks.iter().any(|block| {
            matches!(
                block.exit.as_ref().map(|exit| &exit.term),
                Some(Terminator::TryCall { callee, .. }) if *callee == entry || dispatches(*callee)
            )
        }) {
            return Err(refuse());
        }
    }
    // Peel blocks without unvisited predecessors; a cycle never empties.
    let blocks = &module.functions[entry.0]
        .body
        .as_ref()
        .ok_or_else(refuse)?
        .blocks;
    let successors = |block: usize| {
        let exit = blocks[block].exit.as_ref();
        exit.into_iter().flat_map(|exit| exit.term.successors())
    };
    let mut incoming = vec![0usize; blocks.len()];
    for target in (0..blocks.len()).flat_map(successors) {
        incoming[target.1] += 1;
    }
    let mut ready: Vec<_> = (0..blocks.len())
        .filter(|&block| incoming[block] == 0)
        .collect();
    let mut peeled = 0;
    while let Some(block) = ready.pop() {
        peeled += 1;
        for target in successors(block) {
            incoming[target.1] -= 1;
            if incoming[target.1] == 0 {
                ready.push(target.1);
            }
        }
    }
    if peeled == blocks.len() {
        Ok(())
    } else {
        Err(refuse())
    }
}

/// The last step that can use each site's byte or stream value. A slot that
/// can hold a handle carries every value its operands carry.
fn last_uses(source: &Plan, operations: &[Option<wire::Op>]) -> Vec<usize> {
    const FOREVER: usize = u32::MAX as usize;
    let holds = |kind: &Kind| {
        !matches!(kind, Kind::Unit | Kind::String | Kind::IoError) && plain_type(kind).is_none()
    };
    let mut last = vec![0; source.steps.len()];
    let mut carried = vec![std::collections::BTreeSet::<usize>::new(); source.slots.len()];
    for (index, step) in source.steps.iter().enumerate() {
        // An early return carries its error past the block result.
        let escapes = matches!(
            step.op,
            ScalarOp::Sum(crate::composite::scalars::Sum::Propagate)
        ) && matches!(&source.slots[step.src], Kind::Result(_, error) if holds(error));
        let mut values = std::collections::BTreeSet::new();
        for slot in crate::composite::scalars::flow::operands(step) {
            for &value in &carried[slot] {
                last[value] = last[value].max(if escapes { FOREVER } else { index });
                values.insert(value);
            }
        }
        if operations[index].is_some_and(wire::Op::makes_value) {
            last[index] = index;
            values.insert(index);
        }
        if holds(&source.slots[index + 1]) {
            carried[index + 1] = values;
        }
    }
    let _ = source.result_layout.try_map(&mut |&slot| {
        for &value in &carried[slot] {
            last[value] = FOREVER;
        }
        Ok::<_, ()>(())
    });
    last
}

/// An extended payload isolates the I/O error; an original one spells out
/// each stdio failure.
fn append_errors(
    bytes: &mut Vec<u8>,
    extended: bool,
    failure: impl Fn(IoError) -> Option<ExecutionFailure>,
) -> Result<(), ExecutionFailure> {
    if extended {
        return append_template(bytes, failure);
    }
    for error in [IoError::Denied, IoError::BrokenPipe, IoError::Unavailable] {
        append_diagnostic(bytes, failure(error).as_ref())?;
    }
    Ok(())
}

fn append_no_errors(bytes: &mut Vec<u8>) -> Result<(), ExecutionFailure> {
    append_errors(bytes, false, |_| None)
}

/// Split a rendered failure around its I/O error, then check that the split
/// reproduces the production rendering of every error the provider returns.
fn append_template(
    bytes: &mut Vec<u8>,
    failure: impl Fn(IoError) -> Option<ExecutionFailure>,
) -> Result<(), ExecutionFailure> {
    let invalid = || {
        unsupported(
            "entry",
            "provider diagnostic does not isolate its I/O error",
        )
    };
    let render = |error| {
        let failure = failure(error).ok_or_else(invalid)?;
        Ok::<_, ExecutionFailure>((failure.to_string(), json(&failure)?))
    };
    let probes = [render(IoError::NotFound)?, render(IoError::BrokenPipe)?];
    let probes = probes
        .each_ref()
        .map(|(message, json)| (message.as_str(), json.as_str()));
    let template = wire::Template::split(wire::IoError::NotFound, probes).ok_or_else(invalid)?;
    for (error, wired) in ERRORS {
        if template.render(wired) != render(error)? {
            return Err(invalid());
        }
    }
    for text in template.message.into_iter().chain(template.json) {
        append_text(bytes, text)?;
    }
    Ok(())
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
