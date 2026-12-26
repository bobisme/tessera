//! Functions that call themselves (bn-592ew).
//!
//! The interpreter has one checked plan for each. Such a plan becomes a module
//! of its own, with the depth as one more argument of its entry, and that module
//! joins the program before the steps of the caller are prepared. So the sites
//! of a step are all its own.
//!
//! A failure names the outermost call only. So the function returns its own
//! sites, which say where in it something failed, calls inside it rename
//! nothing, and each call from outside renames them to copies that name it.
//! `native_ssa/groups.rs` has the rules for the depth.
use super::{
    shared::{renamed_ends, returned_sites},
    values::shares_cells,
    *,
};
use crate::composite::scalars::recursion::Function;
use crate::modules::variants::LinkedTypes;
use crate::native_ssa::{
    HOLE, SiteShift,
    groups::{DEPTH_CHECK, Helper, LAST, TOO_DEEP},
    join::join,
    storage::cleanup::ScopeEnds,
};
use std::{collections::BTreeSet, ops::Range, sync::Arc};

const NO_STACK: &str = "no stack for deeper calls";

/// What the module that a function joins has to finish: where its owners end,
/// and which helpers release them.
#[derive(Default)]
pub(super) struct Open {
    pub(super) releases: Vec<FunctionId>,
    pub(super) ends: ScopeEnds,
    passed: Passed,
}

/// What the calls inside a function pass for the lanes that it takes over.
#[derive(Clone, Debug, Default)]
pub(super) struct Passed {
    /// Something that the caller still needs, or does not own.
    pub(super) kept: BTreeSet<usize>,
    /// Something other than what the function got.
    pub(super) new: BTreeSet<usize>,
}

/// The function that a plan belongs to.
#[derive(Clone, Copy)]
pub(super) struct Own<'a> {
    pub(super) function: &'a Arc<Function>,
    /// The lanes of its arguments that it only borrows. It takes over the other
    /// buffers. A function that replaces a list by the rest of it would
    /// otherwise keep every rest until all calls are back.
    pub(super) lent: &'a BTreeSet<usize>,
}

impl Open {
    pub(super) fn new(releases: Vec<FunctionId>, ends: ScopeEnds, passed: Passed) -> Self {
        Self {
            releases,
            ends,
            passed,
        }
    }
}

#[derive(Clone)]
struct Compiled {
    id: FunctionId,
    results: Vec<Type>,
    /// Whether it takes over each lane of its arguments.
    takes: Vec<bool>,
    /// The sites that a call can return.
    returned: Option<Range<usize>>,
}

/// The recursive functions that a plan calls.
#[derive(Default)]
pub(super) struct Functions {
    known: Vec<(Arc<Function>, Result<Compiled, ExecutionFailure>)>,
    pub(super) open: Open,
}

#[derive(Clone)]
pub(super) struct Call<'a> {
    pub(super) callee: FunctionId,
    pub(super) args: &'a [usize],
    pub(super) results: Vec<Type>,
    pub(super) takes: Vec<bool>,
    /// Copies what the function takes over and the caller cannot give away.
    pub(super) copy: Option<sequence::Publication>,
    pub(super) from: From,
}

#[derive(Clone, Copy)]
pub(super) enum From {
    Outside {
        ready: FunctionId,
        refused: SiteId,
        sites: Option<SiteShift>,
    },
    Inside {
        room: FunctionId,
        deep: SiteId,
        full: SiteId,
    },
}

/// Whether a parameter or result of this type is admitted. Each has one layout,
/// whichever module describes it, and no length or range to compare where a call
/// returns it.
struct Admitted<'a> {
    types: &'a LinkedTypes,
    /// The variants whose payloads are known, or are being looked at.
    seen: Vec<Kind>,
}

