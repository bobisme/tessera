//! In-memory continuations for scheduler-managed scalar children. Slot and
//! statement indices belong to this plan only; a durable schema must assign
//! logical identities and validate types and resources independently.
use super::super::{
    Block, Evaluation, Exit, Plan, Scalar, ScalarOp, Step, check_from,
    native_ssa::readers::Readers,
    origins, ranges,
    repetition::{Advance, Cursor, seed},
    resources,
    value_ops::{linear_item, linear_len},
};
use super::brackets::Ended;
use crate::modules::{ChannelOp, Held, HostOp, TaskOp, TimeOp, stop};
use crate::observe::{Progress, coverage::ScalarEvent};
use crate::task::{Guard, OnStop};
use crate::{ExecutionFailure, FailureClass};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

#[derive(Default)]
pub(in crate::composite::scalars) struct Lowering {
    regions: BTreeMap<(usize, usize), Vec<usize>>,
    controls: Vec<bool>,
    /// Whether the program has brackets or serve loops.
    pub(super) pairs: bool,
    /// The spawns whose tickets nothing reads.
    unread: BTreeSet<usize>,
}

impl Lowering {
    pub(in crate::composite::scalars) fn new(steps: &[Step]) -> Self {
        if !steps.iter().any(|step| {
            matches!(
                step.op,
                ScalarOp::Task(TaskOp::Spawn, _) | ScalarOp::TaskGroup(_)
            )
        }) {
            return Self::default();
        }
        let mut lowering = Self {
            pairs: steps
                .iter()
                .any(|step| matches!(step.op, ScalarOp::TaskPair(_))),
            ..Self::default()
        };
        let mut suspends = Vec::with_capacity(steps.len());
        for step in steps {
            let control = match &step.op {
                ScalarOp::Boundary(_)
                | ScalarOp::Select { lazy: true, .. }
                | ScalarOp::Logical { .. }
                | ScalarOp::Chain(_)
                | ScalarOp::Match(_)
                | ScalarOp::MapErr { .. }
                | ScalarOp::Map {
                    parallel: false, ..
                }
                | ScalarOp::TryFold { .. }
                | ScalarOp::Origin(origins::Op::Scope { .. })
                | ScalarOp::TaskPair(_)
                | ScalarOp::Repeat(_) => step.op.nested().iter().any(|block| {
                    lowering
                        .statements(steps, block)
                        .iter()
                        .any(|&i| suspends[i])
                }),
                _ => false,
            };
            if control
                || matches!(
                    step.op,
                    ScalarOp::Task(TaskOp::Spawn, _) | ScalarOp::TaskGroup(_)
                )
            {
                for block in step.op.nested() {
                    lowering.statements(steps, block);
                }
            }
            lowering.controls.push(control);
            suspends.push(
                control
                    || matches!(
                        step.op,
                        ScalarOp::Task(TaskOp::Yield, _)
                            | ScalarOp::TaskGroup(_)
                            | ScalarOp::Channel(ChannelOp::Send | ChannelOp::Receive, _)
                            | ScalarOp::Host(HostOp::Time(TimeOp::Sleep | TimeOp::SleepUntil), _)
                            | ScalarOp::Host(HostOp::Network(_), _)
                    ),
            );
        }
        lowering
    }

    /// Find the tickets that nothing reads. A branch or the body of a call only
    /// passes its result on, and `map` collects them.
    pub(in crate::composite::scalars) fn find_unread(&mut self, plan: &Plan) {
        let spawns = |step: &Step| matches!(step.op, ScalarOp::Task(TaskOp::Spawn, _));
        if !plan.steps.iter().any(spawns) {
            return;
        }
        let readers = Readers::new(plan);
        let mut unread = vec![false; plan.slots.len()];
        for (index, step) in plan.steps.iter().enumerate().rev() {
            let slot = index + 1;
            unread[slot] = readers.all(slot, |reader| {
                let step = &plan.steps[reader];
                let passes = match step.op {
                    ScalarOp::Boundary(_) => true,
                    ScalarOp::Select { .. } | ScalarOp::Match(_) | ScalarOp::Map { .. } => {
                        step.src != slot
                    }
                    _ => false,
                };
                passes && unread[reader + 1]
            });
            if unread[slot] && spawns(step) {
                self.unread.insert(index);
            }
        }
    }

