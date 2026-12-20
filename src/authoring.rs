//! Read-only presentations of the standalone integer graph.
use crate::{
    Graph, Op,
    inference::LengthStatus,
    observe::{Dictionary, Operation},
};
use serde::Serialize;
use serde_json::{Value, json};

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
        Op::SelectRank(_) | Op::Indexed(_) => return node.pipeline(),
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
    let graph = crate::parse_graph(source, None, true)?;
    let dictionary = Dictionary::for_revision(&graph, source)?;
    let (analysis, checks) = graph.view_analysis();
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
    }];
    for (operation, node) in dictionary.operations.iter().zip(&graph.nodes) {
        let expression = match view {
            View::Graph => graph_expression(node, operation),
            View::Glyph => glyph(&node.op).map_or_else(
                || node.pipeline(),
                |glyph| format!("{glyph} %{}", node.source),
            ),
            View::Pipeline => node.pipeline(),
        };
        rows.push(Row {
            text: format!("{} = {expression}", slot_label(operation.output)),
            origin: operation.origin,
        });
    }
    for (name, slot) in &graph.outputs {
        rows.push(Row {
            text: format!("output {name}: %{slot}"),
            origin: slot_origin(&dictionary.operations, *slot),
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
        });
    }
    let mut lengths = Vec::new();
    for take in checks.takes {
        let path = distinct_path(&graph, take.input);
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
            origin: slot_origin(&dictionary.operations, take.slot),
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
                .and_then(|slot| slot_origin(&dictionary.operations, slot)),
        });
    }
    if analysis.unresolved > 0 {
        rows.push(Row {
            text: format!(
                "Output promises not established by static inference: {}",
                analysis.unresolved
            ),
            origin: None,
        });
    }
    Ok(json!({
        "version": 1,
        "view": view,
        "signature": graph.signature().trim(),
        "dictionary": dictionary,
        "bindings": bindings,
        "uses": uses,
        "outputs": graph.outputs,
        "take_requirements": lengths,
        "analysis": {
            "safety": format!("{:?}", analysis.safety),
            "contracts": analysis.contracts,
            "guards": analysis.guards,
            "guarantees": analysis.guarantees,
            "unresolved": analysis.unresolved
        },
        "rows": rows
    }))
}
