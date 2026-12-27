//! Functions that call themselves (bn-592ew), and those that a program compiles
//! once because it would be too large with every call expanded (bn-19tya).
//!
//! The interpreter has one checked plan for each. Such a plan becomes a module
//! of its own, with the depth as one more argument of its entry, and that module
//! joins the program before the steps of the caller are prepared. So the sites
//! of a step are all its own. A module only declares the other recursive
//! functions that it calls. The program declares all of a group before the first
//! of them joins, so they can call each other.
//!
//! A failure names the outermost call only. So the function returns its own
//! sites, which say where in it something failed, calls inside it rename
//! nothing, and each call from outside renames them to copies that name it.
//! `native_ssa/groups.rs` has the rules for the depth.
//!
//! A function that is compiled once has no depth and belongs to no group. Its
//! failures say what they would say if the call were expanded: a call names only
//! the sites that name no call yet. The others become named sites of the program,
//! or each level of calls would copy them again. Only if such a function belongs
//! to a recursive one, every call renames all sites, because there the outermost
//! call decides.
use super::{
    shared::{consumed, renamed_ends, returned_sites},
    values::shares_cells,
    *,
};
use crate::composite::scalars::recursion::Function;
use crate::modules::variants::LinkedTypes;
use crate::native_ssa::{
    Effect, HOLE, SiteShift, Terminator,
    groups::{DEPTH_CHECK, Helper, LAST, TOO_DEEP},
    join::{join_known, name_sites},
    storage::cleanup::ScopeEnds,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

/// More than fit in a program, whose messages take at most 4 MB.
const MOST_SITES: usize = 1 << 16;
const NO_STACK: &str = "no stack for deeper calls";

/// What the module that a function joins has to finish: where its owners end,
/// and which helpers release them.
#[derive(Default)]
pub(super) struct Open {
    pub(super) releases: Vec<FunctionId>,
    pub(super) ends: ScopeEnds,
    passed: BTreeMap<usize, Passed>,
}

/// What calls inside recursive functions pass for the lanes that one of them
/// takes over.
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
    /// The other recursive functions that it may call.
    others: &'a [Other],
}

/// What a caller has to know about a function that it calls.
#[derive(Clone)]
struct Other {
    function: Arc<Function>,
    /// See [`Compiled::recurses`]. Not known yet within a group.
    recurses: bool,
    /// The sites that a call from another function can return.
    sites: Rc<[Returned]>,
    /// The lanes of its arguments, without the depth.
    params: Vec<Type>,
    results: Vec<Type>,
    lent: BTreeSet<usize>,
}

/// What tells a function from others, whichever module calls it.
fn key(function: &Arc<Function>) -> usize {
    Arc::as_ptr(function).addr()
}

/// What a module calls another function until the two are joined.
fn placeholder(index: usize) -> String {
    format!("recursive function {index}")
}

pub(super) const EFFECTS: [Effect; 3] = [Effect::ReadMemory, Effect::WriteMemory, Effect::Host];
pub(super) const STRAY: &str = "native builds do not support a recursive function that a constant condition keeps from calling itself, but not from calling another one (bn-592ew)";

impl Other {
    /// The depth of a recursive function.
    fn depth<T>(&self, depth: T) -> Option<T> {
        self.function.recursive.then_some(depth)
    }

    fn signature(&self) -> Signature {
        let depth = self.depth(Type::I64);
        Signature {
            params: self.params.iter().copied().chain(depth).collect(),
            results: self.results.clone(),
            effects: EFFECTS.into(),
            can_fail: true,
        }
    }

