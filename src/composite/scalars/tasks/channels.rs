use super::super::{Evaluation, Exit, Kind, Plan, Scalar, Step, check_from, resources};
use super::{Tasks, deadlock};
use crate::modules::{Capability, ChannelOp, EffectBindings, IoError, ScopedFile};
use crate::observe::coverage::ScalarEvent;
use crate::task::{
    Path, Ticket, Wait,
    fifo::{Fifo, Receive, Send},
};
use crate::{ExecutionFailure, FailureClass};
use std::{collections::BTreeMap, ffi::OsStr, num::NonZeroUsize};

impl ChannelOp {
    pub(in super::super) fn kind(
        self,
        first: &Kind,
        second: Option<&Kind>,
    ) -> Result<Kind, String> {
        if self.timed() {
            return self.deadline_kind(first, second.unwrap());
        }
        match (self, first) {
            (Self::Channel | Self::FileChannel, kind) if kind.integer() => {
                let sample = second.unwrap_or(&Kind::OwnedFile);
                sample.require_public("channel")?;
                if matches!(self, Self::Channel) && (sample.contains_task() || sample.has_stream())
                {
                    return Err("channel messages cannot contain task handles or streams".into());
                }
                Ok(Kind::Record(
                    [
                        ("sender".into(), Kind::Sender(sample.clone().into())),
                        ("receiver".into(), Kind::Receiver(sample.clone().into())),
                    ]
                    .into(),
                ))
            }
            (Self::Send, Kind::Sender(item)) if item.accepts(second.unwrap()) => {
                Ok(Kind::result(Kind::Unit, item.as_ref().clone()))
            }
            (Self::Receive, Kind::Receiver(item)) => Ok(Kind::Option(item.clone())),
            (Self::OpenFile, Kind::Path | Kind::String) => {
                Ok(Kind::result(Kind::OwnedFile, Kind::IoError))
            }
            (Self::ReadFile, Kind::OwnedFile) => resources::read_kind(second.unwrap()),
            (Self::CloseSend, Kind::Sender(_)) | (Self::CloseReceive, Kind::Receiver(_)) => {
                Ok(Kind::Unit)
            }
            (Self::Send, Kind::Sender(item)) => Err(format!(
                "send expects a message of type {item}, got {}",
                second.unwrap()
            )),
            _ => Err(format!(
                "{} received an invalid operand of type {first}",
                self.name()
            )),
        }
    }
}

pub(super) struct Channel {
    pub(super) scope: u64,
    pub(super) fifo: Fifo<Scalar>,
    pub(super) receiver: Option<Ticket>,
}

struct Owned {
    scope: u64,
    owner: Option<Path>,
    version: u64,
    file: Box<dyn ScopedFile>,
}

#[derive(Default)]
pub(super) struct Channels {
    next: u64,
    pub(super) open: BTreeMap<u64, Channel>,
    next_file: u64,
    files: BTreeMap<u64, Owned>,
}

