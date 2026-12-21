use super::Project;
use crate::SourceSpan;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefinementStatus {
    Proved,
    RuntimeChecked,
    Unresolved,
}

#[derive(Debug, Serialize)]
pub struct RefinementObligation {
    pub predicate: String,
    pub status: RefinementStatus,
    pub operation: &'static str,
    pub reason: &'static str,
    pub site: Option<SourceSpan>,
    pub call: Option<SourceSpan>,
    pub guards: Vec<SourceSpan>,
}

/// Link and type-check a scalar entry, then inspect its refinement obligations
/// without reading input or executing effects.
pub fn inspect_refinements(
    path: &Path,
    only: Option<&str>,
) -> Result<Vec<RefinementObligation>, String> {
    let project = Project::load(path)?;
    let package_path = path.is_dir() || path.ends_with("tessera.toml");
    let linked = project.link_entry(only, package_path)?;
    Ok(linked.scalar_plan()?.refinement_obligations())
}
