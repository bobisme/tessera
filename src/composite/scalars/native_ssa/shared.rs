//! Compile a repeated helper once. The parser expands each call, and this makes
//! equal bodies one function that their calls use.
//!
//! Whether two bodies are equal is decided twice. Their steps are compared
//! first. Then each one is lowered as a function, and only those with the same
//! code and interface share it, because a step can be lowered by what surrounds
//! it. A body that differs stays expanded.
//!
//! Every step of every copy was prepared before this, in its own place. So a
//! step that is refused in one copy refuses the program, although a step of
//! another copy that looks the same is accepted.
//!
//! The steps of a copy keep the failure sites that they were prepared with, so
//! a call only has to rename the sites of the shared body to those of its copy.
//! A failure is then the same as without sharing.
use super::{
    super::regions::{self, Region},
    Block, Operation, Plan, Prepared,
    aggregate::Shape,
    layouts,
    lower::Lowering,
    parts, rows, uses,
};
use crate::modules::variants::LinkedTypes;
use crate::native_ssa::{
    Body, Effect, Error, Function, FunctionId, Metadata, Module, Op, Signature, SiteId, SiteShift,
    Terminator, Type, ValueId, copy,
    storage::{Contract, Contracts, Param, ResultMode, cleanup::ScopeEnds},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    rc::Rc,
};

pub(super) use super::super::regions::Reason;

/// The number of a body that is not in the module yet.
const OWN: FunctionId = FunctionId(usize::MAX);

#[cfg(test)]
thread_local! {
    /// Leave it to the verifier to refuse a resource.
    pub(super) static MISS_RESOURCES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Expand every body.
    pub(super) static EXPAND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How a body gets an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Scalar,
    /// The body uses the value up, and nothing reads it afterwards.
    Take,
    /// The body only reads it.
    Borrow,
    /// Something reads it after the call, so the body leaves it in place.
    Keep,
}

/// One lane of a value of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pass {
    pub(super) slot: usize,
    pub(super) lane: usize,
    pub(super) mode: Mode,
    /// What a join does with this value, if the code of the body depends on it.
    pub(super) join: Option<Joins>,
}

/// What a join does with a value that an arm returns. It has to be the same in
/// a shared body as in the caller's own code, or one of them makes a copy that
/// the other does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Joins {
    /// It lends the value, and a view of it.
    Lend,
    /// It lends a view, but copies an owner, because the body may use it later.
    /// So the caller has to pass an owner.
    Own,
    /// It copies both, because of what the caller does with the value later.
    Copy,
}

/// Where the caller finds a lane of the result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Lane {
    Returned(usize),
    /// It is empty.
    Nothing(Op),
}

/// What takes the place of an argument that the body took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    Result(usize),
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Interface {
    pub(super) lanes: Vec<Lane>,
    pub(super) results: Vec<Type>,
    pub(super) contract: Contract,
    /// For each argument that is taken.
    pub(super) left: Vec<Left>,
}

/// A call that can use a shared body.
pub(super) struct Call {
    pub(super) steps: Range<usize>,
    pub(super) callee: FunctionId,
    pub(super) passed: Vec<Pass>,
    pub(super) sites: Option<SiteShift>,
    pub(super) interface: Rc<Interface>,
    shared: Rc<Installed>,
}

/// What a call needs to know about a shared body.
struct Installed {
    /// As it was compiled for these steps.
    compiled: Compiled,
    steps: Range<usize>,
    /// The first failure site of its steps, and the range that it returns.
    first: usize,
    returned: Option<Range<usize>>,
}

/// The calls of shared bodies, by the slot of their result.
#[derive(Default)]
pub(super) struct Calls(BTreeMap<usize, Vec<Call>>);

impl Calls {
    /// The largest call that ends at a slot within `range` and is not expanded.
    pub(super) fn at(
        &self,
        end: usize,
        range: &Range<usize>,
        expanded: &[Range<usize>],
    ) -> Option<&Call> {
        let calls = self.0.get(&end)?.iter();
        calls
            .filter(|call| call.steps.start >= range.start && !expanded.contains(&call.steps))
            .max_by_key(|call| call.steps.len())
    }