impl Channels {
    pub(super) fn release_owner(
        &mut self,
        owner: &Path,
        step: &Step,
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Vec<ExecutionFailure> {
        let ids = self
            .files
            .iter()
            .rev()
            .filter_map(|(&id, file)| (file.owner.as_ref() == Some(owner)).then_some(id))
            .collect::<Vec<_>>();
        self.release(ids, step, provider)
    }

    pub(super) fn assign_receivers(
        &mut self,
        ticket: Ticket,
        receivers: impl IntoIterator<Item = u64>,
    ) -> Result<(), ExecutionFailure> {
        for id in receivers {
            let Some(channel) = self
                .open
                .get_mut(&id)
                .filter(|channel| channel.scope == ticket.0 && channel.receiver.is_none())
            else {
                return Err(ExecutionFailure::new(
                    FailureClass::Precondition,
                    "spawn",
                    "channel receiver already has an owner or belongs to a different scope",
                ));
            };
            channel.receiver = Some(ticket);
        }
        Ok(())
    }

    fn receiver_exit(
        &mut self,
        ticket: Ticket,
        stopped: bool,
        step: &Step,
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Vec<ExecutionFailure> {
        let ids = self
            .open
            .values_mut()
            .filter(|channel| channel.receiver == Some(ticket))
            .flat_map(|channel| {
                channel.fifo.closing(stopped);
                channel.fifo.close_receive()
            })
            .filter_map(|value| match value {
                Scalar::OwnedFile(id, _) => Some(id),
                _ => None,
            })
            .collect::<Vec<_>>();
        self.release(ids, step, provider)
    }

    pub(super) fn close_scope(
        &mut self,
        scope: u64,
        step: &Step,
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Vec<ExecutionFailure> {
        self.open.retain(|_, channel| channel.scope != scope);
        let ids = self
            .files
            .iter()
            .rev()
            .filter_map(|(&id, file)| (file.scope == scope).then_some(id))
            .collect::<Vec<_>>();
        self.release(ids, step, provider)
    }

    fn release(
        &mut self,
        ids: impl IntoIterator<Item = u64>,
        step: &Step,
        mut provider: Option<&mut EffectBindings<'_>>,
    ) -> Vec<ExecutionFailure> {
        let mut failures = vec![];
        for id in ids {
            let mut file = self.files.remove(&id).expect("one owner per file").file;
            let provider = provider
                .as_deref_mut()
                .expect("file acquired with provider");
            let join = provider.file_operation(|| file.join_pending());
            let release = provider.file_operation(|| file.release());
            for (operation, result) in [("task.file.join", join), ("task.file.release", release)] {
                if let Err(error) = result {
                    failures.push(resources::cleanup_failure(step, operation, error));
                }
            }
        }
        failures
    }

    fn owned(
        &mut self,
        value: &Scalar,
        owner: &Path,
    ) -> Result<(u64, &mut Owned), ExecutionFailure> {
        let Scalar::OwnedFile(id, version) = *value else {
            unreachable!("typed file handle")
        };
        match self.files.get_mut(&id) {
            Some(file) if file.version == version && file.owner.as_ref() == Some(owner) => {
                Ok((id, file))
            }
            _ => Err(ExecutionFailure::new(
                FailureClass::Precondition,
                "task.file",
                "owned file has moved, was released, or belongs to another task",
            )),
        }
    }

    fn open(&mut self, scope: u64, capacity: i64) -> Result<Scalar, ExecutionFailure> {
        let capacity = usize::try_from(capacity)
            .ok()
            .and_then(NonZeroUsize::new)
            .filter(|size| size.get() <= 4096)
            .ok_or_else(|| {
                ExecutionFailure::new(
                    FailureClass::Precondition,
                    "channel",
                    "channel capacity must be in 1..4096",
                )
            })?;
        if self.open.len() >= 256 {
            return Err(ExecutionFailure::new(
                FailureClass::ResourceLimit,
                "channel",
                "at most 256 channels may be open in this run",
            ));
        }
        let id = self.next;
        self.next += 1;
        self.open.insert(
            id,
            Channel {
                scope,
                fifo: Fifo::new(capacity),
                receiver: None,
            },
        );
        Ok(Scalar::Record(
            [
                ("sender".into(), Scalar::Sender(id)),
                ("receiver".into(), Scalar::Receiver(id)),
            ]
            .into(),
        ))
    }

    pub(super) fn ready(&self, wait: Wait) -> bool {
        let Some(channel) = self.open.get(&wait.channel) else {
            return false;
        };
        if wait.send {
            channel.fifo.send_ready()
        } else {
            channel.fifo.receive_ready()
        }
    }
}

impl Plan {
    pub(in super::super) fn eval_channel<const RECORD: bool>(
        &self,
        index: usize,
        op: ChannelOp,
        second: Option<usize>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        self.channel_operation::<RECORD>(index, op, second, run, record)
            .map_err(|exit| {
                let Exit::Failure(mut failure) = exit else {
                    return exit;
                };
                let step = &self.steps[index];
                if failure.declaration.is_none() {
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                }
                Exit::Failure(failure)
            })
    }

    pub(super) fn channel_operation<const RECORD: bool>(
        &self,
        index: usize,
        op: ChannelOp,
        second: Option<usize>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        if op.timed() {
            return self.eval_deadline::<RECORD>(index, op, second.unwrap(), run, record);
        }
        // The receiver trusts the type of the channel, and so does the sender
        // that gets a message back. So a message that does not fit is never
        // offered, and does not wait for room either.
        if let (ChannelOp::Send, Some(message)) = (op, second)
            && let Kind::Sender(item) = &self.slots[self.steps[index].src]
        {
            check_from(&self.slots[message], &run.values[message], item).map_err(|error| {
                ExecutionFailure::new(FailureClass::Precondition, op.name(), error)
            })?;
        }
        let actor = &run.tasks.actor;
        let first = &run.values[self.steps[index].src];
        if matches!(op, ChannelOp::OpenFile | ChannelOp::ReadFile) {
            let step = &self.steps[index];
            let provider = run.provider.as_deref_mut().expect("explicit file provider");
            if matches!(op, ChannelOp::ReadFile) {
                if !provider.task_allows(Capability::ReadFile) {
                    return resources::provider_error(step, "readFile", IoError::Denied.into());
                }
                let Scalar::Int(count) = &run.values[second.unwrap()] else {
                    unreachable!("typed count")
                };
                let count = u64::try_from(count.word_or_error()?).map_err(|_| {
                    ExecutionFailure::new(
                        FailureClass::Precondition,
                        "readFile",
                        "readFile requires a nonnegative count",
                    )
                })?;
                let (_, file) = run.tasks.channels.owned(first, &actor.path)?;
                return match provider.read_file(file.file.as_mut(), count) {
                    Ok(bytes) => Ok(Scalar::ok(Scalar::Bytes(bytes.into()))),
                    Err(error) => resources::provider_error(step, "readFile", error),
                };
            }
            let scope = actor
                .owned_scope
                .or(actor.running.map(|(scope, _)| scope))
                .ok_or_else(|| {
                    ExecutionFailure::new(
                        FailureClass::Precondition,
                        "openFile",
                        "openFile requires a task scope",
                    )
                })?;
            let path = match first {
                Scalar::String(path) => OsStr::new(path.as_ref()),
                Scalar::Path(path) => path.as_ref(),
                _ => unreachable!("typed file path"),
            };
            let channels = &mut run.tasks.channels;
            if channels.files.len() >= 4096 {
                return Err(ExecutionFailure::new(
                    FailureClass::ResourceLimit,
                    "openFile",
                    "at most 4096 owned files may be open in this run",
                )
                .into());
            }
            let file = match provider.open_read(path) {
                Ok(file) => file,
                Err(error) => return resources::provider_error(step, "openFile", error),
            };
            let id = channels.next_file;
            channels.next_file += 1;
            channels.files.insert(
                id,
                Owned {
                    scope,
                    owner: Some(actor.path.clone()),
                    version: 0,
                    file,
                },
            );
            return Ok(Scalar::ok(Scalar::OwnedFile(id, 0)));
        }
        if matches!(op, ChannelOp::Channel | ChannelOp::FileChannel) {
            let scope = run.tasks.owned(op.name())?;
            let Scalar::Int(capacity) = first else {
                unreachable!("typed capacity")
            };
            return Ok(run.tasks.channels.open(scope, capacity.word_or_error()?)?);
        }
        let (Scalar::Sender(id) | Scalar::Receiver(id)) = *first else {
            unreachable!("typed channel endpoint");
        };
        let scope = actor.owned_scope.or(actor.running.map(|(scope, _)| scope));
        let owner = run
            .tasks
            .channels
            .open
            .get(&id)
            .map(|channel| channel.scope);
        let Some(scope) = scope.filter(|scope| owner == Some(*scope)) else {
            return Err(ExecutionFailure::new(
                FailureClass::Precondition,
                op.name(),
                "channel endpoint belongs to a different task scope",
            )
            .into());
        };
        if matches!(op, ChannelOp::Receive) {
            let caller = actor
                .running
                .filter(|(running_scope, _)| *running_scope == scope)
                .map(|(scope, slot)| Ticket(scope, slot));
            let channel = run.tasks.channels.open.get_mut(&id).unwrap();
            if channel.receiver.is_some() && channel.receiver != caller {
                return Err(ExecutionFailure::new(
                    FailureClass::Precondition,
                    "receive",
                    "channel receiver belongs to another task",
                )
                .into());
            }
            channel.receiver = caller;
        }
        let mut waited = run.task_checkpoint == Some(index) && run.tasks.actor.retried;
        if matches!(op, ChannelOp::Send | ChannelOp::Receive) {
            let wait = Wait {
                channel: id,
                send: matches!(op, ChannelOp::Send),
            };
            while !run.tasks.channels.ready(wait) {
                if run.tasks.actor.owned_scope.is_none() {
                    if run.task_checkpoint == Some(index) {
                        return Err(Exit::Blocked(wait));
                    }
                    return Err(ExecutionFailure::new(
                        FailureClass::UnsupportedTarget,
                        op.name(),
                        "blocking channel operations require a resumable region or a scope owner",
                    )
                    .into());
                }
                if !self.task_turn::<RECORD>(scope, run, record)? {
                    return Err(deadlock(op.name()).into());
                }
                run.tasks.check_cancelled()?;
                waited = true;
            }
        }
        let channels = &mut run.tasks.channels;
        let moving = if let Some(value) = second.map(|arg| &run.values[arg])
            && matches!(value, Scalar::OwnedFile(..))
        {
            let (id, file) = channels.owned(value, &run.tasks.actor.path)?;
            if file.scope != scope {
                return Err(ExecutionFailure::new(
                    FailureClass::Precondition,
                    "send",
                    "cannot move an owned file across task scopes",
                )
                .into());
            }
            file.version += 1;
            Some((id, file.version))
        } else {
            None
        };
        let closes = matches!(op, ChannelOp::CloseSend | ChannelOp::CloseReceive);
        let stopped = closes && run.tasks.is_stopped(run.tasks.actor.running);
        let channels = &mut run.tasks.channels;
        let fifo = &mut channels.open.get_mut(&id).unwrap().fifo;
        if closes {
            fifo.closing(stopped);
        }
        let (closed_by_stop, was_full) = (fifo.closed_by_stop(), fifo.was_full());
        let result = match op {
            ChannelOp::Send => match fifo.send(moving.map_or_else(
                || run.values[second.unwrap()].clone(),
                |(id, version)| Scalar::OwnedFile(id, version),
            )) {
                Send::Committed => {
                    if let Some((id, _)) = moving {
                        channels.files.get_mut(&id).unwrap().owner = None;
                    }
                    Scalar::ok(Scalar::Unit)
                }
                Send::Closed(value) => Scalar::Result(Err(value.into())),
                Send::Full(_) => unreachable!("send readiness checked"),
            },
            ChannelOp::Receive => match fifo.receive() {
                Receive::Value(Scalar::OwnedFile(id, _)) => {
                    let file = channels.files.get_mut(&id).expect("queued file registered");
                    assert!(file.owner.is_none());
                    file.owner = Some(run.tasks.actor.path.clone());
                    Scalar::Option(Some(Scalar::OwnedFile(id, file.version).into()))
                }
                Receive::Value(value) => Scalar::Option(Some(value.into())),
                Receive::End => Scalar::Option(None),
                Receive::Empty => unreachable!("receive readiness checked"),
            },
            ChannelOp::CloseSend => {
                fifo.close_send();
                Scalar::Unit
            }
            ChannelOp::CloseReceive => {
                let ids = fifo
                    .close_receive()
                    .filter_map(|value| match value {
                        Scalar::OwnedFile(id, _) => Some(id),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let failures =
                    channels.release(ids, &self.steps[index], run.provider.as_deref_mut());
                if let Some(failure) = combine_failures(failures) {
                    return Err(failure.into());
                }
                Scalar::Unit
            }
            ChannelOp::Channel
            | ChannelOp::FileChannel
            | ChannelOp::OpenFile
            | ChannelOp::ReadFile
            | ChannelOp::JoinUntil
            | ChannelOp::ReceiveUntil
            | ChannelOp::DrainUntil => {
                unreachable!("file and creation operations handled above")
            }
        };
        run.tasks
            .scopes
            .get_mut(&scope)
            .unwrap()
            .wake(|wait| wait.channel == id && run.tasks.channels.ready(wait));
        let empty = match &result {
            // Without the stop, it would wait now.
            Scalar::Option(None) => true,
            Scalar::Result(Err(_)) => waited || was_full,
            _ => false,
        };
        run.tasks.end_empty_wait(empty && closed_by_stop)?;
        Ok(result)
    }
}

impl Tasks {
    /// The task of `ticket` has ended, and receives nothing more.
    pub(super) fn receiver_exit(
        &mut self,
        ticket: Ticket,
        step: &Step,
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Vec<ExecutionFailure> {
        let stopped = self.is_stopped(Some((ticket.0, ticket.1)));
        self.channels.receiver_exit(ticket, stopped, step, provider)
    }
}

pub(super) fn combine_failures(failures: Vec<ExecutionFailure>) -> Option<ExecutionFailure> {
    let mut failures = failures.into_iter();
    let mut primary = failures.next()?;
    for failure in failures {
        primary.push_cleanup(failure);
    }
    Some(primary)
}
