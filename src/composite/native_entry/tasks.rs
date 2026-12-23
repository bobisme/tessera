//! What a build of a task entry asks about it.
use super::*;

impl Linked {
    pub(crate) fn opens_task_scope(&self) -> Result<bool, ExecutionFailure> {
        let ordered = self.scalar_plan()?;
        Ok(ordered.scalar_plan().opens_task_scope())
    }

    /// Fail at the first provider effect of the entry.
    pub(crate) fn refuse_effects(&self, why: &str) -> Result<(), ExecutionFailure> {
        match self.scalar_plan()?.scalar_plan().first_effect() {
            Some(mut failure) => {
                failure.message = why.into();
                Err(self.execution_failure(failure))
            }
            None => Ok(()),
        }
    }
}