    fn within(&self, range: &Range<usize>) -> impl Iterator<Item = &Call> {
        let calls = self.0.range(range.start..=range.end);
        let calls = calls.flat_map(|(_, all)| all);
        calls.filter(|call| call.steps.start >= range.start && call.steps != *range)
    }
}

pub(super) struct Context<'a> {
    pub(super) plan: &'a Plan,
    pub(super) steps: &'a [Prepared<'a>],
    pub(super) inputs: &'a [Shape],
    pub(super) uses: &'a uses::Uses,
    pub(super) joined: &'a parts::Joined<'a>,
    pub(super) access: rows::Access,
    pub(super) layouts: &'a layouts::Table,
    pub(super) effects: &'a BTreeSet<Effect>,
    pub(super) types: Option<&'a LinkedTypes>,
}

#[derive(Default)]
pub(super) struct Shared {
    pub(super) calls: Calls,
    pub(super) scope_ends: ScopeEnds,
    /// Steps whose extents a shared body compares, for each of its calls.
    pub(super) checked: BTreeSet<usize>,
    /// The functions that were added.
    bodies: Range<usize>,
}

/// A body that was lowered as the next function of the module.
#[derive(Clone)]
struct Compiled {
    body: Body,
    passed: Vec<Pass>,
    interface: Interface,
    ends: ScopeEnds,
    /// Steps from its first one.
    checked: Vec<usize>,
}

