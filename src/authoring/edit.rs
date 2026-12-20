use super::RevisionView;
use crate::{
    ExecutionFailure, Op, Value,
    observe::{Location, Progress},
    source::{Kind, scan},
};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::ops::Range;

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Operand {
    Take(usize),
    Direction(Direction),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Asc,
    Desc,
}

pub struct Edit {
    pub range: Range<usize>,
    pub replacement: String,
    pub text: String,
    pub report: Json,
}

/// Resolve a view operation back to one authored parameter. Only the
/// parameter token is writable, so no formatting or trivia is regenerated.
pub fn prepare_edit(
    source: &str,
    snapshot: &str,
    operation: usize,
    operand: Operand,
    inputs: &[Vec<i64>],
    selection: &str,
) -> Result<Edit, String> {
    if super::snapshot_id(source) != snapshot {
        return Err("stale view snapshot; reopen the view".into());
    }
    let before = RevisionView::parse(source)?;
    let sources = before.dictionary.sources.as_ref().unwrap();
    let index = operation
        .checked_sub(1)
        .ok_or("input is not an operation")?;
    let graph = &before.graph;
    if graph.nodes.len() > 512 || inputs.len() > 8 || inputs.iter().any(|xs| xs.len() > 64) {
        return Err(
            "view review is limited to 512 nodes and eight inputs of at most 64 integers".into(),
        );
    }
    let node = graph.nodes.get(index).ok_or("unknown view operation")?;
    let origin = before.dictionary.operations[index]
        .origin
        .ok_or("operation has no authored origin")?;
    let site = &sources.sites[origin];
    let (line, bytes) = match &site.location {
        Location::Token { line, bytes } | Location::Expression { line, bytes } => (*line, bytes),
        Location::Line { .. } => return Err("operation has no exact authored origin".into()),
    };
    if before
        .dictionary
        .operations
        .iter()
        .filter(|op| op.origin == Some(origin))
        .count()
        != 1
    {
        return Err("ambiguous origin: several operations expand from the same source span".into());
    }
    if let Some(module) = &before.module {
        let def = module.project.definition(&module.target).unwrap();
        let in_entry = def.body.iter().any(|part| {
            let start = sources.snapshots[0].line_starts[line];
            part.line == line && start + part.start <= bytes.start && bytes.end <= start + part.end
        });
        if !in_entry
            || module
                .project
                .public_definitions()
                .into_iter()
                .any(|target| {
                    target != module.target
                        && module.project.reachable(&target).contains(&module.target)
                })
        {
            return Err(
                "editing this origin may affect another definition; edit its source directly"
                    .into(),
            );
        }
    }

    let authored = &source[bytes.clone()];
    let tokens = scan(authored).tokens;
    let token_text = |i: usize| &authored[tokens[i].span.clone()];
    let (parameter, replacement, expected) = match (&node.op, operand, tokens.len()) {
        (Op::Take(_), Operand::Take(n), 2)
            if matches!(token_text(0), "take" | "↑") && tokens[1].kind == Kind::Number =>
        {
            (1, n.to_string(), Op::Take(n))
        }
        (Op::KeysByCount { .. }, Operand::Direction(direction), 4)
            if token_text(0) == "keysByCount" && matches!(token_text(2), "asc" | "desc") =>
        {
            let descending = matches!(direction, Direction::Desc);
            (
                2,
                if descending { "desc" } else { "asc" }.into(),
                Op::KeysByCount { descending },
            )
        }
        (Op::KeysByCount { .. }, Operand::Direction(direction), 1)
            if matches!(authored, "⍏" | "⍖") =>
        {
            let descending = matches!(direction, Direction::Desc);
            (
                0,
                if descending { "⍖" } else { "⍏" }.into(),
                Op::KeysByCount { descending },
            )
        }
        _ => return Err("expected an authored take count or keysByCount direction".into()),
    };
    if expected == node.op {
        return Err("operation parameter is unchanged".into());
    }
    let token = &tokens[parameter].span;
    let range = bytes.start + token.start..bytes.start + token.end;
    let mut text = source.to_owned();
    text.replace_range(range.clone(), &replacement);

    let after = RevisionView::parse(&text)?;
    check_structure(&before, &after, index, &expected)?;
    let comparisons = if before.holes.is_empty() {
        compare_runs(&before, &after, inputs)
    } else {
        compare_completions(&before, &after, inputs, selection)?
    };
    let report = json!({
        "operation":operation,
        "patch":{"bytes":range,"before":&source[range.clone()],"after":replacement},
        "sharing":{"preserved":true,"uses":graph.use_counts(),
            "callExpansions":before.dictionary.calls.iter().map(|call|call.expansion).collect::<Vec<_>>()},
        "outputs":graph.outputs,
        "comparison":comparisons,
    });
    Ok(Edit {
        range,
        replacement,
        text,
        report,
    })
}