    /// Whether nothing reads the ticket of this spawn.
    pub(in crate::composite::scalars) fn unread(&self, index: usize) -> bool {
        self.unread.contains(&index)
    }

    fn statements(&mut self, steps: &[Step], block: &Block) -> &[usize] {
        self.regions.entry(key(block)).or_insert_with(|| {
            let mut statements = Vec::new();
            let mut end = block.steps.end;
            while end > block.steps.start {
                let i = end - 1;
                statements.push(i);
                end = steps[i].op.first_nested_step().unwrap_or(i);
            }
            statements.reverse();
            statements
        })
    }
}

fn key(block: &Block) -> (usize, usize) {
    (block.steps.start, block.steps.end)
}

pub(super) struct Frame {
    root: Region,
    slots: Vec<(usize, Scalar)>,
}

impl Frame {
    pub(super) fn new(body: &Block, slots: Vec<(usize, Scalar)>) -> Self {
        #[cfg(test)]
        FRAME_CREATIONS.set(FRAME_CREATIONS.get() + 1);
        Self {
            root: Region::new(body),
            slots,
        }
    }

    pub(super) fn restore(&mut self, len: usize) -> Vec<Scalar> {
        let mut values = vec![Scalar::Unit; len];
        for (slot, value) in self.slots.drain(..) {
            values[slot] = value;
        }
        values
    }
}

struct Region {
    block: Block,
    position: usize,
    retry: bool,
    control: Option<Box<Control>>,
}

impl Region {
    fn new(block: &Block) -> Self {
        Self {
            block: block.clone(),
            position: 0,
            retry: false,
            control: None,
        }
    }
}

struct Control {
    body: Region,
    phase: Phase,
}

enum Phase {
    Value,
    Boundary,
    MapErr,
    RestoredOrigin,
    Chain(usize),
    Guard(usize),
    Loop {
        index: u64,
        count: u64,
        output: Vec<Scalar>,
    },
    Repeat(Cursor),
    /// The body of a bracket.
    Held(Option<Held>),
    Releasing(Ended),
    /// The `next` function of a serve loop, in this intake.
    Intake(u64, Held),
    /// Its `work` function.
    Work(Held),
}

/// What a request to stop the program does to a parked frame.
pub(super) fn on_stop(frame: &Frame) -> OnStop {
    let mut on_stop = OnStop::Cancel;
    let mut region = &frame.root;
    while let Some(control) = &region.control {
        match control.phase {
            Phase::Intake(id, _) => on_stop = OnStop::EndIntake(id),
            Phase::Releasing(_) => on_stop = OnStop::GoOn,
            _ => {}
        }
        region = &control.body;
    }
    on_stop
}

pub(super) fn parked(exit: &Exit) -> bool {
    matches!(
        exit,
        Exit::Blocked(_)
            | Exit::Sleeping(_)
            | Exit::Waiting(_)
            | Exit::Yielded
            | Exit::JoiningGroup(_)
    )
}

fn abrupt_value(result: Result<Scalar, Exit>) -> Result<Scalar, Exit> {
    match result {
        Err(Exit::Return(value)) => Ok(value),
        other => other,
    }
}

