//! Lints over checked definitions.

use crate::{
    Graph,
    modules::{Definition, Project},
};
use std::{collections::BTreeMap, path::Path};

/// An input condition a public definition needs but does not declare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HiddenPrecondition {
    /// The clause to declare, such as `requires xs nonempty`.
    pub requirement: String,
    /// Declares it: replace from `start` to `end`, each a zero-based line and
    /// byte column, with `text`. Adds a `spec` block when there is none.
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub text: String,
    /// Whether callers still check once the clause is declared; see
    /// [`declarable`]. Some definitions cannot carry contracts yet.
    pub declarable: bool,
}

/// Conditions on its input under which a public definition fails that its
/// `spec` does not state, as `tessera suggest` would add them with
/// `requires`. Callers of a public definition cannot see its body, so an
/// undeclared condition is a failure they cannot anticipate. Private
/// helpers are exempt: their callers share the module.
///
/// `graph` is the definition's checked graph; its declared `requires`
/// clauses are already assumed, so only missing conditions remain.
pub fn hidden_preconditions(
    source: &str,
    def: &Definition,
    graph: &Graph,
) -> Vec<HiddenPrecondition> {
    if !def.public {
        return vec![];
    }
    let Ok(suggestions) = graph.suggest() else {
        return vec![];
    };
    // The graph calls a unary definition's parameter `input`.
    let subject = match def.parameters.as_deref() {
        Some([parameter]) => parameter.text.as_str(),
        _ => "input",
    };
    suggestions
        .requirements
        .iter()
        .map(|clause| {
            let requirement = clause.replacen("requires input", &format!("requires {subject}"), 1);
            declare(source, def, requirement)
        })
        .collect()
}

/// The edit that adds `requirement` to the definition's `spec`.
fn declare(source: &str, def: &Definition, requirement: String) -> HiddenPrecondition {
    let lines: Vec<&str> = source.lines().collect();
    let indent = |line: usize| {
        let text = lines.get(line).copied().unwrap_or("");
        text[..text.len() - text.trim_start().len()].to_owned()
    };
    let at = |line: usize, column: usize, text: String| HiddenPrecondition {
        requirement: requirement.clone(),
        start: (line, column),
        end: (line, column),
        text,
        declarable: true,
    };
    if let Some(first) = def.clauses.first() {
        // Before the first clause, so requirements stay ahead of promises.
        return at(first.line, 0, format!("{}{requirement}\n", indent(first.line)));
    }
    if let Some(spec) = &def.spec {
        let inner = format!("{}  ", indent(spec.line));
        return at(spec.line + 1, 0, format!("{inner}{requirement}\n"));
    }
    let arrow = &def.arrow;
    let before = &lines.get(arrow.line).copied().unwrap_or("")[..arrow.start];
    if before.trim().is_empty() {
        // The `←` starts its own line: the block goes above it.
        let outer = indent(arrow.line);
        return at(
            arrow.line,
            0,
            format!("{outer}spec\n{outer}  {requirement}\n"),
        );
    }
    // `pub f(xs) ← body` becomes a header, a spec block and `← body`.
    let outer = format!("{}  ", indent(def.name.line));
    HiddenPrecondition {
        start: (arrow.line, before.trim_end().len()),
        end: (arrow.line, arrow.start),
        text: format!("\n{outer}spec\n{outer}  {requirement}\n{outer}"),
        requirement,
        declarable: true,
    }
}

/// How to report a hidden precondition: what the definition needs, and
/// either the clause to declare or why it cannot be declared yet.
pub fn message(name: &str, hidden: &HiddenPrecondition) -> String {
    if hidden.declarable {
        format!(
            "public {name} can fail on inputs its spec does not exclude; declare `{}`",
            hidden.requirement
        )
    } else {
        format!(
            "public {name} can fail unless `{}`, which callers cannot see; a spec on this kind of definition would stop its callers from checking, so document it instead",
            hidden.requirement
        )
    }
}

/// [`hidden_preconditions`], each marked with whether it can be declared.
pub fn checked_hidden_preconditions(
    project: &Project,
    file: &Path,
    source: &str,
    def: &Definition,
    graph: &Graph,
) -> Vec<HiddenPrecondition> {
    let mut found = hidden_preconditions(source, def, graph);
    for hidden in &mut found {
        hidden.declarable = declarable(project, file, source, def, hidden);
    }
    found
}