    fn contract(&self) -> Contract {
        let param = |(lane, ty): (usize, &Type)| match ty {
            Type::Buffer(_) if self.lent.contains(&lane) => Param::Read,
            Type::Buffer(_) => Param::Take(crate::native_ssa::storage::Owner::Unique),
            Type::Scalar(_) => Param::Scalar,
        };
        let result = |ty: &Type| match *ty {
            Type::TEXT => crate::native_ssa::text::OWNED_TEXT,
            sequence::BUFFER => sequence::OWNED,
            Type::ROWS => rows::OWNED,
            Type::BYTES => crate::native_ssa::bytes::OWNED,
            _ => ResultMode::Scalar,
        };
        Contract {
            params: (self.params.iter().enumerate().map(param))
                .chain(self.depth(Param::Scalar))
                .collect(),
            results: self.results.iter().map(result).collect(),
        }
    }

    /// Whether it takes over each lane of its arguments.
    fn takes(&self) -> Vec<bool> {
        let lanes = self.params.iter().enumerate();
        lanes
            .map(|(lane, ty)| matches!(ty, Type::Buffer(_)) && !self.lent.contains(&lane))
            .collect()
    }
}

/// A failure site that a call can return.
#[derive(Clone)]
struct Returned {
    site: FailureSite,
    origin: Origin,
    clauses: Vec<SourceSpan>,
}

/// A function, and the recursive one whose source its plan belongs to. If there
/// is none, it belongs to the program.
#[derive(Clone)]
struct Member {
    function: Arc<Function>,
    owner: Option<Arc<Function>>,
}

impl Member {
    fn linked<'a>(&'a self, program: Option<&'a Linked>) -> Option<&'a Linked> {
        let owner = self.owner.as_ref().and_then(|owner| owner.linked());
        self.function.linked().or(owner).or(program)
    }
}

impl Open {
    pub(super) fn new(
        releases: Vec<FunctionId>,
        ends: ScopeEnds,
        passed: BTreeMap<usize, Passed>,
    ) -> Self {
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
    sites: Rc<[Returned]>,
    /// Whether it calls itself, or a function that does.
    recurses: bool,
}

/// The recursive functions that a plan calls.
#[derive(Default)]
pub(super) struct Functions {
    known: Vec<(Arc<Function>, Result<Compiled, ExecutionFailure>)>,
    /// The sites of these functions that name a call already. They are named
    /// sites from the end of the lowering on.
    pub(super) named: Vec<Range<usize>>,
    /// The lanes of the arguments of each.
    interfaces: BTreeMap<usize, Vec<Type>>,
    pub(super) open: Open,
}

#[derive(Clone)]
pub(super) struct Call<'a> {
    pub(super) callee: FunctionId,
    /// Which function it is, whatever its number in this module.
    pub(super) function: usize,
    pub(super) args: &'a [usize],
    pub(super) results: Vec<Type>,
    pub(super) takes: Vec<bool>,
    /// The lengths of what comes back.
    pub(super) lengths: Option<Rc<extents::Check>>,
    /// Copies what the function takes over and the caller cannot give away.
    pub(super) copy: Option<sequence::Publication>,
    pub(super) from: From,
}

#[derive(Clone, Copy)]
pub(super) enum From {
    /// A call of a function that does not call itself.
    Once { sites: Option<SiteShift> },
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
/// whichever module describes it. The type check has compared every range, and
/// a constructor every length in its payload.
struct Admitted<'a> {
    types: &'a LinkedTypes,
    /// The variants whose payloads are known, or are being looked at.
    seen: Vec<Kind>,
}

impl Admitted<'_> {
    fn kind(&mut self, kind: &Kind) -> bool {
        match kind {
            Kind::Int(_) | Kind::I64 | Kind::U8 | Kind::Real | Kind::F32 | Kind::Bool => true,
            Kind::String | Kind::Rune | Kind::Bytes | Kind::Unit => true,
            Kind::Utf8Error | Kind::Duration | Kind::Instant | Kind::Timestamp => true,
            Kind::RandomKey => true,
            Kind::Branded(_, _, item) => self.kind(item),
            Kind::ErrorSet(ids) => ids.iter().all(|id| self.kind(&Kind::Nominal(id.clone()))),
            Kind::Seq(item) | Kind::Option(item) | Kind::Set(item) | Kind::Dense(item, _) => {
                self.kind(item)
            }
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
                    fields.is_ok_and(|fields| fields.iter().all(|kind| self.kind(kind)))
                })
            }
            _ => false,
        }
    }
}