impl Plan {
    pub(super) fn resume_task<const RECORD: bool>(
        &self,
        frame: &mut Frame,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let exit = self.resume_region::<RECORD>(&mut frame.root, run, record);
        if let Err(reason) = &exit
            && parked(reason)
        {
            let mut live = BTreeSet::new();
            let leaf = self.live_region(&frame.root, &run.values, &mut live);
            frame.slots.extend(
                live.into_iter()
                    .map(|slot| (slot, std::mem::replace(&mut run.values[slot], Scalar::Unit))),
            );
            if let Some(output) = &mut run.output {
                let reason = match reason {
                    Exit::Blocked(_) => "channel wait",
                    Exit::Sleeping(_) => "timer wait",
                    Exit::Waiting(_) => "socket wait",
                    Exit::Yielded => "yield",
                    Exit::JoiningGroup(_) => "child scope wait",
                    _ => unreachable!("parked continuation"),
                };
                write!(
                    output,
                    "  task frame ({reason}) at %{} ({}): live",
                    leaf + 1,
                    self.steps[leaf].op.name()
                )
                .unwrap();
                for (slot, _) in &frame.slots {
                    write!(output, " %{slot}: {}", self.slots[*slot]).unwrap();
                }
                writeln!(output).unwrap();
            }
        }
        exit
    }

    /// The group that the owner of an unfinished group is parked at.
    pub(super) fn group_step(&self, frame: &Frame) -> &Step {
        let mut region = &frame.root;
        while let Some(control) = &region.control {
            region = &control.body;
        }
        &self.steps[self.instructions(region)[region.position]]
    }

    /// What cancelling a job that is about to park must do.
    pub(super) fn frame_guard(&self, frame: &Frame, group: bool) -> Guard {
        let mut guard = Guard::None;
        let mut region = &frame.root;
        while let Some(control) = &region.control {
            match control.phase {
                Phase::Releasing(_) => return Guard::Releasing,
                Phase::Held(_) => guard = Guard::Open,
                _ => {}
            }
            region = &control.body;
        }
        // The children of a group may have something to release.
        if group && self.continuations.pairs {
            let ScalarOp::TaskGroup(group) = &self.group_step(frame).op else {
                unreachable!("a group owner is parked at its group")
            };
            let bracket =
                |step: &Step| matches!(&step.op, ScalarOp::TaskPair(pair) if !pair.op.serves());
            let bodies = group.bodies.iter();
            if bodies
                .into_iter()
                .any(|body| self.steps[body.steps.clone()].iter().any(bracket))
            {
                guard = Guard::Open;
            }
        }
        guard
    }

    /// The operation that a parked or cancelled frame is at, or `None` before
    /// its first one.
    pub(super) fn frame_site(&self, frame: &Frame, parked: bool) -> Option<&crate::SourceSpan> {
        let mut region = &frame.root;
        while let Some(control) = &region.control {
            region = &control.body;
        }
        // A finished sleep or yield has already advanced the position.
        let position = if parked && !region.retry {
            region.position.checked_sub(1)?
        } else {
            region.position
        };
        let &index = self.instructions(region).get(position)?;
        self.steps[index].origin.as_ref()
    }

    fn instructions(&self, region: &Region) -> &[usize] {
        &self.continuations.regions[&key(&region.block)]
    }

