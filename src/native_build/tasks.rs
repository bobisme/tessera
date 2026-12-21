//! Package selection for effect-free task continuations.
use super::*;
use crate::composite::TaskLauncher;

pub const TASK_LAUNCHER_COMPONENT: &str = "native-task-launcher-v1";
pub const TASK_CONTINUATION_FEATURE: &str = TaskLauncher::FEATURE;

pub fn build_tasks(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    build_entry(linked, options, Mode::Tasks)
}

pub(super) fn select(
    backend: Backend,
    directory: &Path,
    requirement: &mut runtime_package::Requirement,
) -> Result<(), ExecutionFailure> {
    if !requirement
        .identity
        .features
        .contains(TaskLauncher::FEATURE)
    {
        return Err(
            backend.unavailable("the packaged runtime does not advertise task continuations")
        );
    }
    requirement.components = BTreeSet::from([CORE.into(), TASK_LAUNCHER_COMPONENT.into()]);
    runtime_package::verify(directory, requirement)
        .map_err(|error| format!("{} backend runtime: {error}", backend.name()).into())
}
