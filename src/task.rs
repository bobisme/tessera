//! State machine shared by the scalar interpreter and task drivers.
use crate::simulation::Timer;
use crate::{ExecutionFailure, FailureClass};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
};

pub(crate) mod fifo;

#[derive(Clone, Copy)]
pub(crate) struct Wait {
    pub(crate) channel: u64,
    pub(crate) send: bool,
}

/// A stable task identity: zero-based child ordinals from the root.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Path(Vec<u64>);

impl Path {
    pub fn ordinals(&self) -> &[u64] {
        &self.0
    }

    pub(crate) fn child(&self, ordinal: u64) -> Option<Self> {
        if self.0.len() >= 64 {
            return None;
        }
        let mut path = self.clone();
        path.0.push(ordinal);
        Some(path)
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("root")?;
        for ordinal in &self.0 {
            write!(f, "/{ordinal}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket(pub(crate) u64, pub(crate) usize);

enum State<J, V> {
    Ready(J),
    Waiting(J, Wait),
    Sleeping(J, Timer),
    Running { cancel: bool },
    Finished(Option<V>),
    Joined,
}

struct Child<J, V> {
    path: Path,
    state: State<J, V>,
}

pub(crate) struct Scope<J, V> {
    id: u64,
    owner: Path,
    children: Vec<Child<J, V>>,
    ready: VecDeque<usize>,
    cancelled_timers: Vec<Timer>,
    primary: Option<(Path, ExecutionFailure)>,
    secondary: BTreeMap<Path, ExecutionFailure>,
}

impl<J, V> Scope<J, V> {
    pub(crate) fn new(id: u64, owner: Path) -> Self {
        Self {
            id,
            owner,
            children: Vec::new(),
            ready: VecDeque::new(),
            cancelled_timers: Vec::new(),
            primary: None,
            secondary: BTreeMap::new(),
        }
    }

    pub(crate) fn spawn(&mut self, path: Path, job: J) -> Result<Ticket, ExecutionFailure> {
        const MAX_CHILDREN: usize = 256;
        if self.children.len() == MAX_CHILDREN {
            return Err(ExecutionFailure::new(
                FailureClass::ResourceLimit,
                "spawn",
                "task scope permits at most 256 spawns",
            ));
        }
        let slot = self.children.len();
        self.children.push(Child {
            path,
            state: State::Ready(job),
        });
        self.ready.push_back(slot);
        Ok(Ticket(self.id, slot))
    }

    pub(crate) fn next(&mut self) -> Option<(usize, Path, J)> {
        while let Some(slot) = self.ready.pop_front() {
            if let Some(job) = self.take_ready(slot) {
                return Some(job);
            }
        }
        None
    }

    pub(crate) fn runnable(&self) -> Vec<(Path, usize)> {
        let mut runnable: Vec<_> = self
            .children
            .iter()
            .enumerate()
            .filter(|(_, child)| matches!(child.state, State::Ready(_)))
            .map(|(slot, child)| (child.path.clone(), slot))
            .collect();
        runnable.sort_unstable();
        runnable
    }

    pub(crate) fn has_runnable(&self) -> bool {
        self.children
            .iter()
            .any(|child| matches!(child.state, State::Ready(_)))
    }

    pub(crate) fn take_runnable(&mut self, slot: usize) -> (usize, Path, J) {
        self.ready.retain(|&ready| ready != slot);
        self.take_ready(slot).expect("selected runnable child")
    }

    fn take_ready(&mut self, slot: usize) -> Option<(usize, Path, J)> {
        let child = &mut self.children[slot];
        if !matches!(child.state, State::Ready(_)) {
            return None;
        }
        let State::Ready(job) =
            std::mem::replace(&mut child.state, State::Running { cancel: false })
        else {
            unreachable!()
        };
        Some((slot, child.path.clone(), job))
    }

    pub(crate) fn park(&mut self, slot: usize, job: J, wait: Wait) {
        let child = &mut self.children[slot];
        assert!(matches!(child.state, State::Running { cancel: false }));
        child.state = State::Waiting(job, wait);
    }

    pub(crate) fn yield_ready(&mut self, slot: usize, job: J) {
        let child = &mut self.children[slot];
        assert!(matches!(child.state, State::Running { cancel: false }));
        child.state = State::Ready(job);
        self.ready.push_back(slot);
    }

    pub(crate) fn sleep(&mut self, slot: usize, job: J, timer: Timer) {
        let child = &mut self.children[slot];
        assert!(matches!(child.state, State::Running { cancel: false }));
        child.state = State::Sleeping(job, timer);
    }

    pub(crate) fn wake_timers(&mut self, timers: &[Timer]) {
        for (slot, child) in self.children.iter_mut().enumerate() {
            if matches!(&child.state, State::Sleeping(_, timer) if timers.binary_search(timer).is_ok())
            {
                let State::Sleeping(job, _) =
                    std::mem::replace(&mut child.state, State::Finished(None))
                else {
                    unreachable!()
                };
                child.state = State::Ready(job);
                self.ready.push_back(slot);
            }
        }
    }

    pub(crate) fn take_cancelled_timers(&mut self) -> Vec<Timer> {
        std::mem::take(&mut self.cancelled_timers)
    }

    pub(crate) fn sleeping(&self) -> bool {
        self.children
            .iter()
            .any(|child| matches!(child.state, State::Sleeping(..)))
    }

    pub(crate) fn wake(&mut self, mut ready: impl FnMut(Wait) -> bool) {
        for (slot, child) in self.children.iter_mut().enumerate() {
            if matches!(&child.state, State::Waiting(_, wait) if ready(*wait)) {
                let State::Waiting(job, _) =
                    std::mem::replace(&mut child.state, State::Finished(None))
                else {
                    unreachable!()
                };
                child.state = State::Ready(job);
                self.ready.push_back(slot);
            }
        }
    }

    pub(crate) fn waiting(&self) -> bool {
        self.children
            .iter()
            .any(|child| matches!(child.state, State::Waiting(..) | State::Sleeping(..)))
    }

    pub(crate) fn cancelled(&self, slot: usize) -> bool {
        matches!(self.children[slot].state, State::Running { cancel: true })
    }

    pub(crate) fn failed(&self) -> bool {
        self.primary.is_some()
    }

    pub(crate) fn complete(&mut self, slot: usize, outcome: Result<Option<V>, ExecutionFailure>) {
        let child = &mut self.children[slot];
        assert!(matches!(child.state, State::Running { .. }));
        match outcome {
            Ok(value) => child.state = State::Finished(value),
            Err(failure) => {
                child.state = State::Finished(None);
                self.fail(self.children[slot].path.clone(), failure);
            }
        }
    }

    pub(crate) fn owner_failed(&mut self, failure: ExecutionFailure) {
        self.fail(self.owner.clone(), failure);
    }

    fn fail(&mut self, path: Path, failure: ExecutionFailure) {
        if self.primary.is_some() {
            self.secondary.insert(path, failure);
        } else {
            self.primary = Some((path, failure));
            self.cancel_all();
        }
    }

    pub(crate) fn cancel_all(&mut self) {
        for child in &mut self.children {
            if let Some(timer) = Self::request_cancel(child) {
                self.cancelled_timers.push(timer);
            }
        }
    }

    fn request_cancel(child: &mut Child<J, V>) -> Option<Timer> {
        match &mut child.state {
            State::Ready(_) | State::Waiting(..) => child.state = State::Finished(None),
            State::Sleeping(_, timer) => {
                let timer = *timer;
                child.state = State::Finished(None);
                return Some(timer);
            }
            State::Running { cancel } => *cancel = true,
            State::Finished(_) | State::Joined => {}
        }
        None
    }

    fn owned_child(
        &mut self,
        owner: &Path,
        ticket: Ticket,
        operation: &'static str,
    ) -> Result<&mut Child<J, V>, ExecutionFailure> {
        if self.id == ticket.0
            && self.owner == *owner
            && let Some(child) = self.children.get_mut(ticket.1)
            && !matches!(child.state, State::Joined)
        {
            return Ok(child);
        }
        Err(ExecutionFailure::new(
            FailureClass::Precondition,
            operation,
            "task ticket belongs to a different scope or has already been joined",
        ))
    }

    pub(crate) fn cancel(
        &mut self,
        owner: &Path,
        ticket: Ticket,
    ) -> Result<Option<Path>, ExecutionFailure> {
        let child = self.owned_child(owner, ticket, "cancel")?;
        let stopped = matches!(
            child.state,
            State::Ready(_) | State::Waiting(..) | State::Sleeping(..)
        )
        .then(|| child.path.clone());
        if let Some(timer) = Self::request_cancel(child) {
            self.cancelled_timers.push(timer);
        }
        Ok(stopped)
    }

    pub(crate) fn join_ready(
        &mut self,
        owner: &Path,
        ticket: Ticket,
    ) -> Result<bool, ExecutionFailure> {
        Ok(matches!(
            self.owned_child(owner, ticket, "joinUntil")?.state,
            State::Finished(_)
        ))
    }

    /// Outer `None` means waiting; inner `None` means cancelled.
    pub(crate) fn join(
        &mut self,
        owner: &Path,
        ticket: Ticket,
    ) -> Result<Option<Option<V>>, ExecutionFailure> {
        let child = self.owned_child(owner, ticket, "join")?;
        Ok(if let State::Finished(value) = &mut child.state {
            let value = value.take();
            child.state = State::Joined;
            Some(value)
        } else {
            None
        })
    }

    pub(crate) fn finish(self) -> Result<(), ExecutionFailure> {
        assert!(
            self.children
                .iter()
                .all(|child| { matches!(child.state, State::Finished(_) | State::Joined) })
        );
        let Some((path, mut failure)) = self.primary else {
            return Ok(());
        };
        use std::fmt::Write;
        write!(failure.message, " [task {path}]").unwrap();
        let mut related = std::mem::take(&mut failure.related).into_vec();
        for (path, secondary) in self.secondary {
            write!(
                failure.message,
                "\nsecondary task failure at {path} ({}): {}",
                secondary.class.as_str(),
                secondary.message
            )
            .unwrap();
            related.extend(secondary.declaration.iter().map(|span| (**span).clone()));
            related.extend(secondary.call.iter().map(|span| (**span).clone()));
            related.extend(secondary.related.iter().cloned());
            failure.push_cleanup(secondary);
        }
        failure.related = related.into();
        Err(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, Scope};
    use crate::{ExecutionFailure, FailureClass};

    #[test]
    fn first_observed_failure_retains_later_checked_exits_in_spawn_order() {
        let root = Path::default();
        let mut scope = Scope::<(), ()>::new(0, root.clone());
        for ordinal in 0..4 {
            scope.spawn(root.child(ordinal).unwrap(), ()).unwrap();
        }
        let earlier = scope.next().unwrap().0;
        let later = scope.next().unwrap().0;
        let winner = scope.next().unwrap().0;
        scope.complete(
            winner,
            Err(ExecutionFailure::new(
                FailureClass::Arithmetic,
                "body",
                "primary",
            )),
        );
        assert!(scope.cancelled(earlier));
        assert!(scope.cancelled(later));
        assert!(scope.next().is_none());
        for (slot, message) in [(later, "later"), (earlier, "earlier")] {
            scope.complete(
                slot,
                Err(ExecutionFailure::new(
                    FailureClass::HostOperation,
                    "cleanup",
                    message,
                )),
            );
        }
        let failure = scope.finish().unwrap_err();
        assert_eq!(failure.class, FailureClass::Arithmetic);
        assert_eq!(failure.operation.as_deref(), Some("body"));
        assert_eq!(
            failure.message.lines().collect::<Vec<_>>(),
            [
                "primary [task root/2]",
                "secondary task failure at root/0 (host_operation): earlier",
                "secondary task failure at root/1 (host_operation): later",
            ]
        );
    }
}