impl<'a> Context<'a> {
    pub(super) fn share(
        &self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Shared, Error> {
        let mut shared = Shared::default();
        #[cfg(test)]
        if EXPAND.get() {
            return Ok(shared);
        }
        let start = module.functions.len();
        let policy = regions::Policy::NATIVE;
        let (none, calls) = (BTreeMap::new(), Calls::default());
        let whole = 0..self.steps.len();
        let groups =
            Lowering::shared(self.plan, self.steps, self.inputs, &none, &calls, &whole).groups();
        let selection = regions::select(self.plan, &policy, |region| self.admit(region, &groups));
        // The smallest first, so that a body can call what is inside it.
        for group in selection.groups.iter().rev() {
            let steps = |at: usize| {
                let Region { body, end, .. } = self.plan.regions[at];
                body..end
            };
            let first = steps(group.body);
            let mut found: Vec<(Compiled, Vec<Range<usize>>)> = vec![];
            for at in std::iter::once(group.body).chain(group.copies.iter().copied()) {
                let own = steps(at);
                if own != first {
                    // The calls inside a copy are where the first body has them.
                    let inner: Vec<_> = shared
                        .calls
                        .within(&first)
                        .filter_map(|call| {
                            let offset = |step: usize| step - first.start + own.start;
                            let steps = offset(call.steps.start)..offset(call.steps.end);
                            self.call(steps, call)
                        })
                        .collect();
                    // What follows this copy can change how they are lowered.
                    for call in inner {
                        let Installed {
                            compiled, steps, ..
                        } = &*call.shared;
                        let own = self.compile(module, contracts, &shared.calls, &call.steps)?;
                        let same = own
                            .is_ok_and(|own| self.same(module, compiled, steps, &own, &call.steps));
                        if same {
                            shared.insert(call);
                        }
                    }
                }
                let compiled = match self.compile(module, contracts, &shared.calls, &own)? {
                    Ok(compiled) => compiled,
                    Err(_) => continue,
                };
                let same = found
                    .iter_mut()
                    .find(|(one, all)| self.same(module, one, &all[0], &compiled, &own));
                match same {
                    Some((_, all)) => all.push(own),
                    None => found.push((compiled, vec![own])),
                }
            }
            for (compiled, all) in found.into_iter().filter(|(_, all)| all.len() > 1) {
                self.install(module, contracts, &mut shared, compiled, &all);
            }
        }
        shared.bodies = start..module.functions.len();
        Ok(shared)
    }

    /// Add a body to the module, and call it for all of these steps.
    fn install(
        &self,
        module: &mut Module,
        contracts: &mut Contracts,
        shared: &mut Shared,
        compiled: Compiled,
        all: &[Range<usize>],
    ) {
        let Compiled {
            mut body,
            passed,
            interface,
            ends,
            checked: _,
        } = compiled.clone();
        let callee = FunctionId(module.functions.len());
        rename(&mut body, |id| if id == OWN { callee } else { id });
        shared
            .scope_ends
            .extend(renamed_ends(ends, |id| if id == OWN { callee } else { id }));
        let installed = Rc::new(Installed {
            first: self.sites(&all[0]).start,
            returned: returned_sites(&body, module.common_sites),
            compiled,
            steps: all[0].clone(),
        });
        module.functions.push(Function {
            name: format!("shared body {}", callee.0),
            signature: self.signature(&passed, interface.results.clone()),
            body: Some(body),
        });
        contracts.insert(callee, interface.contract.clone());
        let first = Call {
            steps: all[0].clone(),
            callee,
            passed,
            sites: None,
            interface: Rc::new(interface),
            shared: installed,
        };
        for steps in all {
            let call = self.call(steps.clone(), &first);
            shared.insert(call.expect("equal bodies read the same lanes"));
        }
    }

    /// The call for these steps, which are a copy of the steps of a known one.
    fn call(&self, steps: Range<usize>, known: &Call) -> Option<Call> {
        let Call {
            steps: _,
            callee,
            passed,
            sites: _,
            interface,
            shared,
        } = known;
        let own = self.lanes(&self.captures(&steps));
        let same = own.len() == passed.len()
            && own.iter().zip(passed).all(|(a, b)| {
                let ty = |pass: &Pass| self.shape(pass.slot).types()[pass.lane];
                a.lane == b.lane
                    && (a.mode == Mode::Scalar) == (b.mode == Mode::Scalar)
                    && (a.mode == Mode::Scalar || matches!(ty(a), Type::Buffer(_)))
            });
        same.then(|| Call {
            callee: *callee,
            passed: own
                .iter()
                .zip(passed)
                .map(|(own, pass)| Pass {
                    mode: pass.mode,
                    join: pass.join,
                    ..*own
                })
                .collect(),
            sites: shared.returned.as_ref().map(|returned| SiteShift {
                from: SiteId(returned.start),
                to: SiteId(returned.start - shared.first + self.sites(&steps).start),
                count: returned.len(),
            }),
            interface: interface.clone(),
            shared: shared.clone(),
            steps,
        })
    }

    fn admit(&self, region: &Region, groups: &[Vec<usize>]) -> Result<(), Reason> {
        let steps = region.body..region.end;
        // A call among loops that join would store the sequences between them.
        let inside = |step: &usize| steps.contains(step);
        let parted = |group: &Vec<usize>| group.iter().any(inside) && !group.iter().all(inside);
        if groups.iter().any(parted) {
            return Err(Reason::Joined);
        }
        for index in steps.clone() {
            let step = &self.plan.steps[index];
            if let Some(effect) = step.op.effect() {
                return Err(Reason::Effect(effect));
            }
            // A pure host step still needs the invocation, and a warning names
            // the line of its step.
            let prepared = &self.steps[index];
            if matches!(
                prepared.op,
                Operation::Effect(_)
                    | Operation::Task(_)
                    | Operation::Argument(_)
                    | Operation::Call { .. }
            ) || prepared.warn.is_some()
                || prepared.meter.is_some()
            {
                return Err(Reason::Step(step.op.name()));
            }
        }
        #[cfg(test)]
        let checked = !MISS_RESOURCES.get();
        #[cfg(not(test))]
        let checked = true;
        let captures = self.captures(&steps);
        let mut crossing = captures.iter().map(|&(slot, _)| slot).chain([steps.end]);
        if checked && crossing.any(|slot| self.resource(slot)) {
            return Err(Reason::Resource);
        }
        // A concatenation around the call reads the parts of its result instead.
        // `select` refuses every other body that a later step reads into.
        if self.joined.unused.contains(&(steps.end - 1)) {
            return Err(Reason::Inside);
        }
        Ok(())
    }

    /// Whether a value holds more than memory.
    fn resource(&self, slot: usize) -> bool {
        let none = LinkedTypes::default();
        self.plan.slots[slot].owns_beyond_memory(self.types.unwrap_or(&none))
    }

    fn shape(&self, slot: usize) -> &'a Shape {
        Lowering::slot_shape(self.inputs, self.steps, slot)
    }