impl Admitted<'_> {
    fn kind(&mut self, kind: &Kind) -> bool {
        match kind {
            Kind::Int(None) => true,
            kind => self.inside(kind),
        }
    }

    /// The same within a variant. Its constructor has compared any range.
    fn inside(&mut self, kind: &Kind) -> bool {
        match kind {
            Kind::I64 | Kind::Real | Kind::F32 | Kind::Bool => true,
            Kind::String | Kind::Rune | Kind::Bytes | Kind::Unit => true,
            Kind::Seq(item) | Kind::Option(item) | Kind::Set(item) => self.kind(item),
            Kind::Map(key, value) => self.kind(key) && self.kind(value),
            Kind::Result(ok, error) => self.kind(ok) && self.kind(error),
            Kind::Tuple(items) => items.iter().all(|kind| self.kind(kind)),
            Kind::Record(fields) => fields.iter().all(|(_, kind)| self.kind(kind)),
            Kind::Nominal(id) | Kind::Applied(id, _) => {
                if self.seen.contains(kind) {
                    return true;
                }
                // The layout bounds the instances of a type in the same way.
                if self.seen.len() == layouts::TYPES {
                    return false;
                }
                self.seen.push(kind.clone());
                let types = self.types;
                let Some(cases) = types.cases.get(id) else {
                    return false;
                };
                cases.iter().all(|case| {
                    let fields = case.payload_kinds(kind, &types.names);
                    fields.is_ok_and(|fields| fields.iter().all(|kind| self.payload(kind)))
                })
            }
            _ => false,
        }
    }

    fn payload(&mut self, kind: &Kind) -> bool {
        matches!(kind, Kind::Int(_) | Kind::U8) || self.kind(kind)
    }
}