/// The type of what a function returns before anything compares its lengths.
fn uncompared(kind: &Kind) -> Kind {
    match kind {
        Kind::Dense(item, shape) => Kind::Dense(item.clone(), vec![None; shape.len()].into()),
        Kind::Seq(item) => Kind::seq(uncompared(item)),
        Kind::Map(key, value) => Kind::Map(key.clone(), uncompared(value).into()),
        Kind::Option(item) => Kind::Option(uncompared(item).into()),
        Kind::Result(ok, error) => Kind::result(uncompared(ok), uncompared(error)),
        Kind::Tuple(items) => Kind::Tuple(items.iter().map(uncompared).collect()),
        Kind::Record(fields) => {
            let fields = fields.iter();
            let fields = fields.map(|(name, kind)| (name.clone(), uncompared(kind)));
            Kind::Record(fields.collect())
        }
        // A constructor has compared its payload.
        _ => kind.clone(),
    }
}

/// What a caller compares when a call is back. The interpreter compares it when
/// the function returns, and reports the call that gets the value. A call inside
/// a recursion renames no site, so the function cannot say which one that is.
fn returned_lengths(
    result: &Kind,
    shape: &aggregate::Shape,
    inside: bool,
    origin: &Origin,
    layouts: &layouts::Layouts<'_>,
    module: &mut Module,
) -> Result<Option<extents::Check>, ExecutionFailure> {
    let refuse = |why: &str| {
        unsupported(
            "recursive call",
            format!(
                "native builds cannot compare the lengths that a recursive function returns here: {why}"
            ),
        )
    };
    let none = extents::Names::new();
    let parts = extents::settle(layouts, result, &uncompared(result), shape, &none);
    let mut parts = parts.map_err(refuse)?;
    if parts.is_empty() {
        return Ok(None);
    }
    // Only the outermost call is named, which adds itself to the sites of the
    // others. Where it is the one that gets the value, it is both places.
    let call = origin.operation.iter().filter(|_| !inside);
    let origin = Origin {
        inlined_at: call.cloned().collect(),
        ..origin.clone()
    };
    let class = crate::FailureClass::Precondition;
    let mut site = |class, message: &str| {
        sequence::site(module, &origin, class, "type ascription", Some(message))
    };
    let mut failed = None;
    extents::add_sites(&mut parts, &mut |message| {
        site(class, &message).map_err(|failure| {
            failed = Some(failure);
            extents::forgotten()
        })
    })
    .map_err(|why| failed.take().unwrap_or_else(|| refuse(why)))?;
    Ok(Some(extents::Check {
        slot: None,
        stop: false,
        parts,
        mismatch: site(class, extents::SHAPE)?,
        invalid: site(crate::FailureClass::Diagnostic, sequence::INVALID_CURSOR)?,
    }))
}

