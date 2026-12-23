//! Entries whose tasks use no provider run on the ordered provider launcher.
use super::*;

pub fn build_tasks(
    linked: &Linked,
    options: &Options<'_>,
) -> Result<(LinkReport, Timings), ExecutionFailure> {
    linked
        .refuse_effects("--native-tasks builds a program without effects; use --native-effects")?;
    if !linked.opens_task_scope()? {
        return Err(ExecutionFailure::unsupported_target(
            "entry",
            "native-ssa",
            "--native-tasks requires an entry that opens a task scope or group",
        ));
    }
    build_entry(linked, options, Mode::Provider)
}