    /// The values from outside that a body reads, and which of their lanes it
    /// gets. Every scalar lane is passed, because a pattern can test a tag that
    /// no step lists.
    fn captures(&self, steps: &Range<usize>) -> Vec<(usize, Vec<bool>)> {
        let block = Block {
            steps: steps.clone(),
            result: steps.end,
        };
        let read = self.uses.reads_in(self.plan, steps);
        // The rule for tasks, so that a body inside a task asks for nothing
        // that the task does not have.
        let mut slots = self.plan.task_captures(&block);
        slots.extend(read.keys().filter(|&&slot| slot <= steps.start));
        // Nothing holds a literal that is written into a concatenation.
        slots.retain(|slot| *slot == 0 || !self.joined.unused.contains(&(slot - 1)));
        let capture = |slot| {
            let lanes = read.get(&slot);
            let types = self.shape(slot).types();
            let lanes = types.iter().enumerate().map(|(lane, ty)| {
                !matches!(ty, Type::Buffer(_)) || lanes.is_some_and(|lanes| lanes[lane])
            });
            (slot, lanes.collect())
        };
        slots.into_iter().map(capture).collect()
    }

    /// The lanes to pass. A buffer that nothing reads later could be taken.
    fn lanes(&self, captures: &[(usize, Vec<bool>)]) -> Vec<Pass> {
        let mut found = vec![];
        for &(slot, ref lanes) in captures {
            let types = self.shape(slot).types();
            for (lane, ty) in types
                .into_iter()
                .enumerate()
                .filter(|&(lane, _)| lanes[lane])
            {
                let mode = match ty {
                    Type::Buffer(_) => Mode::Take,
                    Type::Scalar(_) => Mode::Scalar,
                };
                found.push(Pass {
                    slot,
                    lane,
                    mode,
                    join: None,
                });
            }
        }
        found
    }

    fn signature(&self, passed: &[Pass], results: Vec<Type>) -> Signature {
        let types = passed.iter().map(|p| self.shape(p.slot).types()[p.lane]);
        Signature {
            params: types.collect(),
            results,
            effects: self.effects.clone(),
            can_fail: true,
        }
    }

    /// The failure sites that were prepared for these steps.
    fn sites(&self, steps: &Range<usize>) -> Range<usize> {
        self.steps[steps.start].sites.start..self.steps[steps.end - 1].sites.end
    }

    /// Lower a body as the next function, and take it out of the module again.
    fn compile(
        &self,
        module: &mut Module,
        contracts: &Contracts,
        calls: &Calls,
        steps: &Range<usize>,
    ) -> Result<Result<Compiled, Reason>, Error> {
        let captures = self.captures(steps);
        let mut passed = self.lanes(&captures);
        let [_, after] = self.uses.around(self.plan, steps);
        for pass in passed.iter_mut().filter(|pass| pass.mode != Mode::Scalar) {
            let shape = |slot| self.shape(slot);
            let Pass { slot, lane, .. } = *pass;
            let viewed = self.uses.only_viewed(self.plan, &shape, slot, lane, after);
            pass.join = Some(if viewed { Joins::Lend } else { Joins::Copy });
            if self.uses.read_after(slot, lane, after) {
                pass.mode = Mode::Keep;
            }
        }
        loop {
            let compiled = self.lower(module, contracts, calls, steps, &captures, &passed)?;
            let body = match &compiled {
                Ok(compiled) => &compiled.body,
                Err(_) => return Ok(compiled),
            };
            // What the body only reads stays with the caller.
            let used = consumed(body, contracts);
            let mut changed = false;
            for (pass, value) in passed.iter_mut().zip(&body.blocks[0].params) {
                if pass.mode == Mode::Take && !used.contains(value) {
                    pass.mode = Mode::Borrow;
                    changed = true;
                }
            }
            if !changed {
                return Ok(compiled);
            }
        }
    }