    fn resume_region<const RECORD: bool>(
        &self,
        region: &mut Region,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let instructions = self.instructions(region);
        // A wait that was cancelled fails where it stands, even if it was the
        // last step. A group first has to stop its children.
        if region.control.is_none()
            && !(region.retry && run.tasks.actor.group.is_some())
            && run.tasks.take_unwind()
        {
            run.abandon_network_call();
            return Err(Exit::Cancelled);
        }
        if region.control.is_none() && std::mem::take(&mut run.tasks.actor.stuck) {
            return Err(super::deadlock("bracket").into());
        }
        while let Some(&i) = instructions.get(region.position) {
            let prior = region.retry || region.control.is_some();
            if !prior
                && self.noted(i)
                && let Some(end) = self.enter_noted::<RECORD>(i, run, record)?
            {
                region.position += instructions[region.position..].partition_point(|&i| i < end);
                continue;
            }
            // The innermost region decides, because it may be releasing.
            if !(prior && self.continuations.pairs) {
                run.tasks.check_cancelled()?;
            }
            if !prior
                && run.optimize
                && let Some(value) = self.folds.value(i + 1)
            {
                run.values[i + 1] = value.into();
                region.position += 1;
                continue;
            }
            if RECORD && !prior {
                record(ScalarEvent::Expression(i, Progress::Enter(None)));
            }
            let result = (|| {
                // A resumed control keeps its earlier work and payload
                // reservation. Its new callback entries are metered below.
                if !prior {
                    self.begin_step(i, run)?;
                }
                if self.continuations.controls[i] {
                    self.resume_control::<RECORD>(i, &mut region.control, run, record)
                } else {
                    let previous = run.task_checkpoint.replace(i);
                    run.tasks.actor.retried = region.retry;
                    let result = self.evaluate_step_body::<RECORD>(i, run, record);
                    run.task_checkpoint = previous;
                    result
                }
            })();
            let retries = |exit: &Exit| {
                matches!(
                    exit,
                    Exit::Blocked(_) | Exit::Waiting(_) | Exit::JoiningGroup(_)
                )
            };
            region.retry = result.as_ref().is_err_and(retries) && region.control.is_none();
            match result {
                Err(exit @ (Exit::Sleeping(_) | Exit::Yielded)) if region.control.is_none() => {
                    self.finish_step::<RECORD>(i, Ok(Scalar::Unit), run, record)?;
                    region.position += 1;
                    return Err(exit);
                }
                Err(exit) if parked(&exit) => return Err(exit),
                result => self.finish_step::<RECORD>(i, result, run, record)?,
            }
            region.position += 1;
        }
        Ok(run.values[region.block.result].clone())
    }

