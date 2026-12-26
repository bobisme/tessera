//! `task.serve` and `task.requestStop` of a packaged program. A loop runs its
//! `next` and its `work` function here, on the stack of the task that called it.
//! One run of `next` is an intake. A request to stop the program ends every
//! intake that waits, and nothing else. The rules are those of the interpreter;
//! see `src/composite/scalars/tasks/serve.rs`.
//!
//! Only the two helpers at the end refer to this, so linkers leave it out of a
//! program without loops. The first call gives the scheduler the table of the
//! functions that it needs.
use super::{
    super::{
        super::{effects::wire::Context, stop, stop_request},
        Invocation,
        rows_v1::Block,
    },
    Intake, OnStop, Runtime, Stop, Tasks, Ticket,
};
use std::{collections::BTreeMap, hint::black_box, mem::ManuallyDrop, ptr::NonNull};
use stop_request::{Held, Stop as Request, StopReason};

/// What the scheduler asks once a program has begun a loop, or has asked to
/// stop itself.
pub(super) struct Loops {
    /// Whether a request to stop has ended the intake that the task runs.
    pub(super) ended: fn(&Tasks) -> bool,
    pub(super) see_stop: fn(&mut Tasks, Request),
    pub(super) in_intake: fn(&Tasks) -> bool,
    pub(super) interrupt: fn(&Tasks, shared: bool) -> bool,
    pub(super) end_join: fn(&mut Tasks, Ticket) -> Result<(), Stop>,
    pub(super) end_channel: fn(&mut Tasks, u64, waited: Option<bool>) -> Result<(), Stop>,
    pub(super) closing: fn(&mut Tasks, Closed),
    state: State,
}

/// The channels that are about to close.
pub(super) enum Closed {
    One(u64),
    /// Those that this child receives from.
    By(Ticket),
}

struct State {
    /// The program was asked to stop.
    requested: Option<StopReason>,
    /// Since the program itself asked, the first signal does not cancel it.
    finishing: Option<Held>,
    /// Running intakes, and whether a stop has ended each.
    intakes: BTreeMap<u64, bool>,
    next: Intake,
}

/// Give the scheduler this table, once. A wait before that can have seen a signal
/// already, and then its reason is the one that counts.
fn install(tasks: &mut Tasks) {
    let seen = tasks.all_cancelled;
    tasks.loops.get_or_insert_with(|| {
        let requested = match stop::interrupt_waits(stop_request::Interrupt::Never) {
            Request::Cancelled(reason) if seen => Some(reason),
            _ => None,
        };
        let loops = Box::new(Loops {
            ended: Tasks::intake_ended,
            see_stop: Tasks::see_request,
            in_intake: Tasks::in_intake,
            interrupt: Tasks::ends_intake,
            end_join: Tasks::end_join,
            end_channel: Tasks::end_channel,
            closing: Tasks::closing,
            state: State {
                requested,
                finishing: None,
                intakes: BTreeMap::new(),
                next: Intake::MIN,
            },
        });
        // It stays until the process ends. An optimizer that knew the only
        // table would call its functions directly.
        black_box(NonNull::from(Box::leak(loops)))
    });
}

impl Tasks {
    fn state(&self) -> &State {
        // SAFETY: the table is never freed, and only `state_mut` changes it.
        unsafe { &self.loops.expect("the loops").as_ref().state }
    }

    fn state_mut(&mut self) -> &mut State {
        // SAFETY: as above, and nothing else borrows it through these tasks.
        unsafe { &mut self.loops.expect("the loops").as_mut().state }
    }