/// Apply the edit, add a caller that passes the same requirement on, and
/// require that both the definition and the caller still link and check. A contract on a helper is only usable
/// when its body is a supported pipeline, so the advice to declare a
/// precondition must not break the definition's callers.
pub fn declarable(
    project: &Project,
    file: &Path,
    source: &str,
    def: &Definition,
    hidden: &HiddenPrecondition,
) -> bool {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let offset = |(line, column): (usize, usize)| starts.get(line).map(|start| start + column);
    let (Some(start), Some(end)) = (offset(hidden.start), offset(hidden.end)) else {
        return false;
    };
    let mut fixed = source.to_owned();
    fixed.replace_range(start..end, &hidden.text);
    let name = &def.name.text;
    let probe = (0..)
        .map(|n| format!("lintProbe{n}"))
        .find(|probe| !source.contains(probe.as_str()))
        .unwrap();
    if !fixed.ends_with('\n') {
        fixed.push('\n');
    }
    // The probe takes the definition's own parameter name, so the clause
    // reads the same in both.
    let Some([parameter]) = def.parameters.as_deref() else {
        return false;
    };
    let subject = &parameter.text;
    fixed.push_str(&format!(
        "\n{probe}({subject})\n  spec\n    {}\n  ← {name} {subject}\n",
        hidden.requirement
    ));
    let mut workspace = project.workspace.clone();
    workspace.entry = file.to_owned();
    let Ok(edited) = Project::from_overlays(workspace, BTreeMap::from([(file.to_owned(), fixed)]))
    else {
        return false;
    };
    let Some(module) = edited.files.get(file) else {
        return false;
    };
    [name.as_str(), probe.as_str()].iter().all(|wanted| {
        module
            .module
            .definitions
            .iter()
            .find(|d| d.name.text == *wanted)
            .and_then(|d| edited.link_definition(file, d).ok())
            .is_some_and(|linked| crate::parse(&linked.source).is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::Project;

    /// Hidden preconditions of every public definition, and the source with
    /// each declared.
    fn lint(source: &str) -> Vec<(String, String)> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.tes");
        std::fs::write(&file, source).unwrap();
        let project = Project::load(&file).unwrap();
        let file = project.workspace.entry.clone();
        let mut out = vec![];
        for def in &project.files[&file].module.definitions {
            let linked = project.link_definition(&file, def).unwrap();
            let graph = crate::parse(&linked.source).unwrap();
            for hidden in checked_hidden_preconditions(&project, &file, source, def, &graph) {
                let starts: Vec<usize> = std::iter::once(0)
                    .chain(source.match_indices('\n').map(|(at, _)| at + 1))
                    .collect();
                let mut fixed = source.to_owned();
                fixed.replace_range(
                    starts[hidden.start.0] + hidden.start.1..starts[hidden.end.0] + hidden.end.1,
                    &hidden.text,
                );
                out.push((format!("{}{}", hidden.requirement, if hidden.declarable { "" } else { " (undeclarable)" }), fixed));
            }
        }
        out
    }

    #[test]
    fn one_line_definitions_gain_a_spec_block() {
        let found = lint("pub mean(xs) ← sum(xs) ÷ length(xs)\n");
        assert_eq!(
            found,
            [(
                // Callers of a contracted arithmetic helper do not check yet.
                "requires xs nonempty (undeclarable)".into(),
                "pub mean(xs)\n  spec\n    requires xs nonempty\n  ← sum(xs) ÷ length(xs)\n".into()
            )]
        );
        // The declared condition satisfies the lint.
        assert_eq!(lint(&found[0].1), []);
    }

    #[test]
    fn edits_use_byte_columns() {
        let found = lint("pub mean(μs: Vec Int n) → F64 ← sum(μs) ÷ length(μs)\n");
        assert_eq!(
            found[0].1,
            "pub mean(μs: Vec Int n) → F64\n  spec\n    requires μs nonempty\n  ← sum(μs) ÷ length(μs)\n"
        );
        assert_eq!(lint(&found[0].1), []);
    }

    #[test]
    fn existing_spec_blocks_gain_a_clause() {
        let source = "pub top(xs)\n  spec\n    ensures length result = 3\n  ← xs → take(3)\n";
        let found = lint(source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "requires xs length ≥ 3");
        assert!(found[0].1.contains("  spec\n    requires xs length ≥ 3\n    ensures"), "{}", found[0].1);
        assert_eq!(lint(&found[0].1), []);
    }

    #[test]
    fn private_and_total_definitions_are_quiet() {
        assert_eq!(lint("mean(xs) ← sum(xs) ÷ length(xs)\n"), []);
        assert_eq!(lint("pub total(xs) ← sum(xs)\n"), []);
    }
}