impl Functions {
    /// Compile every function that the plan calls. A refusal waits for the step
    /// that calls it. In the module of a recursive function, which is `own`,
    /// only declare the others.
    pub(super) fn compile(
        plan: &Plan,
        linked: Option<&Linked>,
        own: Option<(Own<'_>, FunctionId)>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Self, ExecutionFailure> {
        let mut functions = Self::default();
        let Some((own, entry)) = own else {
            for group in groups(plan) {
                functions.group(&group, linked, module, contracts)?;
            }
            return Ok(functions);
        };
        let called: Vec<_> = callees(plan).collect();
        for (index, other) in own.others.iter().enumerate() {
            let is = |function: &Arc<Function>| Arc::ptr_eq(function, &other.function);
            if !called.iter().any(is) {
                continue;
            }
            let id = if is(own.function) {
                entry
            } else {
                let id = module.declare(placeholder(index), other.signature());
                let id = id.map_err(invalid_ssa)?;
                contracts.insert(id, other.contract());
                id
            };
            let compiled = Compiled {
                id,
                results: other.results.clone(),
                takes: other.takes(),
                returned: None,
                sites: other.sites.clone(),
                recurses: other.recurses,
            };
            let known = (other.function.clone(), Ok(compiled));
            functions.known.push(known);
        }
        Ok(functions)
    }

    fn get(&self, function: &Arc<Function>) -> Option<&Result<Compiled, ExecutionFailure>> {
        let mut known = self.known.iter();
        let (_, compiled) = known.find(|(known, _)| Arc::ptr_eq(known, function))?;
        Some(compiled)
    }

    /// Compile functions that call each other, after all others that they call.
    /// If one of them is refused, all are.
    fn group(
        &mut self,
        group: &[Member],
        linked: Option<&Linked>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<(), ExecutionFailure> {
        let compiled = match self.lower(group, linked) {
            Ok((lowered, others)) => {
                let compiled = self.install(lowered, others, module, contracts)?;
                compiled.into_iter().map(Ok).collect()
            }
            Err(refused) => vec![Err(refused); group.len()],
        };
        let functions = group.iter().map(|member| member.function.clone());
        self.known.extend(functions.zip(compiled));
        Ok(())
    }

    /// Lower each function of a group as a module of its own. Also returns the
    /// group and then the functions that it calls outside of it.
    fn lower(
        &self,
        group: &[Member],
        linked: Option<&Linked>,
    ) -> Result<(Vec<Lowered>, Vec<Other>), ExecutionFailure> {
        let mut others = Vec::new();
        for member in group {
            others.push(interface(&member.function, member.linked(linked))?);
        }
        let own = group.len();
        for callee in group.iter().flat_map(|one| callees(one.function.plan())) {
            if others
                .iter()
                .any(|other| Arc::ptr_eq(&other.function, &callee))
            {
                continue;
            }
            let known = self.get(&callee).expect("groups come after what they call");
            let known = known.as_ref().map_err(Clone::clone)?;
            let params = &self.interfaces[&key(&callee)];
            let lanes = known.takes.iter().enumerate();
            others.push(Other {
                function: callee,
                recurses: known.recurses,
                sites: known.sites.clone(),
                params: params.clone(),
                results: known.results.clone(),
                lent: lanes
                    .filter(|(_, takes)| !**takes)
                    .map(|(lane, _)| lane)
                    .collect(),
            });
        }
        // Only the code tells what a call inside can hand over. Each round lends
        // at least one more lane.
        loop {
            let mut lowered = Vec::new();
            for member in group {
                let function = &member.function;
                let mut open = Open::default();
                let lent = others
                    .iter()
                    .find(|other| Arc::ptr_eq(&other.function, function));
                let own = Own {
                    function,
                    lent: &lent.expect("a member").lent,
                    others: &others,
                };
                let plan = function.plan();
                let (module, entry, contracts) = plan.lower_as(
                    member.linked(linked),
                    Profile::Values(None),
                    None,
                    Some((own, &mut open)),
                )?;
                lowered.push(Lowered {
                    names: !function.recursive && member.owner.is_none(),
                    module,
                    entry,
                    contracts,
                    open,
                });
            }
            let mut settled = true;
            for (other, lowered) in others[..own].iter_mut().zip(&lowered) {
                if other.function.recursive {
                    continue;
                }
                // What it only reads stays with the caller.
                let body = lowered.module.functions[lowered.entry.0].body.as_ref();
                let body = body.expect("a lowered function");
                let used = consumed(body, &lowered.contracts);
                for (lane, ty) in other.params.iter().enumerate() {
                    let param = &body.blocks[0].params[lane];
                    if matches!(ty, Type::Buffer(_)) && !used.contains(param) {
                        settled &= !other.lent.insert(lane);
                    }
                }
            }
            for other in others[..own]
                .iter_mut()
                .filter(|other| other.function.recursive)
            {
                let mut passed = Passed::default();
                for lowered in &lowered {
                    if let Some(Passed { kept, new }) =
                        lowered.open.passed.get(&key(&other.function))
                    {
                        passed.kept.extend(kept);
                        passed.new.extend(new);
                    }
                }
                for (lane, ty) in other.params.iter().enumerate() {
                    // What every call only passes on needs no copy if it is lent.
                    let lend = passed.kept.contains(&lane) || !passed.new.contains(&lane);
                    if matches!(ty, Type::Buffer(_)) && lend && other.lent.insert(lane) {
                        settled = false;
                    }
                }
            }
            if settled {
                return Ok((lowered, others));
            }
        }
    }

    /// Join the modules of a group to the program.
    fn install(
        &mut self,
        lowered: Vec<Lowered>,
        others: Vec<Other>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Vec<Compiled>, ExecutionFailure> {
        let mut ids = Vec::new();
        for (index, other) in others.iter().enumerate() {
            ids.push(if index < lowered.len() {
                let mut name = other.function.name.clone();
                // Only messages show the name of a function with a body.
                while module.functions.iter().any(|f| f.name == name) {
                    name.push('\'');
                }
                module
                    .declare(name, other.signature())
                    .map_err(invalid_ssa)?
            } else {
                match self.get(&other.function) {
                    Some(Ok(known)) => known.id,
                    _ => unreachable!("lowered with it"),
                }
            });
        }
        let members = ids[..lowered.len()].to_vec();
        let recursive = others[0].function.recursive;
        let mut returned: Option<Range<usize>> = None;
        for (lowered, &id) in lowered.into_iter().zip(&members) {
            let Lowered {
                names,
                module: mut own,
                entry,
                contracts: own_contracts,
                open,
            } = lowered;
            // Every site belongs to the function, so a call renames all of them.
            own.common_sites = 0;
            if names {
                let named = named(&own, entry);
                name_sites(&mut own, |site| named.contains(&site));
            }
            // Here they stay with the others of the function until the end. All
            // functions that joined before would have to be numbered again.
            let first = module.failure_sites.len();
            let named = first..first + own.common_sites;
            (own.common_sites, own.named_sites) = (0, 0);
            let mut known = BTreeMap::from([(entry, id)]);
            for (index, &id) in ids.iter().enumerate() {
                let name = placeholder(index);
                if let Some(at) = own.functions.iter().position(|f| f.name == name) {
                    known.insert(FunctionId(at), id);
                }
            }
            let own = (own, own_contracts);
            let moved = join_known((&mut *module, &mut *contracts), own, &known);
            let moved = moved.map_err(invalid_ssa)?;
            // Only here do the calls learn which sites their callees return.
            let body = module.functions[id.0].body.as_mut();
            let blocks = &mut body.expect("a lowered function").blocks;
            for exit in blocks.iter_mut().filter_map(|block| block.exit.as_mut()) {
                if let Terminator::TryCall { callee, sites, .. } = &mut exit.term
                    && let Some(shift) = sites
                {
                    let known = self
                        .known
                        .iter()
                        .filter_map(|(_, known)| known.as_ref().ok());
                    let mut known = known.filter(|known| known.id == *callee);
                    // The sites of an array helper moved here with it.
                    let Some(known) = known.next() else { continue };
                    let returned = known.returned.as_ref();
                    shift.from = SiteId(returned.expect("a call that can fail").start);
                }
            }
            let body = module.functions[id.0].body.as_ref();
            if let Some(own) = returned_sites(body.expect("a lowered function"), named.end) {
                returned = Some(match returned {
                    Some(all) => all.start.min(own.start)..all.end.max(own.end),
                    None => own,
                });
            }
            if !named.is_empty() {
                self.named.push(named);
            }
            let name = |id: FunctionId| moved[id.0];
            for release in open.releases {
                let release = name(release);
                if !self.open.releases.contains(&release) {
                    self.open.releases.push(release);
                }
            }
            self.open.ends.append(&mut renamed_ends(open.ends, name));
        }
        if recursive {
            module.recursive.push(members.iter().copied().collect());
        }
        // A failure in one of them can come back from each, and so can one in
        // the other groups that they call.
        let callees = others[members.len()..].iter();
        let deeper = callees
            .clone()
            .filter(|other| recursive && other.function.recursive);
        let called = deeper.filter_map(|other| {
            let known = self.get(&other.function)?.as_ref().ok()?;
            known.returned.clone()
        });
        let returned = returned
            .into_iter()
            .chain(called)
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
        let recurses = recursive || callees.clone().any(|other| other.recurses);
        let sites = returned.clone().unwrap_or_default().map(|at| {
            let site = module.failure_sites[at].clone();
            let origin = site.origin.map(|origin| module.origins[origin.0].clone());
            Returned {
                origin: origin.unwrap_or_default(),
                clauses: module.clauses.get(&SiteId(at)).cloned().unwrap_or_default(),
                site,
            }
        });
        let sites: Rc<[Returned]> = sites.collect();
        let compiled = members.into_iter().zip(others);
        let compiled = compiled.map(|(id, other)| {
            self.interfaces
                .insert(key(&other.function), other.params.clone());
            Compiled {
                id,
                takes: other.takes(),
                results: other.results,
                returned: returned.clone(),
                sites: sites.clone(),
                recurses,
            }
        });
        Ok(compiled.collect())
    }

    pub(super) fn call<'a>(
        &self,
        plan: &'a Plan,
        step: &'a Step,
        index: usize,
        inside: bool,
        layouts: &layouts::Layouts<'_>,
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
            sites,
            recurses,
        } = known.clone()?;
        let once = !function.recursive;
        if inside && once && recurses {
            // Its calls would start again at the depth 0.
            return Err(unsupported(
                "recursive call",
                format!(
                    "native builds cannot call '{}' from a recursive function yet: it is compiled once because the program is too large with every call expanded, and calls a recursive function (bn-19tya)",
                    function.name
                ),
            ));
        }
        let kinds = function.plan().inputs.iter();
        if let Some((kind, _)) =
            // The function relies on the lengths of its parameters. The steps before
            // the call compare them, so this safeguard refuses no known program.
            (kinds.zip(args)).find(|&(kind, &arg)| {
                let given = &plan.slots[arg];
                !shares_cells(kind, given) || !extents::proves(kind, given)
            })
        {
            return Err(unsupported(
                "recursive call",
                format!(
                    "native builds cannot pass this value to '{}' as {kind} yet (bn-592ew)",
                    function.name
                ),
            ));
        }
        let result = &plan.slots[index + 1];
        let shape = layouts.shape(result);
        let shape = shape.map_err(|why| unsupported("recursive call", why.to_owned()))?;
        let lengths = if once {
            None
        } else {
            returned_lengths(result, &shape, inside, origin, layouts, module)?
        };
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
        let from = if once {
            From::Once {
                sites: copies(&sites, returned, true, linked, step, module)?,
            }
        } else if inside {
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
                sites: copies(&sites, returned, false, linked, step, module)?,
            }
        };
        Ok(Call {
            callee: id,
            function: key(&function),
            args,
            results,
            takes,
            lengths: lengths.map(Rc::new),
            copy,
            from,
        })
    }
}

