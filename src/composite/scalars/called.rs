//! Compile helpers once and call them, in programs that would be too large
//! with every call expanded (bn-26i5m). `parser::called` chooses the helpers.
use super::{FoldBudget, Plan, Refused, recursion::Function};
use crate::{
    Graph,
    modules::{HostOp, variants::LinkedTypes},
    parser::{self, Called, EntryBody},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

impl Plan {
    pub(super) fn parse_mode(
        source: &str,
        hosts: Option<&BTreeMap<String, HostOp>>,
        budget: FoldBudget,
        linked: &LinkedTypes,
        entry: EntryBody,
    ) -> Result<(Graph, Self), Refused> {
        let mut names = BTreeSet::new();
        loop {
            // Each attempt compiles its functions anew, since they call
            // each other.
            let called = names.iter().map(|name: &String| {
                let helper = &linked.helpers[name];
                let function = Function::once(helper.name(), helper.result.text.clone());
                (name.clone(), Arc::new(function))
            });
            match Self::parse_called(source, hosts, budget, linked, entry, &called.collect()) {
                Err(refused) if !refused.call.is_empty() => names.extend(refused.call),
                done => return done,
            }
        }
    }

    fn parse_called(
        source: &str,
        hosts: Option<&BTreeMap<String, HostOp>>,
        budget: FoldBudget,
        linked: &LinkedTypes,
        entry: EntryBody,
        called: &Called,
    ) -> Result<(Graph, Self), Refused> {
        let (mut graph, mut plan, first) =
            Self::parse_once(source, hosts, budget, linked, entry, called, None)?;
        let mut waiting: Vec<_> = first.into_iter().collect();
        let mut done = BTreeSet::new();
        while let Some((name, lines)) = waiting.pop() {
            if !done.insert(name.clone()) {
                continue;
            }
            let program = EntryBody::Program;
            let (body_graph, mut body, first) =
                Self::parse_once(source, hosts, budget, linked, program, called, Some(&name))
                    .map_err(|refused| within_calls(refused, &lines))?;
            graph.expanded.extend(body_graph.expanded);
            let lints = std::mem::take(&mut body.lints);
            plan.lints.extend(lints);
            waiting.extend(first.into_iter().map(|(name, inner)| {
                let lines = inner.into_iter().chain(lines.iter().copied());
                (name, lines.collect())
            }));
            graph.expanded.insert(name.clone());
            // The outermost plan owns every function that it reaches.
            body.recursive.clear();
            let function = &called[&name];
            function.set(None, body);
            plan.recursive.push(function.clone());
        }
        Ok((graph, plan))
    }
}

/// Name the calls around a body, as an error in an expanded copy does.
fn within_calls(mut refused: Refused, lines: &[usize]) -> Refused {
    let named = refused
        .message
        .rsplit_once("called from line ")
        .map(|(_, line)| line)
        .or_else(|| {
            let rest = refused.message.strip_prefix("line ")?;
            Some(rest.split_once(':')?.0)
        })
        .and_then(|line| line.trim().parse().ok());
    if let Some(line) = named {
        let note = parser::call_note(lines, line);
        refused.message += &note;
    }
    refused
}
