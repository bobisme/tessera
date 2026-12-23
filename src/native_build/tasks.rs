//! Package selection for effect-free task entries. An entry that opens a scope
//! uses the ordered provider; a group over a Seq Int uses the task launcher.
use super::*;
use crate::composite::TaskLauncher;

pub const TASK_LAUNCHER_COMPONENT: &str = "native-task-launcher-v1";
pub const TASK_CONTINUATION_FEATURE: &str = TaskLauncher::FEATURE;

pub fn build_tasks(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    let mode = if linked.opens_task_scope()? {
        linked.refuse_effects(
            "--native-tasks builds a program without effects; use --native-effects",
        )?;
        Mode::Provider
    } else {
        Mode::Tasks
    };
    build_entry(linked, options, mode)
}

pub(super) fn select(
    backend: Backend,
    directory: &Path,
    requirement: &mut runtime_package::Requirement,
    linker: LinkerChoice,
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
    if linker == LinkerChoice::Builtin {
        return Ok(());
    }
    runtime_package::verify(directory, requirement)
        .map_err(|error| format!("{} backend runtime: {error}", backend.name()).into())
}
