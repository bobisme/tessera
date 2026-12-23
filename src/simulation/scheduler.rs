//! Virtual scheduling for a Rust task driver. For the same seed, configuration
//! and deterministic driver inputs, turns and choice records are identical.
//! Drivers execute one bounded instruction per callback and own task bodies
//! and model payloads. The scheduler owns readiness, time and dispatch.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU32, NonZeroUsize},
};

use serde::{Deserialize, Serialize};

use super::network::{
    self, DeliveryFault, DeliveryOutcome, Disposition, MessageId, Network, NodeId,
};
use super::{ChoiceStream, Config, Outcome, TaskId, Timer, World};
use crate::observe::effects::EffectTrace;
use crate::{ExecutionFailure, FailureClass};

pub use crate::task::Path as SpawnPath;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: TaskId,
    pub path: SpawnPath,
}

/// Driver-defined wait keys. Internal and external keys are distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    Internal(u64),
    External(u64),
}

/// The result of one bounded driver instruction. Only `Continue` permits
/// another instruction in the same turn, up to the configured quantum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instruction {
    Continue,
    Operation,
    Yield,
    Spawn,
    Sleep(i64),
    Block(Wait),
    Notify(Wait),
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Boundary {
    Operation,
    Yield,
    QuantumExpired,
    Spawned(Task),
    Sleeping(Timer),
    Blocked(Wait),
    Notified(Wait),
    Completed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Every event at this tick has been admitted, in timer order.
    Delivered(Vec<Timer>),
    /// A batch containing at least one network attempt, in admission order.
    Admitted(Vec<Admission>),
    Ran {
        task: Task,
        boundary: Boundary,
    },
    Complete,
    BlockedOnInput,
    Deadlock,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub body: Vec<u8>,
    /// A successful delivery wakes tasks currently blocked on this key.
    pub wake: Wait,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Admission {
    Timer(Timer),
    Network(network::Delivery<Packet>),
}

/// One dispatch, including singleton choices. The index is zero-based.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub index: u64,
    pub tick: u64,
    pub runnable: Vec<SpawnPath>,
    pub chosen: SpawnPath,
}

/// How to choose among the runnable tasks.
#[derive(Default)]
enum Policy {
    #[default]
    Seeded,
    /// Follow these choices. A run that needs more of them fails.
    Replay(Vec<Choice>),
    /// Follow these choices, then always take the first runnable path.
    Prefix(Vec<Choice>),
}

#[derive(Default)]
pub(super) struct ChoiceLog {
    records: Vec<Choice>,
    policy: Policy,
}

impl ChoiceLog {
    pub(super) fn replay(choices: Vec<Choice>) -> Self {
        Self {
            records: Vec::new(),
            policy: Policy::Replay(choices),
        }
    }

    pub(super) fn prefix(choices: Vec<Choice>) -> Self {
        Self {
            records: Vec::new(),
            policy: Policy::Prefix(choices),
        }
    }

    pub(super) fn records(&self) -> &[Choice] {
        &self.records
    }

    pub(super) fn finish(&self) -> Outcome<()> {
        match &self.policy {
            Policy::Replay(expected) | Policy::Prefix(expected)
                if expected.len() > self.records.len() =>
            {
                Err(replay_error(
                    self.records.len(),
                    "quiescence with unused choices",
                ))
            }
            _ => Ok(()),
        }
    }

    /// Choose one of the sorted, nonempty `runnable` paths and record it.
    pub(super) fn select(&mut self, world: &mut World, runnable: Vec<SpawnPath>) -> Outcome<usize> {
        debug_assert!(runnable.windows(2).all(|pair| pair[0] < pair[1]));
        let index =
            u64::try_from(self.records.len()).map_err(|_| failure("choice index overflow"))?;
        let selected = self.choose(world, index, &runnable)?;
        self.records.push(Choice {
            index,
            tick: world.now(),
            chosen: runnable[selected].clone(),
            runnable,
        });
        Ok(selected)
    }