/// The sites that a function fails at or renames others to, where they name a
/// call already. The interpreter lets no call further out rename those.
fn named(module: &Module, function: FunctionId) -> BTreeSet<SiteId> {
    let named = |site: SiteId| {
        let origin = module.failure_sites[site.0].origin;
        origin.is_some_and(|origin| !module.origins[origin.0].inlined_at.is_empty())
    };
    let body = module.functions[function.0].body.as_ref();
    let blocks = &body.expect("a lowered function").blocks;
    let mut found = BTreeSet::new();
    let mut others = Vec::new();
    for block in blocks {
        let term = &block.exit.as_ref().expect("a complete block").term;
        let sites = match term {
            Terminator::TryCall { sites, .. } => sites.map(SiteShift::target),
            term => term.failure().map(|(site, _)| site.0..site.0 + 1),
        };
        let Some(sites) = sites else {
            continue;
        };
        // One call renames to one kind.
        if sites.clone().all(|site| named(SiteId(site))) {
            found.extend(sites.map(SiteId));
        } else {
            others.push(sites);
        }
    }
    found.retain(|site| !others.iter().any(|others| others.contains(&site.0)));
    found
}

/// The module of one function, before it joins the program.
struct Lowered {
    /// Whether the sites that name a call already keep it.
    names: bool,
    module: Module,
    entry: FunctionId,
    contracts: Contracts,
    open: Open,
}