    /// The task `first` and the tasks that opened the scopes around it.
    fn owners(&self, first: Option<Ticket>) -> impl Iterator<Item = Ticket> + '_ {
        std::iter::successors(first, |Ticket(scope, _)| self.parents.get(scope).copied())
    }

    /// Whether the task is part of a running intake.
    fn started_in_intake(&self, task: Option<Ticket>) -> bool {
        !self.state().intakes.is_empty()
            && (self.owners(task))
                .find_map(|Ticket(scope, slot)| self.scopes[&scope].in_intake(slot))
                .unwrap_or(false)
    }

    /// Whether a stop cancelled the task, or one that owns it.
    fn is_stopped(&self, task: Option<Ticket>) -> bool {
        self.state().requested.is_some()
            && (self.owners(task)).any(|Ticket(scope, slot)| self.scopes[&scope].stopped(slot))
    }

    /// Whether the current operation is part of an intake. A release is not part
    /// of the intakes around it.
    fn in_intake(&self) -> bool {
        let kept = &self.actor.kept;
        kept.intake.is_some() || kept.shield.is_none() && self.started_in_intake(self.actor.running)
    }

    fn intake_ended(&self) -> bool {
        (self.actor.kept.intake).is_some_and(|id| self.state().intakes[&id.get()])
    }

    /// Whether a request to stop ends the wait that comes next. Other tasks wait
    /// at the same time if it is `shared`.
    fn ends_intake(&self, shared: bool) -> bool {
        self.state().requested.is_none() && (shared || self.in_intake())
    }

    /// The current wait looks for a request to stop, which ends it if it is part
    /// of an intake.
    fn see_request(&mut self, request: Request) {
        self.end_intakes(request);
        self.end_intake();
    }

    /// If the program was asked to stop, end the intakes that wait.
    fn end_intakes(&mut self, request: Request) {
        if let Request::Requested(reason) | Request::Cancelled(reason) = request {
            self.state_mut().requested.get_or_insert(reason);
            self.stopped = true;
        }
        if self.state().requested.is_none() || self.state().intakes.is_empty() {
            return;
        }
        let owner = |id| self.parents.get(id).copied();
        let owners: Vec<_> = (self.scopes.keys())
            .map(|id| self.started_in_intake(owner(id)))
            .collect();
        let mut intakes = std::mem::take(&mut self.state_mut().intakes);
        for (scope, owner) in self.scopes.values_mut().zip(owners) {
            scope.end_intakes(&mut intakes, owner);
            for timer in scope.take_cancelled_timers() {
                self.timers.remove(&timer);
            }
        }
        self.state_mut().intakes = intakes;
    }

    /// If the program was asked to stop, end the current intake, or cancel the
    /// current task if an intake started it. That does not end the intake,
    /// which may have its item already. This belongs where a wait begins, or has
    /// ended without a result.
    fn end_intake(&mut self) {
        if self.state().requested.is_none() || self.actor.kept.goes_on {
            return;
        }
        if let Some(id) = self.actor.kept.intake {
            self.state_mut().intakes.insert(id.get(), true);
        } else if self.in_intake() {
            let Ticket(scope, slot) = self.actor.running.expect("a task of an intake");
            self.scope(scope).stop(slot);
        }
    }

    /// The child was cancelled. If a stop did that, the wait for it has no
    /// result.
    fn end_join(&mut self, Ticket(scope, slot): Ticket) -> Result<(), Stop> {
        self.end_empty_wait(self.scopes[&scope].stopped(slot))
    }

    /// The channel is closed: a receiver found its end, or a sender that has
    /// `waited` or not got its message back. If a stop closed it, and this would
    /// wait otherwise, then that is no result.
    fn end_channel(&mut self, channel: u64, waited: Option<bool>) -> Result<(), Stop> {
        let fifo = &self.channels[&channel].fifo;
        let waits = waited.is_none_or(|waited| waited || fifo.was_full());
        self.end_empty_wait(waits && fifo.closed_by_stop())
    }

    fn end_empty_wait(&mut self, by_stop: bool) -> Result<(), Stop> {
        if by_stop {
            self.end_intake();
            self.check_running()?;
        }
        Ok(())
    }

    fn closing(&mut self, closed: Closed) {
        let by = match closed {
            Closed::One(_) => self.actor.running,
            Closed::By(ticket) => Some(ticket),
        };
        let stopped = self.is_stopped(by);
        for (id, channel) in &mut self.channels {
            let closes = match closed {
                Closed::One(one) => *id == one,
                Closed::By(ticket) => channel.receiver == Some(ticket),
            };
            if closes {
                channel.fifo.closing(stopped);
            }
        }
    }

    /// Forget an intake that has ended. If a stop ended it, cancel the tasks
    /// that it started.
    fn end_children(&mut self, id: u64, stopped: bool) {
        let outer = self.actor.kept.intake.map(Intake::get);
        for scope in self.scopes.values_mut() {
            scope.leave_intake(id, outer, stopped);
            for timer in scope.take_cancelled_timers() {
                self.timers.remove(&timer);
            }
        }
    }
}