impl Functions {
    /// Compile every function that the plan calls. A refusal waits for the step
    /// that calls it. `own` is the function that the plan belongs to, whose
    /// module this is.
    pub(super) fn compile(
        plan: &Plan,
        own: Option<(&Arc<Function>, FunctionId, &[Param])>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Self, ExecutionFailure> {
        let mut functions = Self::default();
        if let Some((function, id, modes)) = own {
            let signature = &module.functions[id.0].signature;
            let compiled = Compiled {
                id,
                results: signature.results.clone(),
                takes: takes(modes),
                returned: None,
            };
            functions.known.push((function.clone(), Ok(compiled)));
        }
        for step in &plan.steps {
            if let ScalarOp::Recurse(callee, _) = &step.op {
                let function = callee.function();
                if functions.get(&function).is_none() {
                    let compiled = if own.is_some() {
                        let why = "native builds do not support a recursive function that calls another one yet (bn-592ew)";
                        Err(unsupported("recursive call", why))
                    } else {
                        functions.add(&function, module, contracts)
                    };
                    functions.known.push((function, compiled));
                }
            }
        }
        Ok(functions)
    }

    fn get(&self, function: &Arc<Function>) -> Option<&Result<Compiled, ExecutionFailure>> {
        let mut known = self.known.iter();
        let (_, compiled) = known.find(|(known, _)| Arc::ptr_eq(known, function))?;
        Some(compiled)
    }

    fn add(
        &mut self,
        function: &Arc<Function>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Compiled, ExecutionFailure> {
        let name = &function.name;
        let refuse = |why: String| Err(unsupported("recursive call", why));
        if !function.recursive {
            return refuse(format!(
                "native builds cannot call '{name}' yet, which is compiled once because the program is too large with every call expanded (bn-19tya)"
            ));
        }
        let plan = function.plan();
        let mut kinds = plan.inputs.iter().chain(&plan.output_kinds);
        let none = LinkedTypes::default();
        let types = function
            .linked()
            .and_then(|linked| linked.linked_types.as_ref());
        let mut admitted = Admitted {
            types: types.unwrap_or(&none),
            seen: vec![],
        };
        if let Some(kind) = kinds.find(|kind| !admitted.kind(kind)) {
            return refuse(format!(
                "native builds do not support the type {kind} in the signature of '{name}', which calls itself, yet (bn-592ew)"
            ));
        }
        // Only the code tells what a call inside can hand over. Each round lends
        // at least one more lane.
        let mut lent = BTreeSet::new();
        let (mut own, entry, own_contracts, open) = loop {
            let mut open = Open::default();
            let own = Own {
                function,
                lent: &lent,
            };
            let (module, entry, contracts) = plan.lower_as(
                function.linked(),
                Profile::Values(None),
                None,
                Some((own, &mut open)),
            )?;
            let taken = takes(&contracts[&entry].params);
            let Passed { kept, new } = &open.passed;
            // A lane that every call only passes on needs no copy if it is lent.
            let more = (taken.iter().enumerate())
                .filter(|&(lane, &taken)| taken && (kept.contains(&lane) || !new.contains(&lane)));
            let more: Vec<_> = more.map(|(lane, _)| lane).collect();
            if more.is_empty() {
                break (module, entry, contracts, open);
            }
            lent.extend(more);
        };
        // Every site belongs to the function, so a call renames all of them. It
        // has no calls that rename some and rely on others to stay.
        own.common_sites = 0;
        let moved = join((module, contracts), (own, own_contracts)).map_err(invalid_ssa)?;
        let name = |id: FunctionId| moved[id.0];
        for release in open.releases {
            let release = name(release);
            if !self.open.releases.contains(&release) {
                self.open.releases.push(release);
            }
        }
        self.open.ends.append(&mut renamed_ends(open.ends, name));
        let id = name(entry);
        let own = &module.functions[id.0];
        let body = own.body.as_ref().expect("a lowered function");
        Ok(Compiled {
            id,
            results: own.signature.results.clone(),
            takes: takes(&contracts[&id].params),
            returned: returned_sites(body, module.common_sites),
        })
    }

    pub(super) fn call<'a>(
        &self,
        plan: &'a Plan,
        step: &'a Step,
        own: Option<&Arc<Function>>,
        linked: Option<&Linked>,
        origin: &Origin,
        access: Option<rows::Access>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Call<'a>, ExecutionFailure> {
        let ScalarOp::Recurse(callee, args) = &step.op else {
            unreachable!("a call of a recursive function");
        };
        let function = callee.function();
        let known = self.get(&function).expect("compiled before the steps");
        let Compiled {
            id,
            results,
            takes,
            returned,
        } = known.clone()?;
        let kinds = function.plan().inputs.iter();
        if let Some((kind, _)) =
            (kinds.zip(args)).find(|&(kind, &arg)| !shares_cells(kind, &plan.slots[arg]))
        {
            return Err(unsupported(
                "recursive call",
                format!(
                    "native builds cannot pass this value to '{}' as {kind} yet (bn-592ew)",
                    function.name
                ),
            ));
        }
        let copy = if takes.contains(&true) {
            let operation = step.op.name();
            let origin = origin.clone();
            let copy = sequence::Publication::new(module, contracts, operation, origin, access)?;
            Some(copy)
        } else {
            None
        };
        let mut site = |message: &str| {
            let class = crate::FailureClass::ResourceLimit;
            sequence::site(module, origin, class, DEPTH_CHECK, Some(message))
        };
        let name = &function.name;
        let from = if own.is_some_and(|own| Arc::ptr_eq(own, &function)) {
            let deep = site(&format!("{name}{TOO_DEEP}{} deep", LAST + 1))?;
            let full = site(&format!("{name} needs too much stack, {HOLE} calls deep"))?;
            From::Inside {
                room: Helper::Room
                    .declare(module, contracts)
                    .map_err(invalid_ssa)?,
                deep,
                full,
            }
        } else {
            let refused = site(NO_STACK)?;
            From::Outside {
                ready: Helper::Ready
                    .declare(module, contracts)
                    .map_err(invalid_ssa)?,
                refused,
                sites: returned
                    .map(|returned| copies(returned, linked, step, module))
                    .transpose()?,
            }
        };
        Ok(Call {
            callee: id,
            args,
            results,
            takes,
            copy,
            from,
        })
    }
}

/// Which of the arguments a function takes over. The last one is its depth.
fn takes(modes: &[Param]) -> Vec<bool> {
    let modes = modes.split_last().expect("a depth").1.iter();
    modes.map(|mode| matches!(mode, Param::Take(_))).collect()
}

/// Copies of the sites of a function for one call of it from outside. They say
/// what the interpreter says ([`ArrayCall::at_scalar_call`]): the call, after it
/// what was related before, and then the calls around both.
fn copies(
    returned: Range<usize>,
    linked: Option<&Linked>,
    step: &Step,
    module: &mut Module,
) -> Result<SiteShift, ExecutionFailure> {
    let place =
        |span: &Option<SourceSpan>| mapped_origin(linked, None, span.clone(), vec![]).operation;
    let (invocation, caller) = (place(&step.origin), place(&step.call));
    let to = SiteId(module.failure_sites.len());
    for at in returned.clone() {
        let site = module.failure_sites[at].clone();
        let old = site.origin.map(|origin| module.origins[origin.0].clone());
        let old = old.unwrap_or_default();
        let mut calls = old.inlined_at.into_iter();
        let inner = calls.next();
        let clauses = module.clauses.get(&SiteId(at)).cloned().unwrap_or_default();
        let origin = module.add_origin(Origin {
            graph_slot: None,
            operation: old.operation,
            inlined_at: (invocation.iter().cloned())
                .chain(calls)
                .chain(clauses)
                .chain(inner)
                .chain(caller.clone())
                .collect(),
        });
        let site = FailureSite {
            origin: Some(origin),
            ..site
        };
        module.add_failure_site(site).map_err(invalid_ssa)?;
    }
    Ok(SiteShift {
        from: SiteId(returned.start),
        to,
        count: returned.len(),
    })
}

#[cfg(test)]
mod tests;
