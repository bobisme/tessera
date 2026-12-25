//! Source-linked presentations and reviewed edits of the integer graph.
use crate::{
    Graph, Op,
    inference::LengthStatus,
    modules::{self, Project, Target},
    observe::{Dictionary, Operation},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod edit;
pub use edit::{Direction, Edit, Operand, prepare_edit};

/// The ID issued by a view for these exact source bytes.
pub fn snapshot_id(source: &str) -> String {
    crate::observe::Snapshot::exact_id(source)
}

struct RevisionView {
    graph: Graph,
    dictionary: Dictionary,
    module: Option<ModuleEntry>,
    holes: BTreeMap<usize, Target>,
}

struct ModuleEntry {
    project: Project,
    target: Target,
    linked: modules::Linked,
}

impl RevisionView {
    fn parse(source: &str) -> Result<Self, String> {
        if !modules::has_interface(source) {
            let graph = crate::parse_graph(source, None, Some(Default::default()))?;
            let dictionary = Dictionary::for_revision(&graph, source)?;
            return Ok(Self {
                graph,
                dictionary,
                module: None,
                holes: BTreeMap::new(),
            });
        }
        let project = Project::from_stdin(source.into())?;
        let entry = &project.workspace.entry;
        let defs = &project.files[entry].module.definitions;
        let def = defs
            .iter()
            .find(|def| def.name.text == "main")
            .or_else(|| defs.iter().rfind(|def| def.type_alias.is_none()))
            .filter(|def| !def.is_hole())
            .ok_or("view requires an implemented entry")?;
        let target = Target {
            module: entry.clone(),
            definition: Some(def.name.text.clone()),
        };
        let reachable = project.reachable(&target);
        if reachable.iter().any(|target| {
            project.definition(target).is_some_and(|def| {
                def.effects
                    .as_ref()
                    .is_some_and(|effects| !effects.is_empty())
            })
        }) {
            return Err("view requires a pure integer graph".into());
        }
        let linked = if reachable.iter().any(|target| {
            project
                .definition(target)
                .is_some_and(modules::Definition::is_hole)
        }) {
            project.completion_holes(&reachable)?;
            project.lower(target.clone(), reachable, false, true)?
        } else {
            project.link_entry(None, false)?
        };
        let graph = crate::parse_graph(&linked.source, None, Some(Default::default()))
            .map_err(String::from)
            .and_then(|graph| linked.state_numbers(graph))
            .map_err(|error| linked.diagnostic(error))?;
        let dictionary = Dictionary::for_linked_revision(&graph, source, entry, &linked)?;
        let holes = graph
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                Some((index + 1, linked.completion_sites.get(&node.line)?.clone()))
            })
            .collect();
        Ok(Self {
            graph,
            dictionary,
            module: Some(ModuleEntry {
                project,
                target,
                linked,
            }),
            holes,
        })
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Graph,
    Pipeline,
    Glyph,
}

#[derive(Serialize)]
struct Row {
    text: String,
    origin: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<usize>,
}

fn slot_origin(operations: &[Operation], slot: usize) -> Option<usize> {
    operations.get(slot.checked_sub(1)?)?.origin
}

fn slot_list(slots: &[usize], separator: &str) -> String {
    slots
        .iter()
        .map(|slot| format!("%{slot}"))
        .collect::<Vec<_>>()
        .join(separator)
}

fn glyph(op: &Op) -> Option<String> {
    let glyphs = op.primitive()?.glyphs;
    Some(match op {
        Op::Frequencies | Op::Product => glyphs.first()?.to_string(),
        Op::KeysByCount { descending } => glyphs.get(usize::from(*descending))?.to_string(),
        Op::Take(k) => format!("{}{k}", glyphs.first()?),
        _ => return None,
    })
}

fn graph_expression(node: &crate::Node, operation: &Operation) -> String {
    use std::fmt::Write;

    let mut arguments = String::new();
    match node.op {
        Op::KeysByCount { descending } => {
            arguments.push_str(if descending { "desc, " } else { "asc, " })
        }
        Op::Take(k) => write!(arguments, "{k}, ").unwrap(),
        Op::SelectRank(_) | Op::Indexed(_) | Op::ToF64 => return node.pipeline(),
        _ => {}
    }
    arguments.push_str(&slot_list(&operation.inputs, ", "));
    let name = node
        .op
        .primitive()
        .map_or(operation.kind.as_str(), |p| p.name);
    format!("{name}({arguments})")
}

/// When each stage preserves the relevant cardinality, give the path from a
/// ranked vector back to the distinct keys of the entry input.
fn distinct_path(graph: &Graph, mut slot: usize) -> Option<Vec<usize>> {
    enum Stage {
        Keys,
        Counts,
        Input,
    }
    let mut path = Vec::new();
    let mut expected = Stage::Keys;
    while let Some(node) = slot.checked_sub(1).and_then(|i| graph.nodes.get(i)) {
        path.push(slot);
        match (&node.op, &expected) {
            (Op::Sort | Op::Reverse, _) => {}
            (Op::KeysByCount { .. }, Stage::Keys) => expected = Stage::Counts,
            (Op::Frequencies, Stage::Counts) => expected = Stage::Input,
            _ => return None,
        }
        slot = node.source;
    }
    if !matches!(expected, Stage::Input) {
        return None;
    }
    path.push(0);
    Some(path)
}

