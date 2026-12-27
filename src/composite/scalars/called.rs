//! Compile helpers once and call them, in programs that would be too large
//! with every call expanded (bn-26i5m). `parser::called` chooses the helpers.
use super::{FoldBudget, Kind, Plan, Refused, ScalarOp, Step, recursion::Function, sized};
use crate::{
    Graph,
    modules::{HostOp, variants::LinkedTypes},
    parser::{self, Called, EntryBody},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Which body of a helper to compile.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Version {
    Declared,
    /// With I64 for each Int in the signature.
    Sized,
}

/// The functions that a body calls, each with the lines of its first call.
pub(super) type FirstCalls = BTreeMap<(String, Version), Vec<usize>>;

/// Let calls with an I64 use the version for it. The results have their final
/// types.
pub(super) fn choose(
    steps: &mut [Step],
    slots: &[Kind],
    called: &Called,
    first: BTreeMap<String, Vec<usize>>,
) -> FirstCalls {
    let mut used = BTreeSet::new();
    for (step, result) in steps.iter_mut().zip(&slots[1..]) {
        if let ScalarOp::Recurse(callee, _) = &mut step.op
            && let Some(name) = callee.either.take()
        {
            let version = if result.plain() == *result {
                Version::Declared
            } else {
                *callee = called.sized[&name].callee();
                Version::Sized
            };
            used.insert((name, version));
        }
    }
    let mut calls = FirstCalls::new();
    for (name, lines) in first {
        let versions = [Version::Declared, Version::Sized].map(|version| (name.clone(), version));
        let mut found: Vec<_> = versions
            .into_iter()
            .filter(|key| used.contains(key))
            .collect();
        if found.is_empty() {
            found.push((name, Version::Declared));
        }
        calls.extend(found.into_iter().map(|key| (key, lines.clone())));
    }
    calls
}

impl Plan {
    pub(super) fn parse_mode(
        source: &str,
        hosts: Option<&BTreeMap<String, HostOp>>,
        budget: FoldBudget,
        linked: &LinkedTypes,
        entry: EntryBody,
    ) -> Result<(Graph, Self), Refused> {
        let mentions_sized = Self::mentions_sized(source, linked);
        let mut names = BTreeSet::new();
        if linked.bodies.is_some() {
            // Their own check has read the bodies of these helpers.
            let helpers = linked.helpers.iter();
            let concrete = helpers.filter(|(_, helper)| helper.is_concrete());
            names.extend(concrete.map(|(name, _)| name.clone()));
        }
        loop {
            // Each attempt compiles its functions anew, since they call
            // each other.
            let mut called = Called {
                mentions_sized,
                ..Default::default()
            };
            for name in &names {
                let helper = &linked.helpers[name];
                let function =
                    |result| Arc::new(Function::once(helper.name(), result, helper.offsets()));
                let result = helper.result.text.clone();
                if mentions_sized && helper.either {
                    let sized = function(sized::with_i64(&result));
                    called.sized.insert(String::clone(name), sized);
                }
                called.functions.insert(name.clone(), function(result));
            }
            match Self::parse_called(source, hosts, budget, linked, entry, &called) {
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
        if linked.bodies.is_some() {
            return Ok((graph, plan));
        }
        let mut waiting: Vec<_> = first.into_iter().collect();
        let mut done = BTreeSet::new();
        while let Some((key, lines)) = waiting.pop() {
            if !done.insert(key.clone()) {
                continue;
            }
            let program = EntryBody::Program;
            let (body_graph, mut body, first) =
                Self::parse_once(source, hosts, budget, linked, program, called, Some(&key))
                    .map_err(|refused| within_calls(refused, &lines))?;
            graph.expanded.extend(body_graph.expanded);
            let lints = std::mem::take(&mut body.lints);
            plan.lints.extend(lints);
            waiting.extend(first.into_iter().map(|(key, inner)| {
                let lines = inner.into_iter().chain(lines.iter().copied());
                (key, lines.collect())
            }));
            let (name, version) = key;
            graph.expanded.insert(name.clone());
            // The outermost plan owns every function that it reaches.
            body.recursive.clear();
            let function = match version {
                Version::Sized => &called.sized[&name],
                Version::Declared => &called.functions[&name],
            };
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