/// The functions that a plan calls, as often as it does.
fn callees(plan: &Plan) -> impl Iterator<Item = Arc<Function>> {
    plan.steps.iter().filter_map(|step| match &step.op {
        ScalarOp::Recurse(callee, _) => Some(callee.function()),
        _ => None,
    })
}

/// The functions that a plan reaches, those that call each other together, and
/// each group after all others that it calls (Tarjan, 1972).
fn groups(plan: &Plan) -> Vec<Vec<Member>> {
    #[derive(Default)]
    struct Walk {
        /// By function: when it was found, and the oldest one that it reaches.
        found: BTreeMap<usize, [usize; 2]>,
        open: Vec<Member>,
        done: Vec<Vec<Member>>,
    }
    impl Walk {
        fn visit(&mut self, function: Arc<Function>, owner: Option<Arc<Function>>) -> usize {
            let own = self.found.len();
            self.found.insert(key(&function), [own, own]);
            let owner = if function.recursive { None } else { owner };
            self.open.push(Member {
                function: function.clone(),
                owner: owner.clone(),
            });
            let mut oldest = own;
            let owner = owner.or_else(|| function.recursive.then(|| function.clone()));
            for callee in callees(function.plan()) {
                oldest = oldest.min(self.reach(callee, owner.clone()));
            }
            self.found.insert(key(&function), [own, oldest]);
            if oldest == own {
                let first = self
                    .open
                    .iter()
                    .position(|open| Arc::ptr_eq(&open.function, &function));
                let group = self.open.split_off(first.expect("an open function"));
                self.done.push(group);
            }
            oldest
        }

        /// The oldest open function that a callee reaches.
        fn reach(&mut self, callee: Arc<Function>, owner: Option<Arc<Function>>) -> usize {
            let open = |open: &Member| Arc::ptr_eq(&open.function, &callee);
            match self.found.get(&key(&callee)) {
                None => self.visit(callee, owner),
                Some(&[at, _]) if self.open.iter().any(open) => at,
                Some(_) => usize::MAX,
            }
        }
    }
    let mut walk = Walk::default();
    for callee in callees(plan) {
        walk.reach(callee, None);
    }
    walk.done
}