/// Compile the exact source snapshot with origins enabled, with no files,
/// program inputs, runtime evaluation or proof worker involved.
pub fn render(source: &str, view: View) -> Result<Value, String> {
    let revision = RevisionView::parse(source)?;
    let graph = &revision.graph;
    let dictionary = &revision.dictionary;
    let uses = graph.use_counts();
    let mut bindings = vec![Vec::new(); uses.len()];
    if !graph
        .observation_origins
        .as_ref()
        .is_some_and(|o| o.synthetic)
    {
        for (name, _, slot) in &graph.names {
            if !bindings[*slot].contains(&name) {
                bindings[*slot].push(name);
            }
        }
    }
    let slot_label = |slot: usize| {
        let ty = graph.ty(slot).label();
        let names = bindings[slot]
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>();
        let aliases = if names.is_empty() {
            String::new()
        } else {
            format!(" [{}]", names.join(", "))
        };
        let sharing = if uses[slot] > 1 {
            format!(" ({} uses)", uses[slot])
        } else {
            String::new()
        };
        format!("%{slot} : {ty}{aliases}{sharing}")
    };
    let mut rows = vec![Row {
        text: format!("{} = input", slot_label(0)),
        origin: None,
        operation: None,
    }];
    for (operation, node) in dictionary.operations.iter().zip(&graph.nodes) {
        let expression = if let Some(hole) = revision.holes.get(&operation.output) {
            format!(
                "{}(%{}) ← ?",
                hole.definition.as_deref().unwrap_or_default(),
                node.source
            )
        } else {
            match view {
                View::Graph => graph_expression(node, operation),
                View::Glyph => glyph(&node.op).map_or_else(
                    || node.pipeline(),
                    |glyph| format!("{glyph} %{}", node.source),
                ),
                View::Pipeline => node.pipeline(),
            }
        };
        rows.push(Row {
            text: format!("{} = {expression}", slot_label(operation.output)),
            origin: operation.origin,
            operation: Some(operation.id),
        });
    }
    for (name, slot) in &graph.outputs {
        rows.push(Row {
            text: format!("output {name}: %{slot}"),
            origin: slot_origin(&dictionary.operations, *slot),
            operation: None,
        });
    }
    for call in &dictionary.calls {
        rows.push(Row {
            text: if call.id == call.expansion {
                format!("Call {}: expansion {}", call.id, call.expansion)
            } else {
                format!("Call {}: shares expansion {}", call.id, call.expansion)
            },
            origin: call.origin,
            operation: None,
        });
    }
    let clauses = graph
        .contracts
        .iter()
        .chain(graph.helper_contracts.iter().map(|(_, clause)| clause));
    for (contract, clause) in dictionary.contracts.iter().zip(clauses) {
        rows.push(Row {
            text: format!("Contract: {}", clause.text),
            origin: contract.origin,
            operation: None,
        });
    }
    let (analysis, lengths) = if revision.holes.is_empty() {
        render_checks(graph, &dictionary.operations, &mut rows)
    } else {
        rows.push(Row {
            text: "Checked requirements are unavailable while the entry depends on holes.".into(),
            origin: None,
            operation: None,
        });
        (Value::Null, Vec::new())
    };
    Ok(json!({
        "version": 1,
        "view": view,
        "snapshot": dictionary.sources.as_ref().unwrap().snapshots[0].exact_bytes,
        "signature": graph.signature().trim(),
        "dictionary": dictionary,
        "bindings": bindings,
        "uses": uses,
        "outputs": graph.outputs,
        "holes": revision.holes,
        "take_requirements": lengths,
        "analysis": analysis,
        "rows": rows
    }))
}

fn render_checks(
    graph: &Graph,
    operations: &[Operation],
    rows: &mut Vec<Row>,
) -> (Value, Vec<Value>) {
    let (analysis, checks) = graph.view_analysis();
    let mut lengths = Vec::new();
    for take in checks.takes {
        let path = distinct_path(graph, take.input);
        let distinct = path.as_ref().map_or_else(String::new, |path| {
            format!(
                "; requires at least {} distinct input keys via {}",
                take.minimum,
                slot_list(path, " ← ")
            )
        });
        let status = match take.status {
            LengthStatus::RuntimeCheck => "runtime check",
            LengthStatus::EstablishedOnReach => "established on reaching this step",
            LengthStatus::Impossible => "impossible",
        };
        rows.push(Row {
            text: format!(
                "%{}: length(%{}) ≥ {}{distinct} ({status})",
                take.slot, take.input, take.minimum
            ),
            origin: slot_origin(operations, take.slot),
            operation: None,
        });
        lengths.push(json!({"check":take,"distinct_input_path":path}));
    }
    for (i, guard) in analysis.guards.iter().enumerate() {
        rows.push(Row {
            text: format!("Condition: {guard}"),
            origin: checks
                .guard_slots
                .get(i)
                .copied()
                .flatten()
                .and_then(|slot| slot_origin(operations, slot)),
            operation: None,
        });
    }
    if analysis.unresolved > 0 {
        rows.push(Row {
            text: format!(
                "Output promises not established by static inference: {}",
                analysis.unresolved
            ),
            origin: None,
            operation: None,
        });
    }
    (
        json!({
                "safety": format!("{:?}", analysis.safety),
                "contracts": analysis.contracts,
                "guards": analysis.guards,
                "guarantees": analysis.guarantees,
                "unresolved": analysis.unresolved
        }),
        lengths,
    )
}
