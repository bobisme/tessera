use super::{
    Report,
    extract::Model,
    reachability::{self, Alphabet, Stop, WitnessStep},
    safety::test,
};
use crate::{SourceSpan, composite::scalars::Scalar, modules::OrderedPlan};
use serde::Serialize;
use std::collections::{BTreeSet, VecDeque};

const MAX_ASSUMPTIONS: usize = u16::BITS as usize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct LivenessQuery<'a> {
    pub fairness: &'a [&'a str],
    pub events: Option<&'a str>,
    pub max_depth: usize,
    pub max_steps: usize,
}

#[derive(Debug, Serialize)]
pub struct LivenessCheck {
    initial_state: Option<String>,
    assumptions: Vec<Assumption>,
    event_alphabet: Vec<String>,
    event_alphabet_site: Option<SourceSpan>,
    exhaustive_alphabet: bool,
    max_depth: usize,
    max_steps: usize,
    attempted_steps: usize,
    pub conclusion: Conclusion,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    TerminalOnAllModeledExecutions,
    TerminalUnderDeclaredFairness,
    RefutedUnderDeclaredFairness,
    Inconclusive,
}

#[derive(Debug, Serialize)]
struct Assumption {
    name: String,
    site: SourceSpan,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Exhaustive,
    Counterexample {
        witness: Witness,
    },
    AssumptionUnmet {
        unmet_assumptions: Vec<String>,
        witness: Witness,
    },
    BoundedUnknown {
        #[serde(flatten)]
        stop: Stop,
    },
}

#[derive(Debug, Serialize)]
struct Witness {
    prefix: Vec<WitnessStep>,
    cycle: Vec<CycleStep>,
}

#[derive(Debug, Serialize)]
struct CycleStep {
    #[serde(flatten)]
    transition: WitnessStep,
    fairness_met: Vec<String>,
}

struct Node {
    state: Scalar,
    terminal: bool,
    depth: usize,
    parent: Option<(usize, usize)>,
    outgoing: Vec<Edge>,
}

#[derive(Clone, Copy)]
struct Edge {
    to: usize,
    event: usize,
    marks: u16,
}

pub(super) fn validate_query(query: LivenessQuery<'_>) -> Result<(), String> {
    reachability::validate_limits(query.max_depth, query.max_steps)?;
    if !(1..=MAX_ASSUMPTIONS).contains(&query.fairness.len()) {
        return Err(format!(
            "machine liveness requires 1 to {MAX_ASSUMPTIONS} fairness declarations"
        ));
    }
    if query.fairness.iter().collect::<BTreeSet<_>>().len() != query.fairness.len() {
        return Err("duplicate machine liveness fairness declaration".into());
    }
    Ok(())
}