    fn lower(
        &self,
        module: &mut Module,
        contracts: &Contracts,
        calls: &Calls,
        steps: &Range<usize>,
        captures: &[(usize, Vec<bool>)],
        passed: &[Pass],
    ) -> Result<Result<Compiled, Reason>, Error> {
        let metadata = self.steps[steps.end - 1].metadata.clone();
        let none = BTreeMap::new();
        let mut absent = vec![];
        let mut used = passed.to_vec();
        let mut done = Err(Reason::Inside);
        let function = module.declare("a body to share", self.signature(passed, vec![]))?;
        module.define(function, metadata.clone(), |builder| {
            let mut lowering =
                Lowering::shared(self.plan, self.steps, self.inputs, &none, calls, steps);
            lowering.enable_rows(self.access, self.layouts, contracts, Some(self.uses));
            let start = builder.entry();
            let params = builder.params(start)?.to_vec();
            lowering.accept(builder, passed, &params);
            let mut rest = params.iter().copied();
            for (slot, lanes) in captures {
                let mut values = vec![];
                for (ty, passed) in self.shape(*slot).types().iter().zip(lanes) {
                    values.push(if *passed {
                        rest.next().expect("one parameter for each lane")
                    } else {
                        let value = builder.emit(start, Op::EmptyOwner(*ty), metadata.clone())?[0];
                        absent.push(value);
                        value
                    });
                }
                lowering.define(builder, *slot, values);
            }
            let end = lowering.region_steps(builder, start, steps.clone())?;
            // The mode of a passed argument is settled by the caller of this.
            let result = lowering.interface(builder, passed, &params, steps.end);
            // The results follow from the body, so its signature comes later.
            builder.terminate(end, Terminator::Return(vec![]), metadata.clone())?;
            done = result.map(|(mut interface, values)| {
                let Contract {
                    params: modes,
                    results,
                } = &mut interface.contract;
                for (mode, pass) in modes.iter_mut().zip(passed) {
                    if self.resource(pass.slot) {
                        *mode = Param::Resource;
                    }
                }
                if self.resource(steps.end) {
                    results.fill(ResultMode::Resource);
                }
                let ends = lowering.scope_ends();
                let [asked, held] = lowering.asked();
                for (pass, param) in used.iter_mut().zip(&params) {
                    if pass.mode == Mode::Take || !asked.contains(param) {
                        pass.join = None;
                    } else if held.contains(param) {
                        pass.join = Some(Joins::Own);
                    }
                }
                let checked = lowering.written().1.into_iter();
                let checked = checked.map(|step| step - steps.start).collect();
                (interface, ends, checked, (end, values))
            });
            Ok(())
        })?;
        let mut body = module
            .functions
            .pop()
            .and_then(|f| f.body)
            .expect("defined");
        Ok(
            done.and_then(|(interface, mut ends, checked, (end, values))| {
                let exit = body.blocks[end.1].exit.as_mut().expect("a return");
                exit.term = Terminator::Return(values);
                if take_out(&mut body, &absent) {
                    return Err(Reason::Inside);
                }
                // Every number stands for a value that has a definition.
                let number = |value: &mut ValueId| {
                    value.1 -= absent.iter().filter(|gone| gone.1 < value.1).count();
                };
                for block in &mut body.blocks {
                    copy::remap(block, number, |_| ());
                }
                ends.values_mut().flatten().for_each(number);
                let mut at = 0;
                body.value_types.retain(|_| {
                    at += 1;
                    !absent.iter().any(|gone| gone.1 == at - 1)
                });
                // Bodies are compared before they have a number.
                let own = |id| if id == function { OWN } else { id };
                rename(&mut body, own);
                Ok(Compiled {
                    body,
                    passed: used,
                    interface,
                    ends: renamed_ends(ends, own),
                    checked,
                })
            }),
        )
    }