    /// Apply the policy and charge one event, without recording the choice.
    fn choose(&self, world: &mut World, index: u64, runnable: &[SpawnPath]) -> Outcome<usize> {
        let alternatives = u32::try_from(runnable.len())
            .ok()
            .and_then(NonZeroU32::new)
            .ok_or_else(|| failure("invalid runnable task count"))?;
        let position = self.records.len();
        let selected = match &self.policy {
            Policy::Seeded => {
                let choice = world.choose(ChoiceStream::Scheduler, index, alternatives)?;
                return Ok(choice as usize);
            }
            Policy::Replay(choices) | Policy::Prefix(choices) if position < choices.len() => {
                recorded(&choices[position], index, world.now(), runnable)
                    .map_err(|detail| replay_error(position, detail))?
            }
            Policy::Replay(_) => return Err(replay_error(position, "missing choice")),
            Policy::Prefix(_) => 0,
        };
        world.charge_events(1)?;
        Ok(selected)
    }
}

/// The position of a recorded choice among the paths that are runnable now.
fn recorded(
    record: &Choice,
    index: u64,
    tick: u64,
    runnable: &[SpawnPath],
) -> Result<usize, String> {
    if (record.index, record.tick) != (index, tick) {
        return Err("different index or tick".into());
    }
    if record.runnable != runnable {
        return Err(format!(
            "expected runnable {:?}, found {runnable:?}",
            record.runnable
        ));
    }
    runnable
        .binary_search(&record.chosen)
        .map_err(|_| "recorded choice is not runnable".into())
}

