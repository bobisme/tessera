//! Materialize the packaged provider contract without embedding a source
//! evaluator: typed sites, package ceilings and complete diagnostics.
use super::super::flat_launcher::Provided;
use super::*;
use crate::FailureClass;
use crate::composite::scalars::{
    IoFailure, Scalar, host_value, native_effects, origins,
    resources::{at, modeled},
    streams::{CONSUMED_STREAM, WORD_LIMITS},
};
use crate::modules::{
    CLOCK_REGRESSED, Capability, ChannelOp, EffectGrants, EffectProvider, IoError,
    LoopbackTransport, NEGATIVE_SLEEP, NetworkOp, NetworkScheme, TIME_OVERFLOW, TaskOp,
    network_grants::NetworkGrants,
};
use crate::native_ssa::launcher::{
    Launcher, append_count, append_text, json, provider_wire as wire,
};

const REFUSAL: &str = "standalone native effects support stdout, stderr, arguments, clocks and sleeping, explicit file reads and atomic replacement, sockets and HTTP";
const REPEATED: &str = "a packaged file stream must be made at most once, outside loops";

/// In the order of `monotonic_clock::Fault`.
const CLOCK_FAULTS: [&str; 2] = [TIME_OVERFLOW, CLOCK_REGRESSED];

/// Every modeled error the packaged provider can return, in both spellings.
const ERRORS: [(IoError, wire::IoError); 15] = [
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
    (IoError::InvalidName, wire::IoError::InvalidName),
    (IoError::Protocol, wire::IoError::Protocol),
    (IoError::TimedOut, wire::IoError::TimedOut),
];

const UNSUPPORTED_TASKS: &str = "packaged tasks support scope, spawn, join, cancel, yield, bracket, mapConcurrent, both, their forms with a deadline, and channels of values";
/// The values of a bracket's functions cross in rows (bn-2pwjv).
const FILES_WITH_BRACKETS: &str = "a packaged bracket cannot use withFile, an open file or a file stream; read a file with readBytes, or use it outside the bracket";
const FILES_WITH_TASKS: &str = "a packaged program that opens a task scope or group cannot use withFile or file streams; read a file with readBytes";

/// Describes a launch's bindings to preflight. It never dispatches.
struct Bound(u8);