    /// Whether two bodies were lowered to the same function, apart from their
    /// place and the failure sites that a call renames.
    fn same(
        &self,
        module: &Module,
        one: &Compiled,
        steps: &Range<usize>,
        other: &Compiled,
        copy: &Range<usize>,
    ) -> bool {
        let pass = |a: &Pass, b: &Pass| (a.lane, a.mode, a.join) == (b.lane, b.mode, b.join);
        let [from, to] = [self.sites(steps), self.sites(copy)];
        // A contract reports the failures inside it in its own way.
        let meaning =
            |a: usize, b: usize| module.failure_sites[a].same_meaning(&module.failure_sites[b]);
        from.len() == to.len()
            && from.clone().zip(to.clone()).all(|(a, b)| meaning(a, b))
            && one.passed.len() == other.passed.len()
            && one
                .passed
                .iter()
                .zip(&other.passed)
                .all(|(a, b)| pass(a, b))
            && one.interface == other.interface
            && one.ends == other.ends
            && one.checked == other.checked
            && same_code(&one.body, &other.body, &from, &to, module.common_sites)
    }
}

impl Shared {
    fn insert(&mut self, call: Call) {
        let checked = call.shared.compiled.checked.iter();
        self.checked
            .extend(checked.map(|step| step + call.steps.start));
        self.calls.0.entry(call.steps.end).or_default().push(call);
    }

    /// Remove the shared bodies that every call had to expand.
    pub(super) fn prune(
        &self,
        module: &mut Module,
        contracts: &mut Contracts,
        ends: &mut ScopeEnds,
    ) {
        let mut unused = vec![];
        for at in self.bodies.clone().rev() {
            let calls = |body: &Body| {
                let terms = body.blocks.iter().filter_map(|block| block.exit.as_ref());
                terms
                    .filter(|exit| matches!(exit.term, Terminator::TryCall { callee, .. } if callee.0 == at))
                    .count()
            };
            let live = module.functions.iter().enumerate();
            let live = live.filter(|(caller, _)| !unused.contains(caller));
            let count: usize = live.filter_map(|(_, f)| f.body.as_ref()).map(calls).sum();
            if count == 0 {
                unused.push(at);
            }
        }
        let Some(&least) = unused.last() else {
            return;
        };
        let moved = |id: FunctionId| {
            if id.0 < least {
                return id;
            }
            FunctionId(id.0 - unused.iter().filter(|&&at| at < id.0).count())
        };
        for &at in &unused {
            module.functions.remove(at);
            contracts.remove(&FunctionId(at));
            ends.retain(|block, _| block.0.0 != at);
        }
        for function in &mut module.functions {
            if let Some(body) = &mut function.body {
                rename(body, moved);
            }
        }
        *contracts = std::mem::take(contracts)
            .into_iter()
            .map(|(id, contract)| (moved(id), contract))
            .collect();
        *ends = renamed_ends(std::mem::take(ends), moved);
    }
}

fn renamed_ends(ends: ScopeEnds, name: impl Fn(FunctionId) -> FunctionId) -> ScopeEnds {
    let ends = ends.into_iter().map(|(mut block, mut values)| {
        block.0 = name(block.0);
        values.iter_mut().for_each(|value| value.0 = name(value.0));
        (block, values)
    });
    ends.collect()
}

/// Rename the functions that a body belongs to and calls.
fn rename(body: &mut Body, name: impl Fn(FunctionId) -> FunctionId) {
    for block in &mut body.blocks {
        copy::remap(
            block,
            |value| value.0 = name(value.0),
            |target| target.0 = name(target.0),
        );
        for instruction in &mut block.instructions {
            if let Op::Call(callee, _) = &mut instruction.op {
                *callee = name(*callee);
            }
        }
        if let Some(exit) = &mut block.exit
            && let Terminator::TryCall { callee, .. } = &mut exit.term
        {
            *callee = name(*callee);
        }
    }
}

/// The least range that holds the failure sites that a body returns, other than
/// the common sites of the module.
fn returned_sites(body: &Body, common: usize) -> Option<Range<usize>> {
    let sites = body.blocks.iter().filter_map(|block| {
        let term = &block.exit.as_ref().expect("a complete block").term;
        match term {
            Terminator::TryCall { sites, .. } => sites.map(SiteShift::target),
            term => {
                let own = term.failure().filter(|(site, _)| site.0 >= common);
                own.map(|(site, _)| site.0..site.0 + 1)
            }
        }
    });
    sites.reduce(|all, one| all.start.min(one.start)..all.end.max(one.end))
}