/// One ordered boundary of the Rust scheduler's replay transcript. Payload
/// bytes and driver state belong to the caller's independently supplied input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayEvent {
    Dispatch {
        choice: Choice,
    },
    Timer {
        now: u64,
        timer: Timer,
        target: TimerTarget,
    },
    Send {
        now: u64,
        message: MessageId,
        destination: NodeId,
        wake: Wait,
        delays: Vec<u64>,
    },
    Link {
        now: u64,
        a: NodeId,
        b: NodeId,
        partitioned: bool,
    },
    Loss {
        now: u64,
        message: MessageId,
        copy: usize,
    },
    Admit {
        tick: u64,
        arrivals: Vec<Arrival>,
    },
    Finish {
        now: u64,
        terminal: Terminal,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerTarget {
    Sleep(SpawnPath),
    Notify(Wait),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Arrival {
    Timer {
        timer: Timer,
    },
    Network {
        message: MessageId,
        copy: usize,
        destination: NodeId,
        fault: DeliveryFault,
        disposition: Disposition,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Terminal {
    Complete,
    Deadlock,
}

enum Transcript {
    Disabled,
    Record(Vec<ReplayEvent>),
    Replay {
        expected: Vec<ReplayEvent>,
        matched: usize,
    },
}

impl Transcript {
    fn check(&self, actual: &ReplayEvent) -> Outcome<()> {
        if let Self::Replay { expected, matched } = self {
            let next = expected.get(*matched);
            if next != Some(actual) {
                return Err(transcript_error(
                    *matched,
                    format!("expected {next:?}, found {actual:?}"),
                ));
            }
            if matches!(actual, ReplayEvent::Finish { .. }) && *matched + 1 != expected.len() {
                return Err(transcript_error(
                    *matched + 1,
                    "unused events at quiescence",
                ));
            }
        }
        Ok(())
    }

    fn next(&self) -> Option<(usize, Option<&ReplayEvent>)> {
        match self {
            Self::Replay { expected, matched } => Some((*matched, expected.get(*matched))),
            _ => None,
        }
    }

    fn commit(&mut self, event: ReplayEvent) {
        match self {
            Self::Disabled => {}
            Self::Record(events) => events.push(event),
            Self::Replay { matched, .. } => *matched += 1,
        }
    }
}

#[derive(PartialEq, Eq)]
enum State {
    Runnable,
    Sleeping,
    Blocked(Wait),
}

struct LiveTask {
    id: TaskId,
    state: State,
    next_child: u64,
}

impl LiveTask {
    fn new(id: TaskId) -> Self {
        Self {
            id,
            state: State::Runnable,
            next_child: 0,
        }
    }
}

pub struct Scheduler {
    world: World,
    quantum: NonZeroUsize,
    tasks: BTreeMap<SpawnPath, LiveTask>,
    deliveries: BTreeMap<Timer, TimerTarget>,
    network: Network<Packet>,
    losses: BTreeSet<(MessageId, usize)>,
    next_task: u64,
    choices: ChoiceLog,
    transcript: Transcript,
    terminal: Option<Terminal>,
    stopped: bool,
}

impl Scheduler {
    /// Start with one runnable root at path `[]`.
    pub fn new(config: Config, quantum: NonZeroUsize) -> Self {
        Self::with_world(World::new(config), quantum)
    }

    /// Attach an authorized diagnostic trace independently of replay.
    pub fn new_observed(config: Config, quantum: NonZeroUsize, trace: EffectTrace) -> Self {
        Self::with_world(World::new_observed(config, trace), quantum)
    }

    fn with_world(world: World, quantum: NonZeroUsize) -> Self {
        Self {
            world,
            quantum,
            tasks: BTreeMap::from([(SpawnPath::default(), LiveTask::new(TaskId::ROOT))]),
            deliveries: BTreeMap::new(),
            network: Network::default(),
            losses: BTreeSet::new(),
            next_task: 1,
            choices: ChoiceLog::default(),
            transcript: Transcript::Disabled,
            terminal: None,
            stopped: false,
        }
    }

    /// Use recorded choices instead of sampling the scheduler stream.
    pub fn replay(config: Config, quantum: NonZeroUsize, choices: Vec<Choice>) -> Self {
        Self {
            choices: ChoiceLog::replay(choices),
            ..Self::new(config, quantum)
        }
    }

    /// Follow recorded choices, then always run the first runnable path.
    /// `choices` returns the whole run, which `replay` accepts.
    pub fn replay_prefix(config: Config, quantum: NonZeroUsize, choices: Vec<Choice>) -> Self {
        Self {
            choices: ChoiceLog::prefix(choices),
            ..Self::new(config, quantum)
        }
    }

    /// Enable the dedicated Rust driver replay transcript.
    pub fn record(config: Config, quantum: NonZeroUsize) -> Self {
        Self {
            transcript: Transcript::Record(Vec::new()),
            ..Self::new(config, quantum)
        }
    }

    /// Record replay metadata while collecting independent diagnostics.
    pub fn record_observed(config: Config, quantum: NonZeroUsize, trace: EffectTrace) -> Self {
        Self {
            transcript: Transcript::Record(Vec::new()),
            ..Self::new_observed(config, quantum, trace)
        }
    }

    /// Compare live driver requests and prospective admissions in transcript
    /// order, using recorded dispatch choices instead of sampling.
    pub fn replay_events(
        config: Config,
        quantum: NonZeroUsize,
        expected: Vec<ReplayEvent>,
    ) -> Self {
        Self {
            transcript: Transcript::Replay {
                expected,
                matched: 0,
            },
            ..Self::new(config, quantum)
        }
    }

    /// The recorded prefix; a terminal event confirms complete or deadlocked
    /// execution. Temporary external-input blockage is not a terminal event.
    pub fn recorded_events(&self) -> Option<&[ReplayEvent]> {
        match &self.transcript {
            Transcript::Record(events) => Some(events),
            _ => None,
        }
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn choices(&self) -> &[Choice] {
        self.choices.records()
    }

    /// Enqueue a notification in the world's `(tick, source, ordinal)` order.
    /// On delivery it wakes exactly the tasks currently blocked on `wait`.
    /// Notifications have no payload and are not saved for later waiters.
    pub fn schedule_delivery(&mut self, source: TaskId, delay: i64, wait: Wait) -> Outcome<Timer> {
        self.check_input()?;
        self.enqueue(source, delay, TimerTarget::Notify(wait))
    }

    /// Schedule one attempt per delay, charging one event per queued copy.
    /// Delays are in virtual nanoseconds from `world().now()`.
    pub fn send_message(
        &mut self,
        source: NodeId,
        destination: NodeId,
        packet: Packet,
        delays: &[u64],
    ) -> Outcome<MessageId> {
        self.check_input()?;
        let message = self
            .network
            .prepare_send(source, delays)
            .map_err(|error| failure(format!("invalid network send: {error:?}")))?;
        let event = (!matches!(self.transcript, Transcript::Disabled)).then(|| ReplayEvent::Send {
            now: self.world.now(),
            message,
            destination,
            wake: packet.wake,
            delays: delays.to_vec(),
        });
        if let Some(event) = &event {
            self.check_event(event)?;
        }
        self.world.charge_events(delays.len())?;
        self.network.enqueue(message, destination, packet, delays);
        if let Some(event) = event {
            self.transcript.commit(event);
        }
        Ok(message)
    }

    pub fn partition(&mut self, a: NodeId, b: NodeId) -> Outcome<()> {
        self.set_partition(a, b, true)
    }

    pub fn heal(&mut self, a: NodeId, b: NodeId) -> Outcome<()> {
        self.set_partition(a, b, false)
    }

    fn set_partition(&mut self, a: NodeId, b: NodeId, partitioned: bool) -> Outcome<()> {
        self.check_input()?;
        let event = ReplayEvent::Link {
            now: self.world.now(),
            a: a.min(b),
            b: a.max(b),
            partitioned,
        };
        self.check_event(&event)?;
        self.world.charge_events(1)?;
        if partitioned {
            self.network.partition(a, b);
        } else {
            self.network.heal(a, b);
        }
        self.transcript.commit(event);
        Ok(())
    }

    /// Script a loss at admission of an existing pending copy.
    pub fn lose_delivery(&mut self, message: MessageId, copy: usize) -> Outcome<()> {
        self.check_input()?;
        let event = ReplayEvent::Loss {
            now: self.world.now(),
            message,
            copy,
        };
        self.check_event(&event)?;
        if !self.network.has_copy(message, copy) {
            return Err(failure("cannot lose a copy that is not pending"));
        }
        self.world.charge_events(1)?;
        self.losses.insert((message, copy));
        self.transcript.commit(event);
        Ok(())
    }

    /// Advance through one due batch, one runnable task turn, or quiescence.
    /// The driver gets a read-only world; only the scheduler can move time.
    /// Each callback costs fuel, including those at a modeled boundary.
    pub fn turn(
        &mut self,
        mut instruction: impl FnMut(&Task, &World) -> Outcome<Instruction>,
    ) -> Outcome<Turn> {
        self.check_running()?;
        let result = self.advance(&mut instruction);
        if result.is_err() {
            self.stopped = true;
        }
        result
    }

    fn check_running(&self) -> Outcome<()> {
        self.world.check_running()?;
        if self.stopped {
            return Err(failure("scheduler stopped after a failed turn"));
        }
        Ok(())
    }

    fn check_input(&self) -> Outcome<()> {
        self.check_running()?;
        if self.terminal.is_some() && !matches!(self.transcript, Transcript::Disabled) {
            return Err(failure(
                "cannot schedule new input after transcript termination",
            ));
        }
        Ok(())
    }

    fn check_event(&mut self, event: &ReplayEvent) -> Outcome<()> {
        let result = self.transcript.check(event);
        if result.is_err() {
            self.stopped = true;
        }
        result
    }

    fn advance(
        &mut self,
        instruction: &mut impl FnMut(&Task, &World) -> Outcome<Instruction>,
    ) -> Outcome<Turn> {
        let next = self
            .world
            .next_timer_tick()
            .into_iter()
            .chain(self.network.next_due())
            .min();
        if next == Some(self.world.now()) {
            return self.deliver(self.world.now());
        }

        let runnable: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.state == State::Runnable)
            .map(|(path, _)| path.clone())
            .collect();
        if !runnable.is_empty() {
            let task = self.dispatch(runnable)?;
            for _ in 0..self.quantum.get() {
                self.world.charge_fuel()?;
                let step = instruction(&task, &self.world)?;
                if step != Instruction::Continue {
                    let boundary = self.apply(&task, step)?;
                    return Ok(Turn::Ran { task, boundary });
                }
            }
            return Ok(Turn::Ran {
                task,
                boundary: Boundary::QuantumExpired,
            });
        }
        if let Some(tick) = next {
            return self.deliver(tick);
        }
        if self
            .tasks
            .values()
            .any(|task| matches!(task.state, State::Blocked(Wait::External(_))))
        {
            if let Some((position, expected)) = self.transcript.next()
                && !matches!(
                    expected,
                    Some(
                        ReplayEvent::Timer {
                            target: TimerTarget::Notify(_),
                            ..
                        } | ReplayEvent::Send { .. }
                            | ReplayEvent::Link { .. }
                            | ReplayEvent::Loss { .. }
                    )
                )
            {
                return Err(transcript_error(
                    position,
                    format!("expected {expected:?}, found external-input blockage"),
                ));
            }
            return Ok(Turn::BlockedOnInput);
        }
        self.choices.finish()?;
        let terminal = if self.tasks.is_empty() {
            Terminal::Complete
        } else {
            Terminal::Deadlock
        };
        if self.terminal != Some(terminal) {
            let event = ReplayEvent::Finish {
                now: self.world.now(),
                terminal,
            };
            self.check_event(&event)?;
            self.transcript.commit(event);
            self.terminal = Some(terminal);
        }
        Ok(match terminal {
            Terminal::Complete => Turn::Complete,
            Terminal::Deadlock => Turn::Deadlock,
        })
    }

    fn dispatch(&mut self, runnable: Vec<SpawnPath>) -> Outcome<Task> {
        if let Some((position, expected)) = self.transcript.next() {
            let Some(ReplayEvent::Dispatch { choice }) = expected else {
                return Err(transcript_error(
                    position,
                    format!("expected {expected:?}, found dispatch of {runnable:?}"),
                ));
            };
            let index = u64::try_from(self.choices.records().len())
                .map_err(|_| failure("choice index overflow"))?;
            let choice = Choice {
                index,
                tick: self.world.now(),
                runnable,
                chosen: choice.chosen.clone(),
            };
            let event = ReplayEvent::Dispatch {
                choice: choice.clone(),
            };
            self.check_event(&event)?;
            if choice.runnable.binary_search(&choice.chosen).is_err() {
                return Err(transcript_error(
                    position,
                    "recorded choice is not runnable",
                ));
            }
            self.world.charge_events(1)?;
            self.transcript.commit(event);
            self.choices.records.push(choice);
        } else {
            self.choices.select(&mut self.world, runnable)?;
            if let Transcript::Record(events) = &mut self.transcript {
                events.push(ReplayEvent::Dispatch {
                    choice: self.choices.records().last().unwrap().clone(),
                });
            }
        }
        let chosen = &self.choices.records().last().unwrap().chosen;
        Ok(Task {
            id: self.tasks[chosen].id,
            path: chosen.clone(),
        })
    }

    fn apply(&mut self, task: &Task, instruction: Instruction) -> Outcome<Boundary> {
        Ok(match instruction {
            Instruction::Continue => unreachable!("handled by the instruction loop"),
            Instruction::Operation => Boundary::Operation,
            Instruction::Yield => Boundary::Yield,
            Instruction::Spawn => Boundary::Spawned(self.spawn(&task.path)?),
            Instruction::Sleep(delay) => {
                let timer = self.enqueue(task.id, delay, TimerTarget::Sleep(task.path.clone()))?;
                self.tasks.get_mut(&task.path).unwrap().state = State::Sleeping;
                Boundary::Sleeping(timer)
            }
            Instruction::Block(wait) => {
                self.tasks.get_mut(&task.path).unwrap().state = State::Blocked(wait);
                Boundary::Blocked(wait)
            }
            Instruction::Notify(wait) => {
                self.notify(wait);
                Boundary::Notified(wait)
            }
            Instruction::Complete => {
                self.tasks.remove(&task.path);
                Boundary::Completed
            }
        })
    }

    fn spawn(&mut self, parent: &SpawnPath) -> Outcome<Task> {
        let next_task = self
            .next_task
            .checked_add(1)
            .ok_or_else(|| failure("task ID overflow"))?;
        let parent_task = self.tasks.get_mut(parent).expect("running parent");
        let ordinal = parent_task.next_child;
        let path = parent
            .child(ordinal)
            .ok_or_else(|| failure("task path exceeds depth 64"))?;
        parent_task.next_child = ordinal
            .checked_add(1)
            .ok_or_else(|| failure("child ordinal overflow"))?;
        let id = TaskId(self.next_task);
        self.next_task = next_task;
        self.tasks.insert(path.clone(), LiveTask::new(id));
        Ok(Task { id, path })
    }

    fn enqueue(&mut self, source: TaskId, delay: i64, delivery: TimerTarget) -> Outcome<Timer> {
        let timer = self.world.prepare_timer(source, source.0, delay)?;
        let event =
            (!matches!(self.transcript, Transcript::Disabled)).then(|| ReplayEvent::Timer {
                now: self.world.now(),
                timer,
                target: delivery.clone(),
            });
        if let Some(event) = &event {
            self.check_event(event)?;
        }
        self.world.enqueue_timer(timer)?;
        self.deliveries.insert(timer, delivery);
        if let Some(event) = event {
            self.transcript.commit(event);
        }
        Ok(timer)
    }

    fn deliver(&mut self, tick: u64) -> Outcome<Turn> {
        let attempts: Vec<_> = self.network.due(tick).collect();
        if attempts.is_empty() && matches!(self.transcript, Transcript::Disabled) {
            let timers = self.world.admit_at(tick, 0)?;
            for timer in &timers {
                self.deliver_timer(timer);
            }
            self.network
                .step(tick, DeliveryFault::None)
                .expect("monotonic world clock");
            return Ok(Turn::Delivered(timers));
        }
        // Numeric source IDs order the batch. A timer precedes network
        // copies of the same source (the two models use separate ordinals).
        let mut arrivals = Vec::new();
        let mut timers = self.world.timers_at(tick).peekable();
        for attempt in &attempts {
            while timers
                .peek()
                .is_some_and(|timer| timer.source <= attempt.message.source.0)
            {
                arrivals.push(Arrival::Timer {
                    timer: timers.next().unwrap(),
                });
            }
            let fault = if self.losses.contains(&(attempt.message, attempt.copy)) {
                DeliveryFault::Lose
            } else {
                DeliveryFault::None
            };
            let (destination, disposition) = self.network.describe(*attempt, fault);
            arrivals.push(Arrival::Network {
                message: attempt.message,
                copy: attempt.copy,
                destination,
                fault,
                disposition,
            });
        }
        arrivals.extend(timers.map(|timer| Arrival::Timer { timer }));
        let event = ReplayEvent::Admit { tick, arrivals };
        self.check_event(&event)?;
        let timers = self.world.admit_at(tick, attempts.len())?;
        let ReplayEvent::Admit { arrivals, .. } = &event else {
            unreachable!()
        };
        let mut admissions = Vec::new();
        for arrival in arrivals {
            match *arrival {
                Arrival::Timer { timer } => {
                    self.deliver_timer(&timer);
                    if !attempts.is_empty() {
                        admissions.push(Admission::Timer(timer));
                    }
                }
                Arrival::Network {
                    message,
                    copy,
                    fault,
                    ..
                } => {
                    self.losses.remove(&(message, copy));
                    let delivery = self
                        .network
                        .step(tick, fault)
                        .expect("monotonic world clock")
                        .expect("due copy");
                    if let DeliveryOutcome::Delivered(packet) = &delivery.outcome {
                        self.notify(packet.wake);
                    }
                    admissions.push(Admission::Network(delivery));
                }
            }
        }
        self.transcript.commit(event);
        if attempts.is_empty() {
            self.network
                .step(tick, DeliveryFault::None)
                .expect("monotonic world clock");
            Ok(Turn::Delivered(timers))
        } else {
            Ok(Turn::Admitted(admissions))
        }
    }

    fn deliver_timer(&mut self, timer: &Timer) {
        match self.deliveries.remove(timer).expect("enqueued delivery") {
            TimerTarget::Sleep(path) => {
                self.tasks.get_mut(&path).expect("sleeping task").state = State::Runnable;
            }
            TimerTarget::Notify(wait) => self.notify(wait),
        }
    }

    fn notify(&mut self, wait: Wait) {
        for task in self.tasks.values_mut() {
            if task.state == State::Blocked(wait) {
                task.state = State::Runnable;
            }
        }
    }
}

fn failure(message: impl Into<String>) -> super::Stop {
    ExecutionFailure::new(FailureClass::Diagnostic, "simulation.scheduler", message).into()
}

fn replay_error(index: usize, detail: impl std::fmt::Display) -> super::Stop {
    failure(format!(
        "scheduler replay diverged at choice {index}: {detail}"
    ))
}

fn transcript_error(index: usize, detail: impl std::fmt::Display) -> super::Stop {
    failure(format!(
        "scheduler replay diverged at event {index}: {detail}"
    ))
}
