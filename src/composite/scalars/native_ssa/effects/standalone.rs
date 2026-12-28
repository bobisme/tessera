//! Materialize the packaged provider contract without embedding a source
//! evaluator: typed sites, package ceilings and complete diagnostics.
use super::super::flat_launcher::Provided;
use super::*;
use crate::FailureClass;
use crate::composite::scalars::{
    IoFailure, Scalar, host_value, native_effects,
    resources::{at, modeled},
    streams::WORD_LIMITS,
    sums,
};
use crate::modules::{
    CLOCK_REGRESSED, Capability, ChannelOp, EffectGrants, EffectProvider, IoError,
    LoopbackTransport, NEGATIVE_SLEEP, NetworkOp, NetworkScheme, TIME_OVERFLOW, TaskOp,
    network_grants::NetworkGrants,
};
use crate::native_ssa::launcher::{
    Launcher, append_count, append_text, json, provider_wire as wire,
};

const REFUSAL: &str = "standalone native effects support stdin, stdout, stderr, arguments, the environment, clocks and sleeping, explicit file reads, writes, renames and atomic replacement, system seeds, sockets and HTTP";

/// In the order of `monotonic_clock::Fault`.
const CLOCK_FAULTS: [&str; 2] = [TIME_OVERFLOW, CLOCK_REGRESSED];

/// Every modeled error the packaged provider can return, in both spellings.
const ERRORS: [(IoError, wire::IoError); 16] = [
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
    (IoError::RootedChild, wire::IoError::RootedChild),
];

const UNSUPPORTED_TASKS: &str = "packaged tasks support scope, spawn, join, cancel, yield, bracket, serve, requestStop, mapConcurrent, both, their forms with a deadline, and channels of values";
/// `tessera run` does not let other tasks run there, and native tasks would.
const WAIT_IN_FILE: &str = "a packaged task cannot wait inside its own withFile";

/// Describes a launch's bindings to preflight. It never dispatches.
struct Bound(u16);

impl EffectProvider for Bound {
    fn supports(&self, capability: Capability) -> bool {
        let binding = match capability {
            Capability::Stdout => wire::STDOUT,
            Capability::Stderr => wire::STDERR,
            Capability::Arguments => wire::ARGS,
            Capability::Stdin => wire::STDIN,
            Capability::Environment => wire::ENV,
            Capability::RandomSystem => wire::RANDOM,
            Capability::WallClock | Capability::MonotonicClock | Capability::Timer => wire::CLOCKS,
            Capability::ReadText
            | Capability::ReadFile
            | Capability::WriteText
            | Capability::Rename
            | Capability::ReplaceFileAtomic => wire::FILES,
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
            HostOp::ReadStdinText | HostOp::ReadStdinBytes => wire::Op::ReadStdin,
            HostOp::ReadBytes if named => wire::Op::ReadBytes,
            HostOp::TryReadBytes if named => wire::Op::TryReadBytes,
            HostOp::ReadText if named => wire::Op::ReadText,
            HostOp::TryReadText if named => wire::Op::TryReadText,
            HostOp::WriteText if named => wire::Op::WriteText,
            HostOp::TryWriteText if named => wire::Op::TryWriteText,
            HostOp::Rename if named => wire::Op::Rename,
            HostOp::TryRename if named => wire::Op::TryRename,
            HostOp::ReplaceFileAtomic if named => wire::Op::ReplaceFileAtomic,
            HostOp::Process(ProcessOp::Args) => wire::Op::Args,
            HostOp::Process(ProcessOp::EnvGet) => wire::Op::GetEnv,
            HostOp::SystemSeed => wire::Op::SystemSeed,
            HostOp::Process(ProcessOp::Decode) => wire::Op::Decode,
            HostOp::Process(ProcessOp::PathFromText) => wire::Op::PathFromText,
            HostOp::Process(ProcessOp::Join) => wire::Op::PathJoin,
            HostOp::Process(ProcessOp::Display) => wire::Op::PathDisplay,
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
        // It drops a value, and no file is open.
        ScalarOp::Stream(StreamOp::Cancel) if file_stream(&source.slots[step.src]) => {
            return Ok(None);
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
            TaskOp::RequestStop => wire::Op::RequestStop,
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
        ScalarOp::TaskPair(ref pair) if pair.op.serves() => wire::Op::Serve,
        ScalarOp::TaskPair(_) => wire::Op::Bracket,
        ScalarOp::PairInput(_) => wire::Op::Outcome,
        ScalarOp::WithFile { .. } | ScalarOp::Stream(_) => return Err(()),
        _ => return Ok(None),
    }))
}

