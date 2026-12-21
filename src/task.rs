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
