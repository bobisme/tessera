//! State machine shared by the scalar interpreter and task drivers.
use crate::simulation::Timer;
use crate::{ExecutionFailure, FailureClass};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
};

pub(crate) mod fifo;

include!("task/path.rs");
task_path!(#[derive(serde::Serialize, serde::Deserialize)] #[serde(transparent)]);

include!("task/scope.rs");

#[cfg(test)]
mod tests {
    use super::{MAX_CHILDREN, Path, Scope};
    use crate::{ExecutionFailure, FailureClass};

    fn finish_next(scope: &mut Scope<u32, u32>) -> usize {
        let (slot, _, job) = scope.next().unwrap();
        scope.complete(slot, Ok(Some(job)));
        slot
    }

    #[test]
    fn a_scope_forgets_children_that_nothing_can_join() {
        let root = Path::default();
        let mut scope = Scope::new(0, root.clone());
        let kept = scope.spawn(root.clone(), 7).unwrap();
        finish_next(&mut scope);
        for round in 0..2 * MAX_CHILDREN {
            let joined = scope.spawn(root.clone(), 1).unwrap();
            let unread = scope.spawn(root.clone(), 2).unwrap();
            scope.detach(unread);
            assert_eq!(finish_next(&mut scope), joined.1);
            assert_eq!(finish_next(&mut scope), unread.1);
            assert_eq!(scope.join(&root, joined).unwrap(), Some(Some(1)));
            assert!(scope.children.0.len() <= 3, "{round}");
            assert!(scope.join(&root, joined).is_err());
        }
        assert_eq!(scope.join(&root, kept).unwrap(), Some(Some(7)));
        assert!(scope.join(&root, kept).is_err());
        assert!(scope.finish().is_ok());
    }

    #[test]
    fn a_scope_counts_children_that_run_or_can_be_joined() {
        let root = Path::default();
        let mut scope = Scope::new(0, root.clone());
        for at in 0..MAX_CHILDREN {
            let ticket = scope.spawn(root.clone(), 1).unwrap();
            if at % 2 == 0 {
                scope.detach(ticket);
            }
        }
        // All of them run.
        assert!(scope.spawn(root.clone(), 1).is_err());
        // The first one can end unseen, and the second one can still be joined.
        finish_next(&mut scope);
        let last = scope.spawn(root.clone(), 1).unwrap();
        assert_eq!(last.1, MAX_CHILDREN);
        finish_next(&mut scope);
        assert!(scope.spawn(root.clone(), 1).is_err());
    }

    #[test]
    fn a_cancelled_child_stays_until_its_job_was_taken() {
        let root = Path::default();
        for joined in [false, true] {
            let mut scope = Scope::<_, ()>::new(0, root.clone());
            let child = scope.spawn(root.clone(), 5).unwrap();
            scope.stop(child.1);
            if joined {
                assert_eq!(scope.join(&root, child).unwrap(), Some(None));
            } else {
                scope.detach(child);
            }
            scope.spawn(root.clone(), 6).unwrap();
            assert!(scope.stopped(child.1));
            assert_eq!(scope.take_cancelled_jobs(), [(child.1, root.clone(), 5)]);
            scope.spawn(root.clone(), 7).unwrap();
            assert!(scope.children.get(child.1).is_none());
        }
    }

    #[test]
    fn children_that_were_cancelled_before_their_turn_leave_the_queue() {
        let root = Path::default();
        let mut scope = Scope::<_, ()>::new(0, root.clone());
        let first = scope.spawn(root.clone(), 0).unwrap();
        for job in 1..10_000 {
            let child = scope.spawn(root.clone(), job).unwrap();
            scope.cancel(&root, child).unwrap();
            scope.take_cancelled_jobs();
            scope.join(&root, child).unwrap();
            assert!(scope.ready.len() <= 2 * MAX_CHILDREN + 1);
        }
        assert_eq!(scope.next().unwrap().0, first.1);
        assert!(scope.next().is_none());
    }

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
