//! Functions that call themselves (bn-592ew).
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
use super::{
    shared::{renamed_ends, returned_sites},
    values::shares_cells,
    *,
};
use crate::composite::scalars::recursion::Function;
use crate::modules::variants::LinkedTypes;
use crate::native_ssa::{
    Effect, HOLE, SiteShift,
    groups::{DEPTH_CHECK, Helper, LAST, TOO_DEEP},
    join::join_known,
    storage::cleanup::ScopeEnds,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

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
    fn signature(&self) -> Signature {
        let depth = [Type::I64];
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
                .chain([Param::Scalar])
                .collect(),
            results: self.results.iter().map(result).collect(),
        }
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
        own: Option<(Own<'_>, FunctionId, &[Param])>,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Self, ExecutionFailure> {
        let mut functions = Self::default();
        let Some((own, entry, modes)) = own else {
            for group in groups(plan) {
                functions.group(&group, module, contracts)?;
            }
            return Ok(functions);
        };
        let results = module.functions[entry.0].signature.results.clone();
        let compiled = Compiled {
            id: entry,
            results,
            takes: takes(modes),
            returned: None,
        };
        functions.known.push((own.function.clone(), Ok(compiled)));
        let called: Vec<_> = callees(plan).collect();
        for (index, other) in own.others.iter().enumerate() {
            let is = |function: &Arc<Function>| Arc::ptr_eq(function, &other.function);
            if is(own.function) || !called.iter().any(is) {
                continue;
            }
            let id = module.declare(placeholder(index), other.signature());
            let id = id.map_err(invalid_ssa)?;
            let contract = other.contract();
            let compiled = Compiled {
                id,
                results: other.results.clone(),
                takes: takes(&contract.params),
                returned: None,
            };
            contracts.insert(id, contract);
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
        group: &[Arc<Function>],
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<(), ExecutionFailure> {
        let compiled = match self.lower(group) {
            Ok((lowered, others)) => {
                let compiled = self.install(lowered, others, module, contracts)?;
                compiled.into_iter().map(Ok).collect()
            }
            Err(refused) => vec![Err(refused); group.len()],
        };
        self.known.extend(group.iter().cloned().zip(compiled));
        Ok(())
    }

    /// Lower each function of a group as a module of its own. Also returns the
    /// group and then the functions that it calls outside of it.
    fn lower(
        &self,
        group: &[Arc<Function>],
    ) -> Result<(Vec<Lowered>, Vec<Other>), ExecutionFailure> {
        let mut others = Vec::new();
        for function in group {
            others.push(interface(function)?);
        }
        let own = group.len();
        for callee in group.iter().flat_map(|function| callees(function.plan())) {
            if others
                .iter()
                .any(|other| Arc::ptr_eq(&other.function, &callee))
            {
                continue;
            }
            let known = self.get(&callee).expect("groups come after what they call");
            let known = known.as_ref().map_err(Clone::clone)?;
            let mut other = interface(&callee)?;
            let lanes = known.takes.iter().enumerate();
            other.lent = lanes
                .filter(|(_, takes)| !**takes)
                .map(|(lane, _)| lane)
                .collect();
            others.push(other);
        }
        // Only the code tells what a call inside can hand over. Each round lends
        // at least one more lane.
        loop {
            let mut lowered = Vec::new();
            for function in group {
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
                    function.linked(),
                    Profile::Values(None),
                    None,
                    Some((own, &mut open)),
                )?;
                lowered.push(Lowered {
                    module,
                    entry,
                    contracts,
                    open,
                });
            }
            let mut settled = true;
            for other in &mut others[..own] {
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
        for (lowered, &id) in lowered.into_iter().zip(&members) {
            let Lowered {
                module: mut own,
                entry,
                contracts: own_contracts,
                open,
            } = lowered;
            // Every site belongs to the function, so a call renames all of them.
            // It has no calls that rename some and rely on others to stay.
            own.common_sites = 0;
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
            let name = |id: FunctionId| moved[id.0];
            for release in open.releases {
                let release = name(release);
                if !self.open.releases.contains(&release) {
                    self.open.releases.push(release);
                }
            }
            self.open.ends.append(&mut renamed_ends(open.ends, name));
        }
        module.recursive.push(members.iter().copied().collect());
        // A failure in one of them can come back from each, and so can one in
        // the other groups that they call.
        let own = members.iter().filter_map(|id| {
            let body = module.functions[id.0].body.as_ref();
            returned_sites(body.expect("a lowered function"), module.common_sites)
        });
        let called = others[members.len()..].iter().filter_map(|other| {
            let known = self.get(&other.function)?.as_ref().ok()?;
            known.returned.clone()
        });
        let returned = own
            .chain(called)
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
        let compiled = members.into_iter().zip(others);
        let compiled = compiled.map(|(id, other)| Compiled {
            id,
            takes: takes(&other.contract().params),
            results: other.results,
            returned: returned.clone(),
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
        } = known.clone()?;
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
        let lengths = returned_lengths(result, &shape, inside, origin, layouts, module)?;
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
        let from = if inside {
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

/// The module of one function, before it joins the program.
struct Lowered {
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
fn groups(plan: &Plan) -> Vec<Vec<Arc<Function>>> {
    #[derive(Default)]
    struct Walk {
        /// By function: when it was found, and the oldest one that it reaches.
        found: BTreeMap<usize, [usize; 2]>,
        open: Vec<Arc<Function>>,
        done: Vec<Vec<Arc<Function>>>,
    }
    impl Walk {
        fn visit(&mut self, function: Arc<Function>) -> usize {
            let own = self.found.len();
            self.found.insert(key(&function), [own, own]);
            self.open.push(function.clone());
            let mut oldest = own;
            // Those that are compiled once are refused where they are called.
            let plan = function.recursive.then(|| function.plan());
            for callee in plan.into_iter().flat_map(callees) {
                oldest = oldest.min(self.reach(callee));
            }
            self.found.insert(key(&function), [own, oldest]);
            if oldest == own {
                let first = self
                    .open
                    .iter()
                    .position(|open| Arc::ptr_eq(open, &function));
                let group = self.open.split_off(first.expect("an open function"));
                self.done.push(group);
            }
            oldest
        }

        /// The oldest open function that a callee reaches.
        fn reach(&mut self, callee: Arc<Function>) -> usize {
            match self.found.get(&key(&callee)) {
                None => self.visit(callee),
                Some(&[at, _]) if self.open.iter().any(|open| Arc::ptr_eq(open, &callee)) => at,
                Some(_) => usize::MAX,
            }
        }
    }
    let mut walk = Walk::default();
    for callee in callees(plan) {
        walk.reach(callee);
    }
    walk.done
}

/// The lanes of a function, all of which it takes over at first. A refusal has
/// no place yet.
fn interface(function: &Arc<Function>) -> Result<Other, ExecutionFailure> {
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
    let linked = function.linked();
    let types = linked.and_then(|linked| linked.linked_types.as_ref());
    let mut admitted = Admitted {
        types: types.unwrap_or(&none),
        seen: vec![],
    };
    if let Some(kind) = kinds.find(|kind| !admitted.kind(kind)) {
        return refuse(format!(
            "native builds do not support the type {kind} in the signature of '{name}', which calls itself, yet (bn-592ew)"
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
    if plan.output_kinds.iter().any(extents::fixes)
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
                "native builds do not support the signature of '{name}', which calls itself: {why}"
            ));
        }
    };
    Ok(Other {
        function: function.clone(),
        params,
        results,
        lent: BTreeSet::new(),
    })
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