/// Run a loop until the program is asked to stop. Return the reason.
///
/// No signal is lost while it begins. Before `serve` counts this loop, a signal
/// ends the process at once, or cancels the program if a bracket is open. After
/// that, it asks the loop to stop. Each round looks for both before `next`, the
/// first one too, and the handler keeps what it has seen.
fn serve(runtime: Runtime, args: [u64; 6]) -> Result<u64, Stop> {
    runtime.with(install);
    let _serving = stop_request::serve();
    let [next, next_row, next_len, work, work_row, work_len] = args;
    let rows = [[next_row, next_len], [work_row, work_len]];
    // The caller keeps both, and releases them after the loop.
    let borrow = |row| unsafe { Block::admit(0, false, row) }.map(ManuallyDrop::new);
    let [Some(next_row), Some(work_row)] = rows.map(borrow) else {
        return Err(Stop::Failed(super::Report::protocol()));
    };
    let floor = runtime.with(|tasks| tasks.floor());
    let call = |function, row| {
        let result = runtime.call_with(function, row);
        result.map_err(|stop| runtime.unwind(stop, floor))
    };
    loop {
        // The `next` of `std.task` yields first, and that looks as well. So no
        // program can tell whether this line is there. It keeps the rule in the
        // runtime, as in the other engines, whatever `next` begins with.
        runtime.notice_stop()?;
        let begun = runtime.with(|tasks| {
            let state = tasks.state_mut();
            if let Some(reason) = state.requested {
                return Err(reason);
            }
            let id = state.next;
            state.next = id.saturating_add(1);
            state.intakes.insert(id.get(), false);
            Ok((id, tasks.actor.kept.intake.replace(id)))
        });
        let (id, outer) = match begun {
            Ok(begun) => begun,
            Err(reason) => return Ok(reason as u64),
        };
        let item = call(next, &next_row);
        let item = runtime.with(|tasks| {
            tasks.actor.kept.intake = outer;
            let ended = tasks.state_mut().intakes.remove(&id.get());
            let stopped = ended.expect("a running intake") && matches!(item, Err(Stop::Cancelled));
            tasks.end_children(id.get(), stopped);
            if stopped {
                // This also ends an intake around the loop. The task itself can
                // have been cancelled as well.
                tasks.end_intake();
                tasks.check_cancelled()?;
                return Ok(None);
            }
            item.map(Some)
        })?;
        let Some(item) = item else {
            let reason = runtime.with(|tasks| tasks.state().requested);
            return Ok(reason.expect("a request to stop") as u64);
        };
        // `work` reads it at once, and nothing switches before that.
        runtime.with(|tasks| tasks.outcome = (super::Op::RETURNED, item.handle()));
        call(work, &work_row)?;
    }
}

/// Every loop ends at the next wait of any task. The caller goes on.
fn request_stop(runtime: Runtime) {
    runtime.with(|tasks| {
        install(tasks);
        let state = tasks.state_mut();
        state.requested.get_or_insert(StopReason::Requested);
        state.finishing.get_or_insert_with(stop_request::serve);
        tasks.stopped = true;
    });
}

/// The context, a site, and the number and the captured row of each function in;
/// two status words out, the second with the reason. This calls the scheduler
/// itself: a transport of its own would be in `dispatch` of every program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_serve_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        let [context, site] = a.cast::<[u64; 2]>().read();
        let state = (*(context as *const Context)).state.cast::<Invocation>();
        let served = serve(Runtime(state), a.add(2).cast::<[u64; 6]>().read());
        let result = match served {
            Ok(reason) => [0, reason],
            Err(stop) => {
                let [status, payload, ..] = (*state).stop(site as usize, stop);
                [status, payload]
            }
        };
        r.cast::<[u64; 2]>().write(result);
    }
    0
}

/// The context and a site in; two zero words out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_request_stop_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        let context = a.read() as *const Context;
        request_stop(Runtime((*context).state.cast::<Invocation>()));
        r.cast::<[u64; 2]>().write([0; 2]);
    }
    0
}

impl super::Kept {
    /// What a request to stop does while the task is parked with this.
    pub(super) fn on_stop(&self) -> OnStop {
        match self.intake {
            _ if self.goes_on => OnStop::GoOn,
            Some(id) => OnStop::EndIntake(id.get()),
            None if self.releasing() => OnStop::GoOn,
            None => OnStop::Cancel,
        }
    }
}
