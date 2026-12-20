use super::{Project, Workspace, parse};
use std::{fs, io::Write, path::Path};

/// Re-resolve a self-contained vector candidate in the author's scope before
/// publishing. The original graph is the evidence boundary.
pub fn write_candidate(
    path: &Path,
    snapshot: &str,
    only: Option<&str>,
    candidate: &crate::Synthesis,
) -> Result<(), String> {
    let (entry, edited) = fill_candidate(path, snapshot, only, candidate)?;
    let io = |e: std::io::Error| format!("{}: {e}", entry.display());
    let mut temp =
        tempfile::NamedTempFile::new_in(entry.parent().ok_or("missing source directory")?)
            .map_err(io)?;
    temp.write_all(edited.as_bytes()).map_err(io)?;
    temp.as_file()
        .set_permissions(fs::metadata(&entry).map_err(io)?.permissions())
        .map_err(io)?;
    temp.as_file().sync_all().map_err(io)?;
    if fs::read_to_string(&entry).map_err(io)? != snapshot
        || path.canonicalize().map_err(io)? != entry
    {
        return Err("source changed during synthesis; no edit applied".into());
    }
    temp.persist(&entry).map_err(|e| io(e.error))?;
    Ok(())
}

/// The source `write_candidate` would write: `snapshot` with the selected
/// hole replaced by the candidate, checked to resolve to the same graph.
/// Returns the canonical entry path and the edited text; writes nothing.
pub fn fill_candidate(
    path: &Path,
    snapshot: &str,
    only: Option<&str>,
    candidate: &crate::Synthesis,
) -> Result<(std::path::PathBuf, String), String> {
    let workspace = Workspace::discover(path)?;
    let entry = workspace.entry.clone();
    let module = parse(&entry, snapshot)?;
    let selected = module.select_spec(only, true)?;
    let Some([parameter]) = selected.parameters.as_deref() else {
        return Err("--write requires a unary definition".into());
    };
    let (_, body) = candidate
        .source
        .split_once('←')
        .ok_or("candidate has no implementation")?;
    if !candidate.helpers.is_empty() {
        return Err(
            "--write requires a self-contained candidate; review helper imports separately".into(),
        );
    }
    let hole = &selected.body[0];
    let multiline = body.trim().lines().count() > 1;
    let body = if multiline {
        body.trim_end()
    } else {
        body.trim()
    };
    let mut replacement = body.to_owned();
    for token in crate::source::scan(body).tokens.into_iter().rev() {
        if token.kind == crate::source::Kind::Name && &body[token.span.clone()] == "xs" {
            replacement.replace_range(token.span, &parameter.text);
        }
    }
    if multiline {
        let newline = if snapshot.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let indent = " ".repeat(selected.arrow.start + 2);
        let mut block = String::new();
        for (i, line) in replacement.trim_start_matches('\n').lines().enumerate() {
            if i > 0 || hole.line == selected.arrow.line {
                block.push_str(newline);
                block.push_str(&indent);
            }
            block.push_str(line.strip_prefix("  ").unwrap_or(line));
        }
        replacement = block;
    }
    let start = snapshot
        .split_inclusive('\n')
        .take(hole.line)
        .map(str::len)
        .sum::<usize>()
        + hole.start;
    let mut edited = snapshot.to_owned();
    edited.replace_range(start..start + 1, &replacement);
    let project = Project::from_overlays(workspace, [(entry.clone(), edited.clone())].into())?;
    let linked = project.link_entry(Some(&selected.name.text), false)?;
    let graph = crate::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
    graph.preserve(&candidate.graph)?;
    candidate.graph.preserve(&graph)?;
    if graph.outputs != candidate.graph.outputs
        || graph.nodes.len() != candidate.graph.nodes.len()
        || graph
            .nodes
            .iter()
            .zip(&candidate.graph.nodes)
            .any(|(a, b)| a.ty != b.ty || a.op != b.op || a.source != b.source)
    {
        return Err("edited implementation differs from the validated candidate".into());
    }
    Ok((entry, edited))
}