/// The values that a body uses up: a call takes them, or an edge moves them.
fn consumed(body: &Body, contracts: &Contracts) -> BTreeSet<ValueId> {
    let mut found = BTreeSet::new();
    let mut call = |callee: &FunctionId, args: &[ValueId]| {
        let params = contracts.get(callee).into_iter().flat_map(|c| &c.params);
        let taken = args.iter().zip(params);
        let taken = taken.filter(|(_, mode)| matches!(mode, Param::Take(_) | Param::Write));
        found.extend(taken.map(|(&arg, _)| arg));
    };
    let mut moved = vec![];
    for block in &body.blocks {
        for instruction in &block.instructions {
            if let Op::Call(callee, args) = &instruction.op {
                call(callee, args);
            }
        }
        let term = &block.exit.as_ref().expect("a complete block").term;
        if let Terminator::TryCall { callee, args, .. } = term {
            call(callee, args);
        }
        moved.extend(term.edges().flat_map(|edge| &edge.args).copied());
    }
    found.extend(moved);
    found
}

/// Remove the stand-ins for lanes that a body does not get. Returns whether
/// anything reads one.
fn take_out(body: &mut Body, absent: &[ValueId]) -> bool {
    let mut read = false;
    let mut check = |value: &mut ValueId| read |= absent.contains(value);
    for block in &mut body.blocks {
        for instruction in &mut block.instructions {
            copy::operands(&mut instruction.op, &mut check);
        }
        let term = &mut block.exit.as_mut().expect("a complete block").term;
        copy::reads(term, &mut check);
        copy::edges(term, |edge| edge.args.iter_mut().for_each(&mut check));
    }
    let entry = &mut body.blocks[0].instructions;
    entry.retain(|instruction| !instruction.results.iter().any(|v| absent.contains(v)));
    read
}

/// Whether the code is the same if the sites `to` of the copy are the sites
/// `from` of the body. The first `common` sites are the same in both.
fn same_code(
    body: &Body,
    copy: &Body,
    from: &Range<usize>,
    to: &Range<usize>,
    common: usize,
) -> bool {
    if body.value_types != copy.value_types || body.blocks.len() != copy.blocks.len() {
        return false;
    }
    body.blocks.iter().zip(&copy.blocks).all(|(one, other)| {
        let one_exit = one.exit.as_ref().expect("a complete block");
        let exit = other.exit.as_ref().expect("a complete block");
        let mut term = exit.term.clone();
        let site = match &mut term {
            Terminator::Fail { site, .. }
            | Terminator::FailLanes { site, .. }
            | Terminator::Unwind { site, .. } => Some(site),
            Terminator::TryCall { sites, .. } => sites.as_mut().map(|sites| &mut sites.to),
            Terminator::Jump(_)
            | Terminator::Branch(..)
            | Terminator::Return(_)
            | Terminator::Resume => None,
        };
        let known = site.is_none_or(|site| {
            let inside = to.contains(&site.0);
            if inside {
                site.0 = site.0 - to.start + from.start;
            }
            // The lowering never gets past this today: a step fails only at the
            // sites that were prepared for it, and `admit` refuses a body with a
            // loop that joins one outside. A call could not rename another site.
            inside || site.0 < common
        });
        let reason = |one: &Metadata, other: &Metadata| one.reason == other.reason;
        known
            && one.params == other.params
            && one_exit.term == term
            && reason(&one_exit.metadata, &exit.metadata)
            && reason(&one.metadata, &other.metadata)
            && one.instructions.len() == other.instructions.len()
            && one
                .instructions
                .iter()
                .zip(&other.instructions)
                .all(|(a, b)| {
                    a.op == b.op && a.results == b.results && reason(&a.metadata, &b.metadata)
                })
    })
}

#[cfg(test)]
mod tests;