    fn resume_control<const RECORD: bool>(
        &self,
        i: usize,
        pending: &mut Option<Box<Control>>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[i];
        let mut fresh = None;
        let control = if let Some(control) = pending.as_deref_mut() {
            control
        } else {
            let (body, phase) = match &step.op {
                ScalarOp::Boundary(body) => (body, Phase::Boundary),
                ScalarOp::Origin(op @ origins::Op::Scope { body, .. }) => {
                    if op.capability().is_some() {
                        if let Err(error) = Self::validate_origin(step, run) {
                            return resources::provider_error(step, op.name(), error);
                        }
                        (body, Phase::RestoredOrigin)
                    } else {
                        (body, Phase::Value)
                    }
                }
                ScalarOp::Select { arms, .. } => {
                    let selected = usize::from(!run.values[step.src].boolean());
                    branch::<RECORD>(record, i, 0, selected);
                    (&arms[selected], Phase::Value)
                }
                ScalarOp::Logical { rhs, and } => {
                    let value = run.values[step.src].boolean();
                    branch::<RECORD>(record, i, 0, usize::from(value != *and));
                    if value != *and {
                        return Ok(Scalar::Bool(value));
                    }
                    (rhs, Phase::Value)
                }
                ScalarOp::Chain(links) => {
                    let take = run.values[step.src].boolean();
                    branch::<RECORD>(record, i, 0, usize::from(!take));
                    if !take {
                        return Ok(Scalar::Bool(false));
                    }
                    (&links[0], Phase::Chain(0))
                }
                ScalarOp::Match(_) => self.match_guard::<RECORD>(i, 0, run, record),
                ScalarOp::TaskPair(pair) if pair.op.serves() => {
                    let serving = stop::serve();
                    let Some(intake) = Self::begin_intake(step, run)? else {
                        return Ok(Self::stop_reason(run));
                    };
                    (&pair.blocks[0], Phase::Intake(intake, serving))
                }
                ScalarOp::TaskPair(pair) => (&pair.blocks[0], Phase::Held(Some(stop::hold()))),
                ScalarOp::MapErr { input, mapper } => {
                    let Scalar::Result(result) = &run.values[step.src] else {
                        unreachable!()
                    };
                    let Err(error) = result else {
                        return Ok(run.values[step.src].clone());
                    };
                    run.values[*input] = error.as_ref().clone();
                    (mapper, Phase::MapErr)
                }
                ScalarOp::Repeat(repeat) => {
                    let mut cursor = Cursor::new(step, repeat, run)?;
                    let state = seed(repeat, &run.values);
                    match cursor.start(step, repeat, run, state, false)? {
                        Advance::Done(value) => return Ok(value),
                        Advance::Invoke => (&repeat.body, Phase::Repeat(cursor)),
                    }
                }
                ScalarOp::Map { .. } | ScalarOp::TryFold { .. } => {
                    let seed = match &step.op {
                        ScalarOp::TryFold { seed, .. } => run.values[*seed].clone(),
                        _ => Scalar::Unit,
                    };
                    if matches!(step.op, ScalarOp::Map { .. }) {
                        ranges::check_output(step, &run.values[step.src])?;
                    }
                    let count = linear_len(&run.values[step.src]);
                    if count == 0 {
                        return Ok(loop_result(&step.op, seed, Vec::new()));
                    }
                    let capacity =
                        if run.meter.tracks_memory() && matches!(step.op, ScalarOp::Map { .. }) {
                            count
                        } else {
                            0
                        };
                    (
                        self.loop_item(i, 0, seed, run)?,
                        Phase::Loop {
                            index: 0,
                            count: count as u64,
                            output: Vec::with_capacity(capacity),
                        },
                    )
                }
                _ => unreachable!("lowered continuation control"),
            };
            fresh.insert(Control {
                body: Region::new(body),
                phase,
            })
        };
        let result = loop {
            let shield = match &control.phase {
                Phase::Releasing(ended) => Some(run.tasks.raise_shield(ended.first)),
                _ => None,
            };
            let intake = match control.phase {
                Phase::Intake(id, _) => Some(run.tasks.enter_intake(id)),
                _ => None,
            };
            let result = self.resume_region::<RECORD>(&mut control.body, run, record);
            if let Some(intake) = intake {
                run.tasks.leave_intake(intake);
            }
            if let Some(shield) = shield {
                run.tasks.lower_shield(shield);
            }
            if result.as_ref().is_err_and(parked) {
                if let Some(control) = fresh {
                    *pending = Some(Box::new(control));
                }
                return result;
            }
            match &mut control.phase {
                Phase::Value => break result,
                Phase::Held(held) => {
                    let ScalarOp::TaskPair(bracket) = &step.op else {
                        unreachable!()
                    };
                    let held = held.take().expect("an open bracket");
                    match Self::begin_release(bracket, held, result, run) {
                        Ok(ended) => {
                            control.body = Region::new(&bracket.blocks[1]);
                            control.phase = Phase::Releasing(ended);
                        }
                        Err(exit) => break Err(exit),
                    }
                }
                Phase::Releasing(ended) => {
                    let ended = std::mem::take(ended);
                    break Self::end_release(ended, result, run);
                }
                Phase::Intake(..) | Phase::Work(_) => {
                    let ScalarOp::TaskPair(pair) = &step.op else {
                        unreachable!()
                    };
                    match std::mem::replace(&mut control.phase, Phase::Value) {
                        Phase::Intake(id, serving) => {
                            let Some(item) = Self::finish_intake(id, result, run)? else {
                                break Ok(Self::stop_reason(run));
                            };
                            run.values[pair.input] = item;
                            control.body = Region::new(&pair.blocks[1]);
                            control.phase = Phase::Work(serving);
                        }
                        Phase::Work(serving) => {
                            abrupt_value(result)?;
                            let Some(intake) = Self::begin_intake(step, run)? else {
                                break Ok(Self::stop_reason(run));
                            };
                            control.body = Region::new(&pair.blocks[0]);
                            control.phase = Phase::Intake(intake, serving);
                        }
                        _ => unreachable!("a serve loop"),
                    }
                }
                Phase::Boundary => break abrupt_value(result),
                Phase::MapErr => break Ok(Scalar::Result(Err(abrupt_value(result)?.into()))),
                Phase::RestoredOrigin => break result.map(Scalar::ok),
                Phase::Chain(index) => {
                    let value = result?.boolean();
                    let ScalarOp::Chain(links) = &step.op else {
                        unreachable!()
                    };
                    *index += 1;
                    let Some(link) = links.get(*index) else {
                        break Ok(Scalar::Bool(value));
                    };
                    branch::<RECORD>(record, i, *index, usize::from(!value));
                    if !value {
                        break Ok(Scalar::Bool(false));
                    }
                    control.body = Region::new(link);
                }
                Phase::Guard(index) => {
                    let value = result?;
                    let ScalarOp::Match(matched) = &step.op else {
                        unreachable!()
                    };
                    let selected = !matched.arms[*index].guarded || value.boolean();
                    if *index + 1 < matched.arms.len() {
                        branch::<RECORD>(record, i, *index, usize::from(!selected));
                    }
                    let (body, phase) = if selected {
                        if RECORD {
                            record(ScalarEvent::MatchSelected(i, *index));
                        }
                        (&matched.blocks[2 * *index + 1], Phase::Value)
                    } else {
                        self.match_guard::<RECORD>(i, *index + 1, run, record)
                    };
                    control.body = Region::new(body);
                    control.phase = phase;
                }
                Phase::Loop {
                    index,
                    count,
                    output,
                } => {
                    let (state, stop) = self.loop_next(i, result, output)?;
                    *index += 1;
                    if stop && matches!(step.op, ScalarOp::TryFold { .. }) {
                        break Ok(state);
                    }
                    if stop || *index == *count {
                        break Ok(loop_result(&step.op, state, std::mem::take(output)));
                    }
                    control.body = Region::new(self.loop_item(i, *index, state, run)?);
                }
                Phase::Repeat(cursor) => {
                    let ScalarOp::Repeat(repeat) = &step.op else {
                        unreachable!("lowered repetition");
                    };
                    result?;
                    match cursor.complete(step, repeat, self, run, false)? {
                        Advance::Done(value) => break Ok(value),
                        Advance::Invoke => control.body = Region::new(&repeat.body),
                    }
                }
            }
        };
        *pending = None;
        result
    }

