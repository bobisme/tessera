//! Waiting for sockets. A wait for a socket is a sleep that ends early when
//! the socket is ready. The operation is then attempted again.
use super::super::{Evaluation, Exit, Plan, Scalar, Step};
use crate::modules::{NetworkOp, ProviderError, SocketWait, block_on_socket};
use crate::observe::coverage::ScalarEvent;

impl Evaluation<'_, '_, '_> {
    /// The current task will not attempt the operation again that it was
    /// waiting in, if any.
    pub(super) fn abandon_network_call(&mut self) {
        if let Some(provider) = self.provider.as_deref_mut() {
            provider.abandon_network_call(&self.tasks.actor.path);
        }
    }
}

impl Plan {
    /// Call a network operation, or go on with one that the task was waiting
    /// in. If the task is cancelled here, that ends the operation before
    /// anything is released. `resume_region` does the same for a parked task.
    pub(in crate::composite::scalars) fn network_operation<const RECORD: bool>(
        &self,
        op: NetworkOp,
        args: [Option<usize>; 2],
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Result<Scalar, ProviderError>, Exit> {
        let result = self.finish_network::<RECORD>(op, args, step, run, record);
        if !matches!(result, Ok(Ok(_)) | Err(Exit::Waiting(_))) {
            run.abandon_network_call();
        }
        result
    }

    /// Attempt an operation until it has a result. A child parks when it has
    /// to wait, and a scope owner runs its children meanwhile. Where neither
    /// is possible, the wait blocks the program.
    fn finish_network<const RECORD: bool>(
        &self,
        op: NetworkOp,
        args: [Option<usize>; 2],
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Result<Scalar, ProviderError>, Exit> {
        let here = |i: usize| std::ptr::eq(step, &self.steps[i]);
        let parks = run.task_checkpoint.is_some_and(here);
        let mut again = parks && run.tasks.actor.retried;
        loop {
            if op.receives() {
                run.tasks.begin_wait(run.provider.as_deref_mut(), false)?;
            }
            let [second, third] = args.map(|id| &run.values[id.unwrap_or(0)]);
            let owner = run.tasks.socket_owner();
            let deadline = run.tasks.network_deadline();
            let provider = run.provider.as_deref_mut();
            let provider = provider.expect("explicit network binding");
            let attempt = op.apply(
                [&run.values[step.src], second, third],
                provider,
                owner,
                deadline,
                again,
            );
            let wait = match attempt {
                Ok(Err(wait)) => wait,
                Ok(Ok(value)) => return Ok(Ok(value)),
                Err(error) => return Ok(Err(error)),
            };
            let shared = provider.waits_for_sockets();
            if op.receives() {
                run.tasks.notice_stop(run.provider.as_deref_mut())?;
            }
            let blocked = match run.tasks.actor.owned_scope {
                Some(scope) if shared => {
                    self.drive_until_ready::<RECORD>(scope, wait, op, run, record)?
                }
                None if shared && parks => {
                    let provider = run.provider.as_deref_mut().unwrap();
                    match provider.schedule_socket(wait) {
                        Ok(timer) => {
                            run.tasks.actor.goes_on = !op.receives();
                            return Err(Exit::Waiting(timer));
                        }
                        Err(error) => Err(error),
                    }
                }
                _ => {
                    if op.receives() {
                        run.tasks.begin_wait(run.provider.as_deref_mut(), false)?;
                    }
                    let deadline = run.tasks.network_deadline().map(|deadline| deadline.host);
                    let waited = block_on_socket(wait, deadline);
                    if op.receives() {
                        let ready = waited.is_ok();
                        run.tasks.end_wait(run.provider.as_deref_mut(), ready)?;
                    }
                    waited.map_err(ProviderError::from)
                }
            };
            if let Err(error) = blocked {
                return Ok(Err(error));
            }
            again = true;
        }
    }

    /// Run the children of `scope` until the socket is ready, or the operation
    /// gives up.
    fn drive_until_ready<const RECORD: bool>(
        &self,
        scope: u64,
        wait: SocketWait,
        op: NetworkOp,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Result<(), ProviderError>, Exit> {
        let timer = match run.provider.as_deref_mut().unwrap().schedule_socket(wait) {
            Ok(timer) => timer,
            Err(error) => return Ok(Err(error)),
        };
        // The first request to stop does not end a write that has begun.
        let goes_on = run.tasks.actor.goes_on;
        run.tasks.actor.goes_on |= !op.receives();
        run.tasks.at_sockets.push(scope);
        let waited = self.drive_until::<RECORD>(scope, timer, false, run, record);
        run.tasks.at_sockets.pop();
        run.tasks.actor.goes_on = goes_on;
        waited.map(|_| Ok(()))
    }
}