pub(super) fn check(
    query: LivenessQuery<'_>,
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    (initial, terminal): (&OrderedPlan<'_>, &OrderedPlan<'_>),
    fairness: Vec<(OrderedPlan<'_>, SourceSpan)>,
    events: Option<(OrderedPlan<'_>, SourceSpan)>,
) -> Result<LivenessCheck, String> {
    reachability::validate_model(model)?;
    let mut alphabet = reachability::alphabet(report, model, events, true)?;
    let mut initial_state = None;
    let mut attempted_steps = 0;
    let result = (|| {
        let source = initial
            .run_machine::<false>(&[], |_| {})
            .map_err(Stop::execution)?;
        initial_state = Some(source.to_string());
        if let Some(failure) = alphabet.failure.take() {
            return Err(Stop::execution(failure));
        }
        explore(
            query,
            &alphabet,
            (model, step, terminal),
            &fairness,
            source,
            &mut attempted_steps,
        )
    })();
    let outcome = match result {
        Err(stop) => Outcome::BoundedUnknown { stop },
        Ok(graph) => {
            let required = u16::MAX >> (MAX_ASSUMPTIONS - fairness.len());
            match nonprogress(&graph, required) {
                None => Outcome::Exhaustive,
                Some((start, cycle)) => {
                    let marks = cycle.iter().fold(0, |marks, edge| marks | edge.marks);
                    let (prefix, steps) =
                        replay(report, model, step, &alphabet, &graph, start, &cycle)?;
                    let witness = Witness {
                        prefix,
                        cycle: steps
                            .into_iter()
                            .zip(cycle)
                            .map(|(transition, edge)| CycleStep {
                                transition,
                                fairness_met: assumptions_with_marks(query.fairness, edge.marks),
                            })
                            .collect(),
                    };
                    if marks == required {
                        Outcome::Counterexample { witness }
                    } else {
                        Outcome::AssumptionUnmet {
                            unmet_assumptions: assumptions_with_marks(
                                query.fairness,
                                required & !marks,
                            ),
                            witness,
                        }
                    }
                }
            }
        }
    };
    Ok(LivenessCheck {
        initial_state,
        assumptions: query
            .fairness
            .iter()
            .zip(fairness)
            .map(|(name, (_, site))| Assumption {
                name: (*name).to_owned(),
                site,
            })
            .collect(),
        event_alphabet: alphabet.values.iter().map(ToString::to_string).collect(),
        event_alphabet_site: alphabet.site,
        exhaustive_alphabet: alphabet.complete,
        max_depth: query.max_depth,
        max_steps: query.max_steps,
        attempted_steps,
        conclusion: match &outcome {
            Outcome::Exhaustive => Conclusion::TerminalOnAllModeledExecutions,
            Outcome::AssumptionUnmet { .. } => Conclusion::TerminalUnderDeclaredFairness,
            Outcome::Counterexample { .. } => Conclusion::RefutedUnderDeclaredFairness,
            Outcome::BoundedUnknown { .. } => Conclusion::Inconclusive,
        },
        outcome,
    })
}

fn assumptions_with_marks(names: &[&str], marks: u16) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .filter(|&(index, _)| marks & (1 << index) != 0)
        .map(|(_, name)| (*name).to_owned())
        .collect()
}

fn explore(
    query: LivenessQuery<'_>,
    alphabet: &Alphabet,
    (model, step, terminal): (&Model<'_>, &OrderedPlan<'_>, &OrderedPlan<'_>),
    fairness: &[(OrderedPlan<'_>, SourceSpan)],
    source: Scalar,
    attempted_steps: &mut usize,
) -> Result<Vec<Node>, Stop> {
    let visit = |state: Scalar, depth, parent| {
        if !reachability::has_structural_equality(&state) {
            return Err(Stop::limit("unsupported_state_equality"));
        }
        let terminal = test(terminal, std::slice::from_ref(&state)).map_err(Stop::execution)?;
        Ok(Node {
            state,
            terminal,
            depth,
            parent,
            outgoing: vec![],
        })
    };
    let mut graph = vec![visit(source, 0, None)?];
    let mut from = 0;
    while from < graph.len() {
        if !graph[from].terminal {
            for (event, input) in alphabet.values.iter().enumerate() {
                if *attempted_steps == query.max_steps {
                    return Err(Stop::limit("step_limit"));
                }
                *attempted_steps += 1;
                let args = [graph[from].state.clone(), input.clone()];
                let decision = step
                    .run_machine::<false>(&args, |_| {})
                    .map_err(Stop::execution)?;
                let next = model.change(&decision).map_or(&args[0], |(state, _)| state);
                let to = match graph.iter().position(|node| node.state == *next) {
                    Some(to) => to,
                    None if graph[from].depth == query.max_depth => {
                        return Err(Stop::limit("depth_limit"));
                    }
                    None => {
                        let to = graph.len();
                        graph.push(visit(
                            next.clone(),
                            graph[from].depth + 1,
                            Some((from, event)),
                        )?);
                        to
                    }
                };
                let mut marks = 0;
                if !graph[to].terminal {
                    for (index, (predicate, _)) in fairness.iter().enumerate() {
                        if test(predicate, &args).map_err(Stop::execution)? {
                            marks |= 1 << index;
                        }
                    }
                }
                graph[from].outgoing.push(Edge { to, event, marks });
            }
        }
        from += 1;
    }
    if !alphabet.complete {
        return Err(Stop::limit("incomplete_event_alphabet"));
    }
    Ok(graph)
}

// Any recurrent part of an infinite nonterminal execution lies in a strongly
// connected component. A component admits a fair execution exactly when it
// has a cycle and its internal edges between them meet every assumption.
fn nonprogress(graph: &[Node], required: u16) -> Option<(usize, Vec<Edge>)> {
    let (groups, members) = components(graph);
    let mut excluded = None;
    for (id, group) in members.iter().enumerate() {
        let mut marked = [None; MAX_ASSUMPTIONS];
        let mut first = None;
        let mut marks = 0;
        for &from in group {
            for &edge in &graph[from].outgoing {
                if groups[edge.to] != id {
                    continue;
                }
                first.get_or_insert((from, edge));
                for (bit, seen) in marked.iter_mut().enumerate() {
                    if edge.marks & (1 << bit) != 0 {
                        seen.get_or_insert((from, edge));
                    }
                }
                marks |= edge.marks;
            }
        }
        let Some((start, edge)) = first else { continue };
        if marks == required {
            let mut cycle = Vec::new();
            let mut end = start;
            let mut covered = 0;
            for (from, edge) in marked.into_iter().flatten() {
                if edge.marks & !covered == 0 {
                    continue;
                }
                connect(graph, &groups, end, from, &mut cycle);
                cycle.push(edge);
                covered |= edge.marks;
                end = edge.to;
            }
            connect(graph, &groups, end, start, &mut cycle);
            return Some((start, cycle));
        }
        excluded.get_or_insert((start, edge));
    }
    let (start, edge) = excluded?;
    let mut cycle = vec![edge];
    connect(graph, &groups, edge.to, start, &mut cycle);
    Some((start, cycle))
}

fn components(graph: &[Node]) -> (Vec<usize>, Vec<Vec<usize>>) {
    // Iterative Kosaraju: discover finish order, then traverse transposed edges.
    let mut reverse = vec![vec![]; graph.len()];
    for (from, node) in graph.iter().enumerate() {
        for edge in &node.outgoing {
            reverse[edge.to].push(from);
        }
    }
    let mut seen = vec![false; graph.len()];
    let mut order = Vec::with_capacity(graph.len());
    for start in 0..graph.len() {
        if std::mem::replace(&mut seen[start], true) {
            continue;
        }
        let mut stack = vec![(start, graph[start].outgoing.iter())];
        while let Some((from, edges)) = stack.last_mut() {
            if let Some(edge) = edges.next() {
                if !std::mem::replace(&mut seen[edge.to], true) {
                    stack.push((edge.to, graph[edge.to].outgoing.iter()));
                }
            } else {
                order.push(*from);
                stack.pop();
            }
        }
    }
    let mut groups = vec![usize::MAX; graph.len()];
    let mut members = Vec::new();
    for start in order.into_iter().rev() {
        if groups[start] != usize::MAX {
            continue;
        }
        let id = members.len();
        groups[start] = id;
        let mut group = vec![];
        let mut stack = vec![start];
        while let Some(to) = stack.pop() {
            group.push(to);
            for &from in &reverse[to] {
                if groups[from] == usize::MAX {
                    groups[from] = id;
                    stack.push(from);
                }
            }
        }
        members.push(group);
    }
    (groups, members)
}

fn connect(graph: &[Node], groups: &[usize], start: usize, end: usize, path: &mut Vec<Edge>) {
    if start == end {
        return;
    }
    let mut parents = vec![None; graph.len()];
    let mut queue = VecDeque::from([start]);
    while parents[end].is_none() {
        let from = queue
            .pop_front()
            .expect("path within a strongly connected component");
        for &edge in &graph[from].outgoing {
            if edge.to != start && groups[edge.to] == groups[start] && parents[edge.to].is_none() {
                parents[edge.to] = Some((from, edge));
                queue.push_back(edge.to);
            }
        }
    }
    let start_at = path.len();
    let mut to = end;
    while let Some((from, edge)) = parents[to] {
        path.push(edge);
        to = from;
    }
    path[start_at..].reverse();
}

fn replay(
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    alphabet: &Alphabet,
    graph: &[Node],
    start: usize,
    cycle: &[Edge],
) -> Result<(Vec<WitnessStep>, Vec<WitnessStep>), String> {
    let mut events = Vec::new();
    let mut to = start;
    while let Some((from, event)) = graph[to].parent {
        events.push(&alphabet.values[event]);
        to = from;
    }
    let (prefix, state) = reachability::replay(
        report,
        model,
        step,
        &graph[0].state,
        events.into_iter().rev(),
    )?;
    let (cycle, last) = reachability::replay(
        report,
        model,
        step,
        &state,
        cycle.iter().map(|edge| &alphabet.values[edge.event]),
    )?;
    if state != graph[start].state || last != state {
        return Err("machine liveness witness replay did not close the cycle".into());
    }
    Ok((prefix, cycle))
}