    fn match_guard<const RECORD: bool>(
        &self,
        i: usize,
        start: usize,
        run: &Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> (&Block, Phase) {
        let step = &self.steps[i];
        let ScalarOp::Match(matched) = &step.op else {
            unreachable!()
        };
        for (index, arm) in matched.arms.iter().enumerate().skip(start) {
            if arm.pattern.matches(&run.values[step.src]) {
                return (&matched.blocks[2 * index], Phase::Guard(index));
            }
            if RECORD && index + 1 < matched.arms.len() {
                record(ScalarEvent::Arm {
                    step: i,
                    decision: index,
                    selected: 1,
                });
            }
        }
        unreachable!("checked match exhaustiveness")
    }

    fn loop_item(
        &self,
        i: usize,
        index: u64,
        state: Scalar,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<&Block, Exit> {
        let step = &self.steps[i];
        run.enter_iteration(step)?;
        Ok(match &step.op {
            ScalarOp::Map { item, body, .. } => {
                run.values[*item] = linear_item(&run.values[step.src], index as usize);
                body
            }
            ScalarOp::TryFold {
                arguments: [state_slot, item],
                body,
                ..
            } => {
                run.values[*state_slot] = state;
                run.values[*item] = linear_item(&run.values[step.src], index as usize);
                body
            }
            _ => unreachable!("lowered repetition"),
        })
    }

    fn loop_next(
        &self,
        i: usize,
        result: Result<Scalar, Exit>,
        output: &mut Vec<Scalar>,
    ) -> Result<(Scalar, bool), Exit> {
        let step = &self.steps[i];
        match &step.op {
            ScalarOp::Map { .. } => {
                output.push(abrupt_value(result)?);
                Ok((Scalar::Unit, false))
            }
            ScalarOp::TryFold { seed, body, .. } => match abrupt_value(result)? {
                Scalar::Result(Ok(state)) => {
                    let actual = self.slots[body.result].ok_or_self();
                    check_from(actual, &state, &self.slots[*seed])
                        .map_err(|error| loop_failure(step, FailureClass::Postcondition, error))?;
                    Ok((state.as_ref().clone(), false))
                }
                state @ Scalar::Result(Err(_)) => Ok((state, true)),
                _ => unreachable!("checked tryFold step"),
            },
            _ => unreachable!("lowered repetition"),
        }
    }

    /// Collect the uses of the unexecuted suffix of each active region.
    /// A pending control writes its result before its parent suffix runs.
    /// Selected arms contribute only their live suffix; possible guard
    /// fallbacks and loop backedges also contribute their captures.
    fn live_region(&self, region: &Region, values: &[Scalar], live: &mut BTreeSet<usize>) -> usize {
        let statements = self.instructions(region);
        let current = statements.get(region.position).copied();
        let start = current.map_or(region.block.steps.end, |i| {
            self.steps[i].op.first_nested_step().unwrap_or(i)
        });
        if let Some(control) = &region.control {
            let i = current.unwrap();
            self.live_suffix(i + 1, &region.block, live);
            live.remove(&(i + 1));
            let step = &self.steps[i];
            match control.phase {
                Phase::Chain(index) => {
                    for block in &step.op.nested()[index + 1..] {
                        self.live_suffix(block.steps.start, block, live);
                    }
                }
                Phase::Guard(index) => {
                    let ScalarOp::Match(matched) = &step.op else {
                        unreachable!()
                    };
                    let arm = &matched.arms[index];
                    let body = &matched.blocks[index * 2 + 1];
                    self.live_suffix(body.steps.start, body, live);
                    if arm.guarded {
                        live.insert(step.src);
                        for block in &matched.blocks[index * 2 + 2..] {
                            self.live_suffix(block.steps.start, block, live);
                        }
                    }
                }
                Phase::Held(_) => {
                    let ScalarOp::TaskPair(bracket) = &step.op else {
                        unreachable!()
                    };
                    let release = &bracket.blocks[1];
                    self.live_suffix(release.steps.start, release, live);
                }
                Phase::Intake(..) | Phase::Work(_) => {
                    for block in step.op.nested() {
                        self.live_suffix(block.steps.start, block, live);
                    }
                }
                Phase::Loop { index, count, .. } if index + 1 < count => {
                    live.insert(step.src);
                    let body = &control.body.block;
                    self.live_suffix(body.steps.start, body, live);
                }
                Phase::Repeat(ref cursor) => {
                    let ScalarOp::Repeat(repeat) = &step.op else {
                        unreachable!("lowered repetition");
                    };
                    live.extend(cursor.remaining_sources(step, repeat, values));
                    if cursor.may_repeat() {
                        self.live_suffix(repeat.body.steps.start, &repeat.body, live);
                    }
                }
                _ => {}
            }
            self.live_region(&control.body, values, live)
        } else {
            // A later region may reference a value that the remaining
            // instructions in this one will compute before that use.
            live.retain(|&slot| slot <= start || slot > region.block.steps.end);
            self.live_suffix(start, &region.block, live);
            current
                .or_else(|| statements.last().copied())
                .expect("a leaf parked at an instruction")
        }
    }

    fn live_suffix(&self, start: usize, block: &Block, live: &mut BTreeSet<usize>) {
        let reads = self.steps[start..block.steps.end]
            .iter()
            .flat_map(step_reads);
        live.extend(
            reads
                .chain([block.result])
                .filter(|&slot| slot <= start && (slot != 0 || !self.inputs.is_empty())),
        );
    }

    pub(in crate::composite::scalars) fn task_captures(&self, body: &Block) -> BTreeSet<usize> {
        let mut live = BTreeSet::new();
        self.live_suffix(body.steps.start, body, &mut live);
        live
    }
}

pub(in crate::composite::scalars) fn step_reads(step: &Step) -> impl Iterator<Item = usize> + '_ {
    let reads_source = !matches!(
        &step.op,
        ScalarOp::Argument(_)
            | ScalarOp::Constant(..)
            | ScalarOp::Collection(_)
            | ScalarOp::Product(..)
            | ScalarOp::Construct(..)
            | ScalarOp::ArrayCall(..)
            | ScalarOp::Recurse(..)
            | ScalarOp::Interpolate(_)
            | ScalarOp::Sum(super::super::Sum::None)
            | ScalarOp::Task(TaskOp::Yield | TaskOp::Scope | TaskOp::RequestStop, _)
            | ScalarOp::Boundary(_)
            | ScalarOp::LoopInput { .. }
            | ScalarOp::MapItem
            | ScalarOp::MapErrInput
            | ScalarOp::TaskPair(_)
            | ScalarOp::PairInput(_)
            | ScalarOp::FoldItem
            | ScalarOp::FoldState
            | ScalarOp::Stream(super::super::StreamOp::Item | super::super::StreamOp::State)
    ) && !matches!(&step.op, ScalarOp::Host(host, _) if host.arity() == 0)
        && !matches!(&step.op, ScalarOp::TaskGroup(group) if !group.op.maps())
        && !matches!(&step.op, ScalarOp::Origin(op @ origins::Op::Scope { .. }) if op.capability().is_none());
    reads_source
        .then_some(step.src)
        .into_iter()
        .chain(step.op.operands())
        .chain(step.op.nested().iter().map(|block| block.result))
}

fn branch<const RECORD: bool>(
    record: &mut impl FnMut(ScalarEvent),
    step: usize,
    decision: usize,
    selected: usize,
) {
    if RECORD {
        record(ScalarEvent::Arm {
            step,
            decision,
            selected,
        });
    }
}

fn loop_failure(step: &Step, class: FailureClass, error: String) -> ExecutionFailure {
    resources::at(
        step,
        step.op.name(),
        ExecutionFailure::new(class, step.op.name(), error),
    )
}

fn loop_result(op: &ScalarOp, state: Scalar, output: Vec<Scalar>) -> Scalar {
    match op {
        ScalarOp::Map { .. } => Scalar::Seq(output.into()),
        ScalarOp::TryFold { .. } => Scalar::ok(state),
        _ => state,
    }
}

#[cfg(test)]
thread_local! {
    static FRAME_CREATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::FRAME_CREATIONS;
    use crate::modules::{EffectBindings, EffectGrants, Project, VirtualProvider};

    #[test]
    fn pure_ordered_map_does_not_allocate_any_task_frames() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        std::fs::write(
            &file,
            r#"use std.task as task
double(x) ← x * 2
run(xs, unit) ←
  child ← task.spawn(unit ↦ map(double, xs), [])
  match task.join(child)
    Some(values) → values
    None → xs
main(spawn, xs) : Bool × Seq Int → Seq Int ←
  if spawn then task.scope(run(xs)) else map(double, xs)
"#,
        )
        .unwrap();
        let linked = Project::load(file).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        let grants = EffectGrants::default();
        let mut provider = VirtualProvider::default();
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let before = FRAME_CREATIONS.get();
        let expected = plan
            .reference("[false,[1,2,3]]", false, &mut bindings)
            .unwrap();
        let actual = plan
            .run_entry("[false,[1,2,3]]", false, &mut bindings)
            .unwrap();
        assert_eq!(expected, actual);
        assert_eq!(actual.0, "⟨result: [2, 4, 6]⟩");
        assert_eq!(FRAME_CREATIONS.get(), before);
        assert_eq!(
            plan.run_entry("[true,[1,2,3]]", false, &mut bindings)
                .unwrap(),
            expected
        );
        assert_eq!(FRAME_CREATIONS.get(), before + 1);
    }
}