/// The form of an operation that stops the program instead of giving an `Err`.
fn without_error(op: wire::Op) -> wire::Op {
    match op {
        wire::Op::Print => wire::Op::PrintOrFail,
        wire::Op::TryReadText => wire::Op::ReadText,
        wire::Op::TryReadBytes => wire::Op::ReadBytes,
        wire::Op::TryWriteText => wire::Op::WriteText,
        wire::Op::TryRename => wire::Op::Rename,
        op => unreachable!("{op:?} has no such form"),
    }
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
        let refuse_as = |step: &Step, why| {
            let mut failure = unsupported(step.op.name(), why);
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            linked.execution_failure(failure)
        };
        let refuse = |step: &Step| {
            let concurrent = match step.op {
                ScalarOp::TaskGroup(_) | ScalarOp::TaskPair(_) | ScalarOp::PairInput(_) => true,
                // Opening a file is a task operation that needs no scope.
                ScalarOp::Task(..) | ScalarOp::Channel(..) => source.opens_task_scope(),
                _ => false,
            };
            let why = if concurrent {
                UNSUPPORTED_TASKS
            } else {
                REFUSAL
            };
            refuse_as(step, why)
        };
        let stops = stopping(source);
        let operations = (source.steps.iter().zip(&stops))
            .map(|(step, stops)| {
                let op = operation(source, step).map_err(|()| refuse(step));
                op.map(|op| match stops {
                    Some(_) => op.map(without_error),
                    None => op,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let concurrent =
            |op: &Option<wire::Op>| op.is_some_and(|op| op.loops() || !op.task_checks().is_empty());
        let waits = |at: usize| operations[at].is_some_and(wire::Op::waits);
        if let Some(step) = source.wait_in_file(waits) {
            return Err(refuse_as(step, WAIT_IN_FILE));
        }
        let mut payload = Vec::new();
        let slots = source.slots.len();
        self.check_disclosure(false)?;
        let allowed = with_bindings(u16::MAX, |bindings| {
            self.with_bindings(bindings, |bindings| {
                source.check_flow(bindings, false)?;
                let permits =
                    |capability| bindings.preflight_grant(capability, &[], [None; 2]).is_ok();
                let granted = [
                    (Capability::Stdin, wire::STDIN),
                    (Capability::Stdout, wire::STDOUT),
                    (Capability::Stderr, wire::STDERR),
                    (Capability::Arguments, wire::ARGS),
                    (Capability::RandomSystem, wire::RANDOM),
                    (Capability::WallClock, wire::WALL),
                    (Capability::MonotonicClock, wire::MONOTONIC),
                    (Capability::Timer, wire::TIMER),
                ];
                let granted = granted.into_iter().filter(|&(each, _)| permits(each));
                Ok(granted.fold(0, |all, (_, grant)| all | grant))
            })
        })?;
        payload.extend(allowed.to_le_bytes());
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
        let reports = self.missing_providers(needed)?;
        payload.push(reports.len() as u8);
        for (provider, failure) in reports {
            payload.extend(provider.to_le_bytes());
            append_diagnostic(&mut payload, Some(&failure))?;
        }
        let entry_error = match (&source.result_layout, source.output_kinds.as_slice()) {
            // Both are reported in the same words.
            (Layout::Leaf(slot), [Kind::Result(_, error)])
                if matches!(**error, Kind::IoError | Kind::RandomSeedError) =>
            {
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
        self.lower_effects(false, |verified, entry| {
            let module = verified.ssa();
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
                    let path = |slot: usize| u8::from(source.slots[slot] == Kind::Path);
                    let second = match step.op {
                        ScalarOp::Host(_, [Some(second), _]) if op.takes_two_names() => {
                            path(second)
                        }
                        _ => 0,
                    };
                    payload.push(path(step.src) | second << 1);
                }
                for phase in op.io() {
                    let operation = match *phase {
                        "" => step.op.name().to_string(),
                        phase => format!("{}.{phase}", step.op.name()),
                    };
                    append_template(&mut payload, |error| {
                        let failure = match step.op {
                            // The words and the place of the `must` behind it.
                            ScalarOp::Host(..) if let Some(must) = stops[index] => {
                                let must = &source.steps[must];
                                let error = Scalar::IoError(IoFailure {
                                    error,
                                    diagnostic: None,
                                    report_at_entry: false,
                                });
                                at(must, must.op.name(), sums::stopped(&error))
                            }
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
                    wire::Op::TakeUpTo => &["takeUpTo needs a nonnegative bound in range"],
                    wire::Op::CountWords => &[WORD_LIMITS],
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
            if needed & wire::ENV != 0 {
                let mut packages = String::new();
                for names in self.environment_ceilings() {
                    // No launch can grant the others.
                    for name in names.iter().filter(|name| !name.contains(['=', '\0'])) {
                        packages.extend(["=", name]);
                    }
                    packages.push_str("=\0");
                }
                append_text(&mut payload, &packages)?;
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
    /// The needed providers in the order in which preflight misses them, and what
    /// it reports then. Preflight looks at one step after the other, so a launch
    /// without several of them gets the report of the first.
    fn missing_providers(
        &self,
        needed: u16,
    ) -> Result<Vec<(u16, ExecutionFailure)>, ExecutionFailure> {
        let missed = |bound| with_bindings(bound, |bindings| self.preflight(bindings)).err();
        let mut left: Vec<_> = (wire::PROVIDERS.into_iter())
            .filter(|all| needed & all != 0)
            .collect();
        let mut reports = Vec::new();
        let mut bound = 0;
        while let Some(failure) = missed(bound) {
            let next = left.iter().position(|provider| {
                let then = missed(bound | provider);
                then.is_none_or(|then| json(&then).ok() != json(&failure).ok())
            });
            let next = next.ok_or_else(|| {
                unsupported("entry", "preflight misses a provider that no step needs")
            })?;
            let provider = left.remove(next);
            bound |= provider;
            reports.push((provider, failure));
        }
        debug_assert!(left.is_empty(), "{left:?} is needed, and never missed");
        Ok(reports)
    }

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

fn with_bindings<T>(mask: u16, use_bindings: impl FnOnce(&mut EffectBindings<'_>) -> T) -> T {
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
    if mask & wire::STDIN != 0 {
        grants = grants.stdin();
    }
    if mask & wire::RANDOM != 0 {
        grants = grants.random_system();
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