/// The lanes of a function, all of which it takes over at first. A refusal has
/// no place yet.
fn interface(function: &Arc<Function>, linked: Option<&Linked>) -> Result<Other, ExecutionFailure> {
    let name = &function.name;
    let refuse = |why: String| Err(unsupported("recursive call", why));
    let (which, bone) = if function.recursive {
        ("which calls itself", "bn-592ew")
    } else {
        (
            "which is compiled once because the program is too large with every call expanded",
            "bn-19tya",
        )
    };
    let plan = function.plan();
    let mut kinds = plan.inputs.iter().chain(&plan.output_kinds);
    let none = LinkedTypes::default();
    let types = linked.and_then(|linked| linked.linked_types.as_ref());
    let mut admitted = Admitted {
        types: types.unwrap_or(&none),
        seen: vec![],
    };
    if let Some(kind) = kinds.find(|kind| !admitted.kind(kind)) {
        return refuse(format!(
            "native builds do not support the type {kind} in the signature of '{name}', {which}, yet ({bone})"
        ));
    }
    if plan
        .steps
        .iter()
        .any(|step| matches!(step.op, ScalarOp::Origin(_)))
    {
        // Only the entry's own plan has them taken out (`erase.rs`).
        return refuse(format!(
            "native builds do not support std.origin or table.withRows in '{name}', {which}, yet (bn-3j4s7)"
        ));
    }
    let ensures = |op: &ScalarOp| {
        matches!(
            op,
            ScalarOp::Contract {
                result: Some(_),
                ..
            }
        )
    };
    if function.recursive
        && plan.output_kinds.iter().any(extents::fixes)
        && plan.steps.iter().any(|step| ensures(&step.op))
    {
        // It reads the result before a caller could compare it.
        return refuse(format!(
            "native builds do not support 'ensures' in '{name}' yet, which calls itself and declares a length in its result (bn-592ew)"
        ));
    }
    let [params, results] = match plan.recursive_lanes(linked) {
        Ok(lanes) => lanes,
        Err(why) => {
            return refuse(format!(
                "native builds do not support the signature of '{name}', {which}: {why}"
            ));
        }
    };
    Ok(Other {
        function: function.clone(),
        recurses: function.recursive,
        sites: Rc::default(),
        params,
        results,
        lent: BTreeSet::new(),
    })
}