fn check_structure(
    before: &RevisionView,
    after: &RevisionView,
    changed: usize,
    expected: &Op,
) -> Result<(), String> {
    let a = &before.graph;
    let b = &after.graph;
    let expansions = |view: &RevisionView| {
        view.dictionary
            .calls
            .iter()
            .map(|call| (call.parent, call.expansion))
            .collect::<Vec<_>>()
    };
    if a.contracts != b.contracts
        || a.helper_contracts != b.helper_contracts
        || a.names != b.names
        || a.outputs != b.outputs
        || !a
            .result_layout()
            .matches(&b.result_layout(), &mut |a, b| a == b)
        || before.holes != after.holes
        || expansions(before) != expansions(after)
        || a.nodes.len() != b.nodes.len()
        || a.nodes.iter().zip(&b.nodes).enumerate().any(|(i, (a, b))| {
            a.ty != b.ty
                || a.source != b.source
                || &b.op != if i == changed { expected } else { &a.op }
        })
    {
        return Err("edit changes contracts, bindings, output layout, or graph sharing; edit the source directly".into());
    }
    Ok(())
}

struct FirstFailure {
    // The verified unchanged graph layout makes this a comparable site even
    // when an edit shifts the source column or changes the displayed message.
    work: usize,
    failure: Box<ExecutionFailure>,
}

impl FirstFailure {
    fn same_as(&self, other: &Self) -> bool {
        self.work == other.work
            && self.failure.class == other.failure.class
            && self.failure.operation == other.failure.operation
            && self.failure.counts == other.failure.counts
    }

    fn report(&self) -> Json {
        json!({"work":self.work,"failure":self.failure})
    }
}

fn run(view: &RevisionView, input: &[i64]) -> Result<Value, FirstFailure> {
    let graph = &view.graph;
    let mut first = 0;
    graph
        .execute_recording(input.to_vec(), false, |work, progress| {
            if matches!(progress, Progress::Finished(Some(_))) {
                first = work;
            }
        })
        .map(|values| graph.result_layout().value(&values))
        .map_err(|failure| {
            let failure = match &view.module {
                Some(module) => module.linked.execution_failure(failure),
                None => failure,
            };
            FirstFailure {
                work: first,
                failure: Box::new(failure),
            }
        })
}

fn compare_runs(before: &RevisionView, after: &RevisionView, inputs: &[Vec<i64>]) -> Json {
    let mut result_change = None;
    let mut failure_change = None;
    let mut joint_successes = 0;
    let mut tested = 0;
    let examples = [vec![2, 3, 5, 7], vec![5, 5, 2, 3, 3, 3, 1, 7]];
    let comparison_inputs = inputs
        .iter()
        .chain(&examples)
        .cloned()
        .chain(crate::check::failure_inputs());
    for input in comparison_inputs {
        // The entry contract has already been checked for exact preservation.
        if before.graph.admit(&input).is_err() {
            continue;
        }
        tested += 1;
        let before = run(before, &input);
        let after = run(after, &input);
        if let (Ok(a), Ok(b)) = (&before, &after) {
            joint_successes += 1;
            if a != b && result_change.is_none() {
                result_change = Some(json!({"input":input,"before":a,"after":b}));
            }
        }
        if failure_change.is_none() {
            let a = before.as_ref().err();
            let b = after.as_ref().err();
            let differs = match (a, b) {
                (Some(a), Some(b)) => !a.same_as(b),
                (None, None) => false,
                _ => true,
            };
            if differs {
                failure_change = Some(json!({
                    "input":input,"before":a.map(FirstFailure::report),"after":b.map(FirstFailure::report),
                    "beforeResult":before.ok(),"afterResult":after.ok()
                }));
            }
        }
    }
    json!({
        "scope":"bounded_reference_runs",
        "tested":tested,"jointSuccesses":joint_successes,
        "resultChange":result_change,"firstFailureChange":failure_change
    })
}

fn compare_completions(
    before: &RevisionView,
    after: &RevisionView,
    inputs: &[Vec<i64>],
    selection: &str,
) -> Result<Json, String> {
    let report = |view: &RevisionView, input: &[i64]| {
        let module = view.module.as_ref().unwrap();
        module.project.analyze_completions(
            module.target.definition.as_deref().unwrap(),
            selection,
            input,
        )
    };
    let default = [vec![2, 3, 5, 7]];
    let inputs = if inputs.is_empty() && before.graph.admit(&default[0]).is_ok() {
        &default
    } else {
        inputs
    };
    let mut samples = Vec::new();
    for input in inputs {
        before.graph.admit(input)?;
        samples.push(
            json!({"input":input,"before":report(before,input)?,"after":report(after,input)?}),
        );
    }
    Ok(json!({
        "scope":"hypothetical_completions","selection":selection,"samples":samples,
        "runtimeComparison":"unavailable: reachable holes"
    }))
}