impl EffectProvider for Bound {
    fn supports(&self, capability: Capability) -> bool {
        let binding = match capability {
            Capability::Stdout => wire::STDOUT,
            Capability::Stderr => wire::STDERR,
            Capability::Arguments => wire::ARGS,
            Capability::WallClock | Capability::MonotonicClock | Capability::Timer => wire::CLOCKS,
            Capability::ReadText | Capability::ReadFile | Capability::ReplaceFileAtomic => {
                wire::FILES
            }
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
    let named = matches!(source.slots[step.src], Kind::String | Kind::Path);
    Ok(Some(match step.op {
        ScalarOp::Host(op, _) => match op {
            HostOp::PrintOrFail => wire::Op::PrintOrFail,
            HostOp::Print | HostOp::TryPrint => wire::Op::Print,
            HostOp::PrintError => wire::Op::PrintError,
            HostOp::ReadBytes if named => wire::Op::ReadBytes,
            HostOp::TryReadBytes if named => wire::Op::TryReadBytes,
            HostOp::ReadText if named => wire::Op::ReadText,
            HostOp::TryReadText if named => wire::Op::TryReadText,
            HostOp::ReplaceFileAtomic if named => wire::Op::ReplaceFileAtomic,
            HostOp::Process(ProcessOp::Args) => wire::Op::Args,
            HostOp::Process(ProcessOp::Decode) => wire::Op::Decode,
            HostOp::Process(ProcessOp::PathFromText) => wire::Op::PathFromText,
            // A path has the text form of the native string.
            HostOp::Process(ProcessOp::PathFromNative) => return Ok(None),
            HostOp::Time(TimeOp::WallNow) => wire::Op::WallNow,
            HostOp::Time(TimeOp::MonotonicNow) => wire::Op::MonotonicNow,
            HostOp::Time(TimeOp::Sleep) => wire::Op::Sleep,
            HostOp::Time(TimeOp::SleepUntil) => wire::Op::SleepUntil,
            // Arithmetic and text of words, without a provider.
            HostOp::Time(_) => return Ok(None),
            HostOp::Network(op) => {
                let found = match op {
                    NetworkOp::Connect => wire::Op::NetConnect,
                    NetworkOp::Listen => wire::Op::NetListen,
                    NetworkOp::Accept => wire::Op::NetAccept,
                    NetworkOp::Read => wire::Op::NetRead,
                    NetworkOp::Write => wire::Op::NetWrite,
                    NetworkOp::Close => wire::Op::NetClose,
                    NetworkOp::Receive => wire::Op::HttpReceive,
                    NetworkOp::Respond => wire::Op::HttpRespond,
                    NetworkOp::Resolve => wire::Op::NetResolve,
                    NetworkOp::HttpGet => wire::Op::HttpGet,
                };
                debug_assert_eq!(found.receives(), op.receives(), "{op:?}");
                found
            }
            _ => return Err(()),
        },
        ScalarOp::WithFile { .. } if named => wire::Op::WithFile,
        ScalarOp::ReadUpTo { .. } => wire::Op::ReadUpTo,
        ScalarOp::Stream(StreamOp::File { .. }) if named => wire::Op::StreamFile,
        ScalarOp::Stream(StreamOp::Take(_)) if file_stream(&source.slots[step.src]) => {
            wire::Op::TakeUpTo
        }
        ScalarOp::Stream(StreamOp::Cancel) if file_stream(&source.slots[step.src]) => {
            wire::Op::CancelStream
        }
        ScalarOp::Stream(StreamOp::WordFrequencies(_)) if file_stream(&source.slots[step.src]) => {
            wire::Op::CountWords
        }
        // The transform that owns this callback input is refused below.
        ScalarOp::Stream(StreamOp::Item | StreamOp::State) => return Ok(None),
        ScalarOp::Task(op, _) => match op {
            TaskOp::Scope => wire::Op::Scope,
            TaskOp::Spawn => wire::Op::Spawn,
            TaskOp::Join => wire::Op::Join,
            TaskOp::Cancel => wire::Op::Cancel,
            TaskOp::Yield => wire::Op::Yield,
            _ => return Err(()),
        },
        ScalarOp::Channel(op, _) => match op {
            ChannelOp::Channel => wire::Op::Channel,
            ChannelOp::Send => wire::Op::Send,
            ChannelOp::Receive => wire::Op::Receive,
            ChannelOp::CloseSend => wire::Op::CloseSend,
            ChannelOp::CloseReceive => wire::Op::CloseReceive,
            ChannelOp::JoinUntil => wire::Op::JoinUntil,
            ChannelOp::ReceiveUntil => wire::Op::ReceiveUntil,
            ChannelOp::DrainUntil => wire::Op::DrainUntil,
            _ => return Err(()),
        },
        ScalarOp::TaskGroup(ref group) => match group.op {
            TaskOp::MapConcurrent => wire::Op::MapConcurrent,
            TaskOp::Both => wire::Op::Both,
            TaskOp::MapConcurrentUntil => wire::Op::MapConcurrentUntil,
            TaskOp::BothUntil => wire::Op::BothUntil,
            _ => return Err(()),
        },
        ScalarOp::TaskPair(ref pair) if !pair.op.serves() => wire::Op::Bracket,
        ScalarOp::PairInput(op) if !op.serves() => wire::Op::Outcome,
        ScalarOp::WithFile { .. }
        | ScalarOp::Stream(_)
        | ScalarOp::TaskPair(_)
        | ScalarOp::PairInput(_) => return Err(()),
        // Origins of parameters. Those of tenants lack a provider, which the
        // build reports by itself.
        ScalarOp::Origin(origins::Op::Scope { intrinsic, .. })
            if intrinsic.capability().is_none() =>
        {
            return Err(());
        }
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
                            | ScalarOp::TaskPair(_)
                            | ScalarOp::Channel(..)
                    ),
                })
        };
        let step = effects()
            .find(|step| {
                !native_effects::supports(&step.op) && operation(self.scalar_plan(), step).is_err()
            })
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
            let concurrent = match step.op {
                ScalarOp::TaskGroup(_) | ScalarOp::TaskPair(_) | ScalarOp::PairInput(_) => true,
                // Opening a file is a task operation that needs no scope.
                ScalarOp::Task(..) | ScalarOp::Channel(..) => source.opens_task_scope(),
                _ => false,
            };
            let file = matches!(
                step.op,
                ScalarOp::WithFile { .. } | ScalarOp::ReadUpTo { .. } | ScalarOp::Stream(_)
            );
            let why = if source.in_bracket(step) && file {
                FILES_WITH_BRACKETS
            } else if concurrent {
                UNSUPPORTED_TASKS
            } else if file && source.opens_task_scope() {
                FILES_WITH_TASKS
            } else {
                REFUSAL
            };
            let mut failure = unsupported(step.op.name(), why);
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            linked.execution_failure(failure)
        };
        let operations = source
            .steps
            .iter()
            .map(|step| operation(source, step).map_err(|()| refuse(step)))
            .collect::<Result<Vec<_>, _>>()?;
        let concurrent = |op: &Option<wire::Op>| op.is_some_and(|op| !op.task_checks().is_empty());
        let beside_tasks = |op: &wire::Op| {
            let other = op.sleeps() || *op == wire::Op::Outcome;
            op.single_call() || other || !op.task_checks().is_empty()
        };
        if let Some(step) = source.file_in_bracket() {
            return Err(refuse(step));
        }
        if source.opens_task_scope()
            && let Some((step, _)) = (source.steps.iter().zip(&operations))
                .find(|(_, op)| op.is_some_and(|op| !beside_tasks(&op)))
        {
            return Err(refuse(step));
        }
        let mut payload = Vec::new();
        let slots = source.slots.len();
        self.check_disclosure(false)?;
        let allowed = with_bindings(u8::MAX, |bindings| {
            self.with_bindings(bindings, |bindings| {
                source.check_flow(bindings, false)?;
                let permits =
                    |capability| bindings.preflight_grant(capability, &[], [None; 2]).is_ok();
                Ok((u8::from(permits(Capability::Stdout)) * wire::STDOUT)
                    | (u8::from(permits(Capability::Stderr)) * wire::STDERR)
                    | (u8::from(permits(Capability::Arguments)) * wire::ARGS)
                    | (u8::from(permits(Capability::WallClock)) * wire::WALL)
                    | (u8::from(permits(Capability::MonotonicClock)) * wire::MONOTONIC)
                    | (u8::from(permits(Capability::Timer)) * wire::TIMER))
            })
        })?;
        payload.push(allowed);
        let ceilings = self.file_ceilings();
        append_count(&mut payload, ceilings.len())?;
        for keys in ceilings.flatten() {
            append_count(&mut payload, keys.len())?;
            for key in keys {
                let key = key.to_str().ok_or_else(|| {
                    unsupported("entry", "a package file ceiling needs Unicode file keys")
                })?;
                append_text(&mut payload, key)?;
            }
        }
        let effects = operations.iter().flatten();
        let needed = effects.fold(0, |all, op| all | op.binding());
        payload.push(needed);
        for bound in wire::launches(needed) {
            let failure = with_bindings(bound, |bindings| self.preflight(bindings)).err();
            append_diagnostic(&mut payload, failure.as_ref())?;
        }
        let entry_error = match (&source.result_layout, source.output_kinds.as_slice()) {
            (Layout::Leaf(slot), [Kind::Result(_, error)]) if **error == Kind::IoError => {
                Some(*slot)
            }
            _ => None,
        };
        payload.push(
            match (&source.result_layout, source.output_kinds.as_slice()) {
                _ if entry_error.is_some() => 1,
                // Its report also names where the I/O error came from.
                (Layout::Leaf(_), [Kind::Result(_, error)]) if wraps_io_error(error, linked) => 2,
                _ => 0,
            },
        );
        if let Some(slot) = entry_error {
            append_template(&mut payload, |error| {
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

        // A check on the clock or on the argument of a step. As in `tessera
        // run`, one of the clock names the step only if that step is about time.
        let check = |payload: &mut Vec<u8>, step: &Step, message: &str| {
            let (class, operation) = match message {
                TIME_OVERFLOW => (FailureClass::Arithmetic, step.op.name()),
                CLOCK_REGRESSED => (FailureClass::HostAbort, Capability::MonotonicClock.name()),
                _ => (FailureClass::Precondition, step.op.name()),
            };
            let failure = ExecutionFailure::new(class, operation, message);
            let mut failure = at(step, step.op.name(), failure);
            if message == TIME_OVERFLOW && !matches!(step.op, ScalarOp::Host(..)) {
                failure.operation = None;
            }
            append_diagnostic(payload, Some(&linked.execution_failure(failure)))
        };
        let last_uses = last_uses(source, &operations);
        self.lower_effects(false, |verified, entry| {
            let module = verified.ssa();
            if let Some(index) = repeated_handle(&module, entry, |index| {
                operations[index].is_some_and(wire::Op::makes_handle)
            }) {
                let mut failure = refuse(&source.steps[index]);
                failure.message = failure.message.replace(REFUSAL, REPEATED);
                return Err(failure);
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
                let scope = match step.op {
                    ScalarOp::WithFile { scope, .. } | ScalarOp::ReadUpTo { scope } => scope,
                    _ => 0,
                };
                append_count(&mut payload, scope)?;
                if op.takes_name() {
                    payload.push((source.slots[step.src] == Kind::Path).into());
                }
                if op.makes_handle() {
                    append_count(&mut payload, last_uses[index])?;
                }
                for phase in op.io() {
                    let operation = match *phase {
                        "" => step.op.name().to_string(),
                        phase => format!("{}.{phase}", step.op.name()),
                    };
                    append_template(&mut payload, |error| {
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
                for &(class, message) in op.task_checks() {
                    let class = match class {
                        wire::Class::Precondition => FailureClass::Precondition,
                        wire::Class::Resource => FailureClass::ResourceLimit,
                        wire::Class::Diagnostic => FailureClass::Diagnostic,
                    };
                    let message = if message == wire::Op::NOT_OWNED {
                        format!("{} {message}", step.op.name())
                    } else {
                        message.into()
                    };
                    let failure = ExecutionFailure::new(class, step.op.name(), message);
                    // The wait that is stuck is somewhere in the release, so
                    // `run` names no place either.
                    let failure = if op == wire::Op::Bracket {
                        failure
                    } else {
                        at(step, step.op.name(), failure)
                    };
                    let failure = linked.execution_failure(failure);
                    append_diagnostic(&mut payload, Some(&failure))?;
                }
                if !op.task_checks().is_empty() {
                    continue;
                }
                let checks: &[&str] = match op {
                    wire::Op::ReadUpTo => &["readUpTo expects a nonnegative byte count"],
                    wire::Op::StreamFile => &["streamFile needs a positive chunk size"],
                    wire::Op::TakeUpTo => &[
                        "takeUpTo needs a nonnegative bound in range",
                        CONSUMED_STREAM,
                    ],
                    wire::Op::CountWords => &[WORD_LIMITS, CONSUMED_STREAM],
                    wire::Op::CancelStream => &[CONSUMED_STREAM],
                    wire::Op::WallNow => &[TIME_OVERFLOW],
                    wire::Op::MonotonicNow | wire::Op::SleepUntil => &CLOCK_FAULTS,
                    wire::Op::Sleep => &[NEGATIVE_SLEEP],
                    _ => &[],
                };
                debug_assert_eq!(checks.len(), op.checks());
                for message in checks {
                    check(&mut payload, step, message)?;
                }
            }
            if (operations.iter().flatten()).any(|op| op.starts_tasks()) {
                append_count(&mut payload, Capability::ALL.len())?;
                for capability in Capability::ALL {
                    append_text(&mut payload, capability.name())?;
                }
                for (step, op) in source.steps.iter().zip(&operations) {
                    if op.is_some_and(wire::Op::single_call) {
                        let name = step.op.name();
                        let class = FailureClass::ResourceLimit;
                        let failure = ExecutionFailure::new(class, name, wire::Op::NO_ROOM);
                        let failure = linked.execution_failure(at(step, name, failure));
                        append_diagnostic(&mut payload, Some(&failure))?;
                    }
                }
            }
            if wire::Op::tasks_sleep(operations.iter().flatten().copied()) {
                for (step, op) in source.steps.iter().zip(&operations) {
                    if op.is_some_and(wire::Op::needs_clock_faults) {
                        for message in CLOCK_FAULTS {
                            check(&mut payload, step, message)?;
                        }
                    }
                }
            }
            if needed & wire::NETWORK != 0 {
                self.append_network_limits(&mut payload)?;
            }
            let provided = Provided {
                payload: &payload,
                slots,
                bodies: concurrency::bodies(&module),
                tasks: operations.iter().any(concurrent),
            };
            let launcher = source.flat_launcher(linked, verified, entry, Some(provided))?;
            Ok(consume(module, launcher))
        })?
    }
}

impl OrderedPlan<'_> {
    /// The sockets that each package may use, as the flags that would grant
    /// them. No flag can name a target outside loopback or one for HTTPS, so
    /// the launch grants none of those and the limits leave them out.
    fn append_network_limits(&self, payload: &mut Vec<u8>) -> Result<(), ExecutionFailure> {
        let packages = self.network_ceilings();
        append_count(payload, packages.len())?;
        for (connect, listen, resolve) in packages {
            let connect = connect.iter().map(|target| {
                let scheme = match target.scheme {
                    NetworkScheme::Tcp => "tcp",
                    NetworkScheme::Http => "http",
                    NetworkScheme::Https => "https",
                };
                format!("--net-connect={scheme},{},{}", target.host, target.endpoint)
            });
            let listen = listen.iter().map(|at| format!("--net-listen={at}"));
            let resolve = resolve.iter();
            let resolve =
                resolve.map(|target| format!("--net-resolve={},{}", target.host, target.port));
            let flags = connect.chain(listen).chain(resolve).filter(|flag| {
                let mut grants = NetworkGrants::default();
                grants.parse(flag.as_bytes()).is_ok()
            });
            let flags: Vec<_> = flags.collect();
            append_count(payload, flags.len())?;
            for flag in flags {
                append_text(payload, &flag)?;
            }
        }
        Ok(())
    }
}

/// Whether a member of this error set has an I/O error in its payload.
fn wraps_io_error(error: &Kind, linked: &Linked) -> bool {
    let (Kind::ErrorSet(ids), Some(types)) = (error, &linked.linked_types) else {
        return false;
    };
    ids.iter()
        .flat_map(|id| types.cases.get(id).into_iter().flatten())
        .any(|case| {
            case.payload_kinds(error, &types.names)
                .is_ok_and(|payload| payload.contains(&Kind::IoError))
        })
}

fn with_bindings<T>(mask: u8, use_bindings: impl FnOnce(&mut EffectBindings<'_>) -> T) -> T {
    let mut grants = EffectGrants::default();
    if mask & wire::STDOUT != 0 {
        grants = grants.stdout();
    }
    if mask & wire::STDERR != 0 {
        grants = grants.stderr();
    }
    if mask & wire::ARGS != 0 {
        grants = grants.args();
    }
    if mask & wire::WALL != 0 {
        grants = grants.wall_clock();
    }
    if mask & wire::MONOTONIC != 0 {
        grants = grants.monotonic_clock();
    }
    if mask & wire::TIMER != 0 {
        grants = grants.timer();
    }
    let (mut bound, mut transport) = (Bound(mask), LoopbackTransport::default());
    let bindings = EffectBindings::new(&mut bound, &grants, &grants, &grants);
    if mask & wire::NETWORK != 0 {
        use_bindings(&mut bindings.with_network(&mut transport))
    } else {
        use_bindings(&mut { bindings })
    }
}

/// Find a step that could make a second stream. The provider holds a stream
/// until a later step makes another, and `last_uses` orders steps
/// once: each site must be in the entry, once, and on no cycle.
pub(super) fn repeated_handle(
    module: &Module,
    entry: FunctionId,
    makes_handle: impl Fn(usize) -> bool,
) -> Option<usize> {
    use crate::native_ssa::Op;
    let mut seen = std::collections::BTreeSet::new();
    for (index, function) in module.functions.iter().enumerate() {
        let blocks = function.body.iter().flat_map(|body| &body.blocks);
        let mut constants = std::collections::BTreeMap::new();
        for (block, instruction) in blocks
            .enumerate()
            .flat_map(|(id, block)| block.instructions.iter().map(move |op| (id, op)))
        {
            match &instruction.op {
                Op::Const(Constant::I64(value)) => {
                    constants.insert(instruction.results[0], *value as usize);
                }
                Op::Call(callee, args)
                    if Helper::ALL.iter().any(|helper| {
                        let callee = &module.functions[callee.0];
                        callee.body.is_none() && callee.name == helper.spec().0
                    }) =>
                {
                    let Some(site) = constants.get(&args[1]).copied() else {
                        continue;
                    };
                    if makes_handle(site)
                        && (index != entry.0 || !seen.insert(site) || on_cycle(function, block))
                    {
                        return Some(site);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Whether control can return to `block` after leaving it.
fn on_cycle(function: &crate::native_ssa::Function, block: usize) -> bool {
    let blocks = &function.body.as_ref().expect("function with blocks").blocks;
    let mut seen = vec![false; blocks.len()];
    let mut ready = vec![block];
    while let Some(from) = ready.pop() {
        let exit = blocks[from].exit.iter();
        for target in exit.flat_map(|exit| exit.term.successors()) {
            if target.1 == block {
                return true;
            }
            if !std::mem::replace(&mut seen[target.1], true) {
                ready.push(target.1);
            }
        }
    }
    false
}

/// The last step that can use each site's handle. A slot that can hold a
/// handle carries every handle that its operands carry.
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
        if operations[index].is_some_and(wire::Op::makes_handle) {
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