/// Copies of the sites of a function for one call of it from outside, which say
/// what the interpreter says. For a recursive function ([`ArrayCall::at_scalar_call`])
/// that is the call, after it what was related before, and then the calls around
/// both. A function that is compiled `once` names the innermost call.
fn copies(
    sites: &[Returned],
    known: Option<Range<usize>>,
    once: bool,
    linked: Option<&Linked>,
    step: &Step,
    module: &mut Module,
) -> Result<Option<SiteShift>, ExecutionFailure> {
    if sites.is_empty() {
        return Ok(None);
    }
    let place =
        |span: &Option<SourceSpan>| mapped_origin(linked, None, span.clone(), vec![]).operation;
    let (invocation, caller) = (place(&step.origin), place(&step.call));
    let to = SiteId(module.failure_sites.len());
    if to.0 + sites.len() > MOST_SITES {
        return Err(unsupported(
            "recursive call",
            "native builds do not support this many calls of functions that are compiled once and call each other yet (bn-19tya)",
        ));
    }
    for Returned {
        site,
        origin: old,
        clauses,
    } in sites
    {
        let mut calls = old.inlined_at.iter().cloned();
        let origin = if !once {
            let inner = calls.next();
            Origin {
                graph_slot: None,
                operation: old.operation.clone(),
                inlined_at: (invocation.iter().cloned())
                    .chain(calls)
                    .chain(clauses.iter().cloned())
                    .chain(inner)
                    .chain(caller.clone())
                    .collect(),
            }
        } else if old.inlined_at.is_empty() {
            Origin {
                graph_slot: None,
                // Only the comparison of the result has no place of its own.
                operation: old.operation.clone().or_else(|| invocation.clone()),
                inlined_at: invocation.iter().cloned().collect(),
            }
        } else {
            Origin {
                graph_slot: None,
                ..old.clone()
            }
        };
        let site = FailureSite {
            origin: Some(module.add_origin(origin)),
            ..site.clone()
        };
        let id = module.add_failure_site(site).map_err(invalid_ssa)?;
        if once && !clauses.is_empty() {
            module.clauses.insert(id, clauses.clone());
        }
    }
    Ok(Some(SiteShift {
        // Only the program has the sites of the callee. Joining the module of a
        // function to it corrects the others.
        from: SiteId(known.map_or(0, |known| known.start)),
        to,
        count: sites.len(),
    }))
}

#[cfg(test)]
mod tests;
