//! A helper over numeric arrays as one function that value code calls.
//!
//! No driver runs. The function computes the shapes, allocates each result as
//! an owner of its own and lends it to the kernel that fills it, in the order
//! of the plan and with the checks that the packaged launcher makes. The
//! kernels are those of an array program. All of it is code that the storage
//! verifier sees, so nothing here has to be trusted.
//!
//! Every call names its own place in a failure. The function returns its own
//! failure sites, and a call renames them to copies that [`Helper::sites`]
//! makes for it.
use super::*;
use crate::array_view::LIMIT;
use crate::native_ssa::{
    Compare, Constant, Edge, FailureSite, FunctionId, HOLE, Metadata, Module, Op as Code, Origin,
    Scalar, SiteId, SiteShift, Terminator, Type, ValueId,
    builder::Builder,
    storage::{Contract, Param, ResultMode, cleanup::ScopeEnds},
};
use std::ops::Range;

/// Ends the message of a site whose lane is the index of an item.
const AT_INDEX: &str = " at logical index";
const REFUSED: &str = "host allocator refused native array storage";

/// Runtime functions for the arrays of a helper.
#[derive(Clone, Copy)]
pub(in crate::composite) struct Storage {
    /// Zeroed cells: `(count) → (owner, refused)`.
    pub(in crate::composite) allocate: FunctionId,
    pub(in crate::composite) outside: Outside,
    /// The fast product, if the helper has one. It returns whether it proved
    /// that nothing fails; if not, the ordered kernel runs.
    pub(in crate::composite) product: Option<FunctionId>,
}

/// How value code stores the arrays.
#[derive(Clone, Copy)]
pub(in crate::composite) enum Outside {
    /// As the words that kernels take. `copy` makes an independent owner:
    /// `(words) → (owner, refused)`.
    Words { copy: FunctionId },
    /// In rows. `cells` copies them out, `(rows) → (cells, refused)`, and
    /// `rows` back, `(cells, descriptor, entry) → (rows, refused)`.
    Rows { cells: FunctionId, rows: FunctionId },
}

#[derive(Clone)]
pub(in crate::composite) struct Helper {
    pub(in crate::composite) function: FunctionId,
    /// The types of the lanes of the result, in order. Each buffer is an owner.
    pub(in crate::composite) results: Vec<Type>,
    /// Whether the descriptor and the entry of the rows follow the arguments.
    pub(in crate::composite) rows: bool,
    /// The sites that a call can return, and the failure that each reports.
    returned: Range<usize>,
    failures: Vec<ExecutionFailure>,
    /// Where each array is released that nothing reads any more.
    pub(in crate::composite) ends: ScopeEnds,
}

impl Helper {
    /// Copies of the sites for one call, named after it.
    pub(in crate::composite) fn sites(
        &self,
        module: &mut Module,
        callee: &super::super::ArrayCall,
        caller: Option<&Linked>,
        line: usize,
        invocation: Option<&crate::SourceSpan>,
        outer: Option<&crate::SourceSpan>,
    ) -> Result<Option<SiteShift>, ExecutionFailure> {
        let to = SiteId(module.failure_sites.len());
        for (at, failure) in self.returned.clone().zip(&self.failures) {
            let failure =
                callee.at_call(failure.clone(), line, invocation.cloned(), outer.cloned());
            let failure = match caller {
                Some(linked) => linked.execution_failure(failure),
                None => failure,
            };
            let origin = module.add_origin(failure_origin(&failure));
            let mut site = FailureSite {
                origin: Some(origin),
                ..module.failure_sites[at].clone()
            };
            // A step says its own line, and its operation if lengths differ.
            if callee.operation().is_some() {
                site.message = failure.message.lines().next().map(Into::into);
                site.operation = failure.operation.unwrap_or_default();
            }
            module.add_failure_site(site).map_err(invalid_ssa)?;
        }
        Ok((!self.returned.is_empty()).then(|| SiteShift {
            from: SiteId(self.returned.start),
            to,
            count: self.returned.len(),
        }))
    }
}

/// How the caller of a plain kernel finds the extents of its result.
enum Form {
    Number,
    /// The axis, and whether the kernel also takes the extents of the result.
    SumAxis(usize, bool),
    Matmul(SiteId),
    Swap([usize; 2]),
    /// The axis, its half-open range, and the site of a range outside of it.
    Slice(usize, [usize; 2], SiteId),
    /// One site for each trailing axis, from the last.
    Broadcast(Vec<SiteId>),
    Same,
}

enum Next {
    Argument(usize),
    Flatten(usize),
    /// The same cells with other extents.
    Reshape {
        source: usize,
        axes: Vec<ViewAxis>,
        limit: SiteId,
        /// The axis to infer: another one is zero, or the rest does not divide.
        infer: [SiteId; 2],
        count: SiteId,
    },
    Literal(Constant),
    Length(usize),
    Plain {
        kernel: FunctionId,
        operands: Vec<usize>,
        form: Form,
        limit: SiteId,
        refused: SiteId,
    },
    Layout {
        kernel: FunctionId,
        operands: Vec<usize>,
        layout: Layout<'static>,
        /// One site for each check, then one for the sizes of the buffers.
        checks: Vec<SiteId>,
        limit: SiteId,
        refused: SiteId,
    },
}

struct Step {
    /// Extents that have to agree before the step.
    guards: Vec<([calls::Extent; 2], SiteId)>,
    next: Option<Next>,
    metadata: Metadata,
}

impl Next {
    /// The slots whose numbers it reads.
    fn operands(&self) -> &[usize] {
        match self {
            Self::Plain { operands, .. } | Self::Layout { operands, .. } => operands,
            _ => &[],
        }
    }
}

/// An array that the function owns: the step that made it, or `None` for the
/// first argument, and which of its buffers.
type Made = (Option<usize>, usize);

/// The array in each slot, and the last step that reads each. What is returned
/// is not in the second.
fn last_reads(steps: &[Step], results: &[usize]) -> BTreeMap<usize, Vec<Made>> {
    let mut slots: Vec<Made> = vec![(None, 0)];
    let mut last: BTreeMap<Made, usize> = BTreeMap::from([((None, 0), 0)]);
    for (index, step) in steps.iter().enumerate() {
        let Some(next) = &step.next else { break };
        for &slot in next.operands() {
            last.insert(slots[slot], index);
        }
        let made = match next {
            Next::Flatten(slot) | Next::Reshape { source: slot, .. } => slots[*slot],
            // The number is read out of its buffer at once.
            Next::Layout { layout, .. } if layout.buffers[0].is_empty() => {
                (Some(index), usize::MAX)
            }
            _ => (Some(index), 0),
        };
        if let Next::Layout { layout, .. } = next {
            for buffer in 0..layout.buffers.len() {
                last.insert((Some(index), buffer), index);
            }
        }
        last.entry(made).or_insert(index);
        slots.push(made);
    }
    for &slot in results {
        last.remove(&slots[slot]);
    }
    let mut ends: BTreeMap<usize, Vec<Made>> = BTreeMap::new();
    for (made, index) in last {
        ends.entry(index).or_default().push(made);
    }
    ends
}

/// What an extent of an argument has to equal.
#[derive(Clone, Copy)]
enum Known {
    Fixed(usize),
    Axis(usize, usize),
}

struct Bind {
    argument: usize,
    axis: usize,
    known: Known,
    site: SiteId,
}

/// The failure sites of the function, with what each reports.
struct Sites<'m> {
    module: &'m mut Module,
    known: BTreeMap<usize, ExecutionFailure>,
}

impl Sites<'_> {
    /// Give a site the diagnostic of the interpreter.
    fn set(&mut self, site: SiteId, failure: ExecutionFailure) {
        let known = &mut self.module.failure_sites[site.0];
        known.class = failure.class;
        known.operation = failure.operation.clone().unwrap_or_default();
        // The launcher adds the lines about the declaration and the call.
        known.message = failure.message.lines().next().map(Into::into);
        self.known.insert(site.0, failure);
    }

    fn add(&mut self, failure: ExecutionFailure) -> Result<SiteId, ExecutionFailure> {
        let origin = self.module.add_origin(Origin::default());
        let site = FailureSite {
            class: failure.class,
            operation: String::new(),
            message: None,
            origin: Some(origin),
        };
        let site = self.module.add_failure_site(site).map_err(invalid_ssa)?;
        self.set(site, failure);
        Ok(site)
    }
}

pub(in crate::composite) fn compile(
    callee: &super::super::ArrayCall,
    storage: Storage,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Helper, ExecutionFailure> {
    let (plan, linked) = callee.parts();
    let mut entry = NativeArray::for_call(plan, linked);
    // The kernels join the program of the caller.
    std::mem::swap(&mut entry.module, module);
    std::mem::swap(&mut entry.storage, contracts);
    let helper = entry.helper(plan, linked, callee.name(), storage);
    std::mem::swap(&mut entry.module, module);
    std::mem::swap(&mut entry.storage, contracts);
    let mut helper = helper?;
    // A step names its own operation, and each call adds its line.
    if callee.operation().is_some() {
        for (site, failure) in helper.returned.clone().zip(&mut helper.failures) {
            callee.name_failure(failure);
            let site = &mut module.failure_sites[site];
            site.message = failure.message.lines().next().map(Into::into);
            site.operation = failure.operation.clone().unwrap_or_default();
        }
    }
    Ok(helper)
}

impl<'a> NativeArray<'a> {
    fn for_call(plan: &'a Plan, linked: &'a Linked) -> Self {
        let element = match plan.precision() {
            ArrayPrecision::Int64 => Scalar::I64,
            ArrayPrecision::Float32 => Scalar::F32,
            ArrayPrecision::Float64 => Scalar::F64,
        };
        Self {
            source: Source::Ranked(plan),
            linked: Some(linked),
            module: Module::default(),
            element,
            steps: Vec::new(),
            result: 0,
            fields: Vec::new(),
            around: None,
            contracts: Vec::new(),
            storage: Contracts::new(),
            kernels: shared::Kernels::default(),
            prefix: String::new(),
        }
    }

    fn helper(
        &mut self,
        plan: &'a Plan,
        linked: &'a Linked,
        name: &str,
        storage: Storage,
    ) -> Result<Helper, ExecutionFailure> {
        let first = self.module.failure_sites.len();
        // Two helpers can have one name, and one helper two functions.
        self.prefix = format!("array{}_", self.module.functions.len());
        let refuse = |why: String| {
            let mut failure = unsupported(
                "array_call",
                format!("native builds cannot call '{name}': {why}"),
            );
            failure.declaration = plan.signature.clone().map(Box::new);
            linked.execution_failure(failure)
        };
        if plan.inputs.iter().any(|input| input.range.is_some()) {
            return Err(refuse("an array of its signature bounds its items".into()));
        }
        let shapes = plan.inputs.iter().map(|input| &input.shape);
        if shapes.chain(&plan.slots).any(|shape| shape.len() > 8) {
            return Err(refuse("native arrays require rank at most eight".into()));
        }
        let mut known = BTreeMap::new();
        let binds = self.binds(plan, linked, name, &mut known)?;
        let mut steps = Vec::with_capacity(plan.steps.len() + 1);
        for (index, step) in plan.execution_boundaries() {
            let mut guards = Vec::new();
            for guard in plan.guards.get(&index).into_iter().flatten() {
                let failure = guard.failure(&HOLE.to_string(), &HOLE.to_string());
                let failure = linked.remap_execution_failure(failure);
                guards.push((guard.extents(), self.site_for(&mut known, failure)?));
            }
            let metadata = Metadata {
                origin: Some(match step {
                    Some(_) => {
                        let origin = self.origin(index);
                        self.module.add_origin(origin)
                    }
                    None => self.module.add_origin(Origin::default()),
                }),
                reason: None,
            };
            let next = match step {
                Some(_) => Some(self.next(plan, linked, index, &mut known)?),
                None => None,
            };
            steps.push(Step {
                guards,
                next,
                metadata,
            });
        }
        self.function(plan, linked, name, storage, first, known, &binds, &steps)
    }

    fn site_for(
        &mut self,
        known: &mut BTreeMap<usize, ExecutionFailure>,
        failure: ExecutionFailure,
    ) -> Result<SiteId, ExecutionFailure> {
        let mut sites = Sites {
            module: &mut self.module,
            known: std::mem::take(known),
        };
        let site = sites.add(failure);
        *known = sites.known;
        site
    }

    /// The arguments give the extents their names, from left to right.
    fn binds(
        &mut self,
        plan: &Plan,
        linked: &Linked,
        name: &str,
        known: &mut BTreeMap<usize, ExecutionFailure>,
    ) -> Result<Vec<Bind>, ExecutionFailure> {
        let mut names: Vec<(&str, Known)> = Vec::new();
        let mut binds = Vec::new();
        for (argument, input) in plan.inputs.iter().enumerate() {
            for (axis, symbol) in input.shape.iter().enumerate() {
                let extent = match symbol.parse() {
                    Ok(extent) => Known::Fixed(extent),
                    Err(_) => match names.iter().find(|(known, _)| known == symbol) {
                        Some(&(_, at)) => at,
                        None => {
                            names.push((symbol, Known::Axis(argument, axis)));
                            continue;
                        }
                    },
                };
                let expected = match extent {
                    Known::Fixed(extent) => extent.to_string(),
                    Known::Axis(..) => HOLE.to_string(),
                };
                let failure = plan.input_failure(
                    "array_call_shape",
                    TensorFailure::precondition(format!(
                        "array crossing to {name}: argument {} axis {axis} expects {symbol}={expected}, got {HOLE}",
                        argument + 1,
                    )),
                );
                let failure = linked.remap_execution_failure(failure);
                binds.push(Bind {
                    argument,
                    axis,
                    known: extent,
                    site: self.site_for(known, failure)?,
                });
            }
        }
        Ok(binds)
    }

    /// Lower one step to a kernel, and name the failures of both.
    fn next(
        &mut self,
        plan: &'a Plan,
        linked: &Linked,
        index: usize,
        known: &mut BTreeMap<usize, ExecutionFailure>,
    ) -> Result<Next, ExecutionFailure> {
        let step = &plan.steps[index];
        let failure = |error: TensorFailure| linked.remap_execution_failure(step.failure(error));
        let refused = || {
            let mut refused = failure(TensorFailure::precondition(REFUSED));
            refused.class = FailureClass::HostAbort;
            refused.message = REFUSED.into();
            refused
        };
        match step.op {
            Argument(argument) => return Ok(Next::Argument(argument)),
            Flatten => return Ok(Next::Flatten(step.src)),
            Reshape(ref axes) => {
                let axes = axes
                    .iter()
                    .map(|axis| reshape::bind_axis(plan, step, index, axis))
                    .map(|axis| axis.filter(known_here))
                    .collect::<Option<Vec<_>>>()
                    .filter(|_| !plan.slots[step.src].is_empty())
                    .ok_or_else(|| {
                        self.refuse(
                            index,
                            "reshape needs an array, and lengths that its arguments have",
                        )
                    })?;
                let mut site = |error| self.site_for(known, failure(error));
                return Ok(Next::Reshape {
                    source: step.src,
                    axes,
                    limit: site(TensorFailure::Limit(0))?,
                    infer: [
                        site(TensorFailure::bounds(
                            "ambiguous reshape with zero divisor: cannot infer reshape dimension",
                        ))?,
                        site(TensorFailure::bounds(
                            "cannot infer reshape dimension: requires exact divisibility",
                        ))?,
                    ],
                    count: site(array_view::ViewError::ReshapeLength.into())?,
                });
            }
            MapInput { .. } | Map { .. } => {
                let (name, declaration, call) = self.site(index);
                let why =
                    format!("native builds cannot call a helper that uses '{name}' yet (bn-1xv0o)");
                let mut refusal = unsupported(name, why);
                refusal.declaration = declaration.map(Box::new);
                refusal.call = call.map(Box::new);
                return Err(self.remap(refusal));
            }
            Length => return Ok(Next::Length(step.src)),
            _ => {}
        }
        // Each step has kernels of its own, because a site names its line.
        self.kernels = shared::Kernels::default();
        let functions = self.module.functions.len();
        let before = self.steps.len();
        let sites = self.module.failure_sites.len();
        let layout = self.forward_layout(plan, index)?;
        if layout {
            let action = self.steps.pop().expect("a lowered step");
            self.steps.truncate(before);
            let stage = match action {
                StepAction::Layout(stage) => stage,
                _ => unreachable!("a layout step"),
            };
            for (site, failure) in stage.failures {
                self.name_site(known, site, failure);
            }
            for &site in &stage.bounds {
                let message = self.module.failure_sites[site.0].message.clone();
                self.name_site(
                    known,
                    site,
                    internal(failure(TensorFailure::bounds("")), message),
                );
            }
            // The interpreter has no failure for the rest, and no kernel returns it.
            for site in sites..self.module.failure_sites.len() {
                if self.module.failure_sites[site].message.is_none() {
                    let message = Some("unexpected failure of a native array kernel".into());
                    self.name_site(
                        known,
                        SiteId(site),
                        internal(failure(TensorFailure::bounds("")), message),
                    );
                }
            }
            let mut checks = Vec::new();
            for check in &stage.layout.checks {
                let error = match check {
                    Check::Nonempty(_, detail) => TensorFailure::bounds(*detail),
                    _ => TensorFailure::Limit(0),
                };
                checks.push(self.site_for(known, failure(error))?);
            }
            self.without_lanes(functions, None);
            return Ok(Next::Layout {
                kernel: stage.function,
                operands: stage.operands,
                layout: stage.layout,
                checks,
                limit: self.site_for(known, failure(TensorFailure::Limit(0)))?,
                refused: self.site_for(known, refused())?,
            });
        }
        let (kernel, operands) =
            ranked_kernel(plan, index, self.element).map_err(|why| self.refuse(index, why))?;
        if let Kernel::Literal(value) = kernel {
            return Ok(Next::Literal(value));
        }
        let kernel = match kernel {
            // The message has a hole for each index.
            Kernel::SumAxis { axis, .. } if self.names_results(kernel) => {
                let rank = plan.slots[step.src].len() - 1;
                let places = if rank > 1 { rank } else { 0 };
                Kernel::SumAxis { axis, places }
            }
            _ => kernel,
        };
        let scalar_sum = matches!(kernel, Kernel::Sum) && plan.slots[step.src].is_empty();
        let stage = self.stage(index, kernel, operands, scalar_sum, "")?;
        let mut indexed = None;
        for (site, accumulation) in [
            (stage.sites.arithmetic, false),
            (stage.sites.accumulation, true),
        ] {
            let Some(site) = site else { continue };
            let mut failure = self.arithmetic_failure(index, kernel, 0, accumulation, &[]);
            let first = format!("{AT_INDEX} 0");
            if let Some(message) = failure
                .message
                .lines()
                .next()
                .and_then(|line| line.strip_suffix(&first))
            {
                failure.message = format!("{message}{AT_INDEX}");
                indexed = Some(site);
            }
            if let Kernel::SumAxis { places, .. } = kernel
                && self.names_results(kernel)
            {
                let message = failure.message.lines().next().unwrap_or_default();
                let words = message.strip_suffix('0').expect("the first result");
                let place = match places {
                    0 => HOLE.to_string(),
                    rank => format!("[{}]", vec![HOLE.to_string(); rank].join(", ")),
                };
                failure.message = format!("{words}{place}");
                indexed = Some(site);
            }
            self.name_site(known, site, failure);
        }
        if let Some(site) = stage.sites.bounds {
            let message = self.module.failure_sites[site.0].message.clone();
            self.name_site(
                known,
                site,
                internal(failure(TensorFailure::bounds("")), message),
            );
        }
        self.without_lanes(functions, indexed);
        let contract = plain_contract(&self.module, stage.function, kernel);
        self.storage.insert(stage.function, contract);
        let form = match kernel {
            Kernel::Sum
            | Kernel::Binary { rank: 0, .. }
            | Kernel::Exp { rank: 0 }
            | Kernel::Abs { rank: 0 }
            | Kernel::Sqrt { rank: 0 } => Form::Number,
            Kernel::Exp { .. } | Kernel::Abs { .. } | Kernel::Sign | Kernel::Sqrt { .. } => {
                Form::Same
            }
            Kernel::SumAxis { axis, places } => Form::SumAxis(axis, places > 0),
            Kernel::SwapAxes { axes, .. } => Form::Swap(axes),
            Kernel::Slice { axis, range, .. } => {
                let outside = failure(array_view::ViewError::Slice.into());
                Form::Slice(axis, range, self.site_for(known, outside)?)
            }
            Kernel::Matmul => Form::Matmul(self.site_for(
                known,
                failure(TensorFailure::bounds("matmul dimension mismatch")),
            )?),
            Kernel::Binary { rank, .. } => {
                let mut sites = Vec::new();
                for trailing in 1..=rank {
                    let error = TensorFailure::bounds(format!(
                        "broadcast mismatch at trailing axis {trailing}: {HOLE} and {HOLE} are unequal and neither is 1"
                    ));
                    sites.push(self.site_for(known, failure(error))?);
                }
                Form::Broadcast(sites)
            }
            Kernel::Literal(_) | Kernel::Length | Kernel::Positive => {
                return Err(self.refuse(index, "outside the native array subset"));
            }
        };
        Ok(Next::Plain {
            kernel: stage.function,
            operands: stage.operands,
            form,
            limit: self.site_for(known, failure(TensorFailure::Limit(0)))?,
            refused: self.site_for(known, refused())?,
        })
    }

    fn name_site(
        &mut self,
        known: &mut BTreeMap<usize, ExecutionFailure>,
        site: SiteId,
        failure: ExecutionFailure,
    ) {
        let mut sites = Sites {
            module: &mut self.module,
            known: std::mem::take(known),
        };
        sites.set(site, failure);
        *known = sites.known;
    }

    /// Value code reports exactly the numbers that a message names, so drop
    /// the index that kernels pass to the launcher for its own checks.
    fn without_lanes(&mut self, from: usize, indexed: Option<SiteId>) {
        for function in &mut self.module.functions[from..] {
            for block in function.body.iter_mut().flat_map(|body| &mut body.blocks) {
                if let Some(exit) = &mut block.exit
                    && let Terminator::Fail { site, lane } = &mut exit.term
                    && Some(*site) != indexed
                {
                    *lane = None;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn function(
        &mut self,
        plan: &Plan,
        linked: &Linked,
        name: &str,
        storage: Storage,
        first: usize,
        known: BTreeMap<usize, ExecutionFailure>,
        binds: &[Bind],
        steps: &[Step],
    ) -> Result<Helper, ExecutionFailure> {
        let element = self.element;
        let rows = matches!(storage.outside, Outside::Rows { .. });
        let outside = if rows {
            Type::ROWS
        } else {
            Type::Buffer(element)
        };
        let mut params = Vec::new();
        let mut modes = Vec::new();
        for input in &plan.inputs {
            params.push(outside);
            modes.push(Param::Read);
            // A vector carries its length in the lane of its cells.
            let extents = if input.shape.len() > 1 {
                input.shape.len()
            } else {
                0
            };
            params.extend(vec![Type::I64; extents]);
            modes.extend(vec![Param::Scalar; extents]);
        }
        if rows {
            params.extend([Type::TEXT, Type::I64]);
            modes.extend([Param::Read, Param::Scalar]);
        }
        let mut slots = Vec::new();
        let _: Result<_, std::convert::Infallible> = plan.result_layout.try_map(&mut |&slot| {
            slots.push(slot);
            Ok(())
        });
        let mut results = Vec::new();
        let mut returns = Vec::new();
        for &slot in &slots {
            let rank = plan.slots[slot].len();
            if rank == 0 {
                results.push(Type::Scalar(element));
                returns.push(ResultMode::Scalar);
                continue;
            }
            results.push(outside);
            returns.push(crate::native_ssa::rows::OWNED);
            let extents = if rank > 1 { rank } else { 0 };
            results.extend(vec![Type::I64; extents]);
            returns.extend(vec![ResultMode::Scalar; extents]);
        }
        let function = self
            .module
            .declare(
                format!("{}{name}", self.prefix),
                ssa::Signature {
                    params,
                    results: results.clone(),
                    effects: [
                        ssa::Effect::ReadMemory,
                        ssa::Effect::WriteMemory,
                        ssa::Effect::Host,
                    ]
                    .into(),
                    can_fail: true,
                },
            )
            .map_err(invalid_ssa)?;
        let metadata = steps.last().expect("the end of the plan").metadata.clone();
        let refused = steps.iter().rev().find_map(|step| match step.next {
            Some(Next::Plain { refused, .. } | Next::Layout { refused, .. }) => Some(refused),
            _ => None,
        });
        // A helper without a kernel still copies what it returns.
        let mut known = known;
        let refused = match refused {
            Some(site) => site,
            None => {
                let mut failure =
                    plan.input_failure("array_call", TensorFailure::precondition(REFUSED));
                failure.class = FailureClass::HostAbort;
                self.site_for(&mut known, linked.remap_execution_failure(failure))?
            }
        };
        let mut ends = ScopeEnds::new();
        self.module
            .define(function, metadata.clone(), |builder| {
                let mut body = Body {
                    block: builder.entry(),
                    builder,
                    metadata,
                    element,
                    storage,
                    refused,
                    owners: BTreeMap::new(),
                    ends: ScopeEnds::new(),
                };
                body.run(plan, binds, steps, &slots)?;
                ends = body.ends;
                Ok(())
            })
            .map_err(invalid_ssa)?;
        self.storage.insert(
            function,
            Contract {
                params: modes,
                results: returns,
            },
        );
        let returned = returned(&self.module, function).unwrap_or(first..first);
        let failures = returned.clone().map(|site| {
            known.get(&site).cloned().unwrap_or_else(|| {
                let site = &self.module.failure_sites[site];
                ExecutionFailure::new(
                    site.class,
                    &site.operation,
                    site.message.clone().unwrap_or_default(),
                )
            })
        });
        Ok(Helper {
            function,
            results,
            rows,
            failures: failures.collect(),
            returned,
            ends,
        })
    }
}

/// Whether the arguments of a helper say how long this axis is.
fn known_here(axis: &ViewAxis) -> bool {
    match axis {
        ViewAxis::Entry(_) => false,
        ViewAxis::Product(factors) => {
            !(factors.iter()).any(|factor| matches!(factor, ViewFactor::Entry(_)))
        }
        _ => true,
    }
}

/// A violation of the private interface, which no program can cause.
fn internal(mut failure: ExecutionFailure, message: Option<String>) -> ExecutionFailure {
    failure.class = FailureClass::Diagnostic;
    failure.message = message.unwrap_or_default();
    failure
}

/// Reads are loans, and the buffer that a kernel fills is an exclusive one.
fn plain_contract(module: &Module, function: FunctionId, kernel: Kernel) -> Contract {
    let output = match kernel {
        Kernel::Matmul | Kernel::Binary { .. } => 2,
        _ => 1,
    };
    let signature = &module.functions[function.0].signature;
    let params = signature
        .params
        .iter()
        .enumerate()
        .map(|(at, ty)| match ty {
            Type::Scalar(_) => Param::Scalar,
            Type::Buffer(_) if at == output => Param::Write,
            Type::Buffer(_) => Param::Read,
        });
    Contract {
        params: params.collect(),
        results: vec![ResultMode::Scalar; signature.results.len()],
    }
}

/// The least range that holds the sites that a function returns.
fn returned(module: &Module, function: FunctionId) -> Option<Range<usize>> {
    let blocks = module.functions[function.0]
        .body
        .iter()
        .flat_map(|body| &body.blocks);
    let found = blocks.filter_map(|block| {
        let term = &block.exit.as_ref().expect("a complete block").term;
        match term {
            Terminator::TryCall {
                callee,
                sites: None,
                ..
            } => returned(module, *callee),
            Terminator::TryCall { sites, .. } => sites.map(SiteShift::target),
            term => term.failure().map(|(site, _)| site.0..site.0 + 1),
        }
    });
    found.reduce(|all, one| all.start.min(one.start)..all.end.max(one.end))
}

#[derive(Clone)]
struct Array {
    /// The cells, or the number of an array of rank zero.
    value: ValueId,
    extents: Vec<ValueId>,
}

struct Body<'b, 'm> {
    builder: &'b mut Builder<'m>,
    block: ssa::BlockId,
    metadata: Metadata,
    element: Scalar,
    storage: Storage,
    refused: SiteId,
    owners: BTreeMap<Made, ValueId>,
    ends: ScopeEnds,
}

type Built<T> = Result<T, ssa::Error>;

impl Body<'_, '_> {
    fn emit(&mut self, op: Code) -> Built<Vec<ValueId>> {
        self.builder
            .emit(self.block, op, self.metadata.clone())
            .map(|values| values.to_vec())
    }

    fn one(&mut self, op: Code) -> Built<ValueId> {
        Ok(self.emit(op)?[0])
    }

    fn int(&mut self, value: usize) -> Built<ValueId> {
        // An extent beyond i64 exceeds the element limit of every array.
        self.one(Code::Const(Constant::I64(
            i64::try_from(value).unwrap_or(i64::MAX),
        )))
    }

    fn compare(&mut self, compare: Compare, a: ValueId, b: ValueId) -> Built<ValueId> {
        self.one(Code::Compare(compare, a, b))
    }

    fn select(&mut self, which: ValueId, yes: ValueId, no: ValueId) -> Built<ValueId> {
        self.one(Code::Select(which, yes, no))
    }

    /// Fail with these numbers if `bad` holds.
    fn guard(&mut self, bad: ValueId, site: SiteId, lanes: Vec<ValueId>) -> Built<()> {
        let failure = self.builder.block(&[], self.metadata.clone())?;
        let next = self.builder.block(&[], self.metadata.clone())?;
        let branch = Terminator::Branch(bad, Edge::new(failure, []), Edge::new(next, []));
        self.end(branch)?;
        self.block = failure;
        self.end(match *lanes {
            [] => Terminator::Fail { site, lane: None },
            [lane] => Terminator::Fail {
                site,
                lane: Some(lane),
            },
            _ => Terminator::FailLanes { site, lanes },
        })?;
        self.block = next;
        Ok(())
    }

    fn end(&mut self, term: Terminator) -> Built<()> {
        self.builder
            .terminate(self.block, term, self.metadata.clone())
    }

    /// Call a runtime function that returns an owner and whether it refused.
    fn owner(
        &mut self,
        function: FunctionId,
        args: Vec<ValueId>,
        refused: SiteId,
    ) -> Built<ValueId> {
        let results = self.emit(Code::Call(function, args))?;
        self.guard(results[1], refused, vec![])?;
        Ok(results[0])
    }

    /// The number of cells. The limit bounds every array that exists, so this
    /// cannot wrap.
    fn count(&mut self, extents: &[ValueId]) -> Built<ValueId> {
        let Some((&first, rest)) = extents.split_first() else {
            return self.int(1);
        };
        let mut count = first;
        for &extent in rest {
            count = self.one(Code::WrapMul(count, extent))?;
        }
        Ok(count)
    }

    /// Whether the product of `max(extent, 1)` exceeds the limit, and the first
    /// partial product that does, as `element_count` finds them. Every factor
    /// is an extent of an array within the limit, or the length of one that
    /// exists, so the product of one and a smaller product cannot wrap.
    fn exceeds(&mut self, extents: &[ValueId]) -> Built<[ValueId; 2]> {
        let unit = self.int(1)?;
        let most = self.int(LIMIT)?;
        let mut product = unit;
        for &extent in extents {
            let empty = self.compare(Compare::Lt, extent, unit)?;
            let factor = self.select(empty, unit, extent)?;
            let next = self.one(Code::WrapMul(product, factor))?;
            let above = self.compare(Compare::Gt, product, most)?;
            product = self.select(above, product, next)?;
        }
        Ok([self.compare(Compare::Gt, product, most)?, product])
    }

    fn limit(&mut self, extents: &[ValueId], site: SiteId) -> Built<()> {
        if extents.is_empty() {
            return Ok(());
        }
        let [bad, count] = self.exceeds(extents)?;
        self.guard(bad, site, vec![count])
    }

    fn strides(&mut self, extents: &[ValueId]) -> Built<Vec<ValueId>> {
        (1..=extents.len())
            .map(|at| self.count(&extents[at..]))
            .collect()
    }

    fn call(
        &mut self,
        kernel: FunctionId,
        args: Vec<ValueId>,
        results: &[Type],
    ) -> Built<Vec<ValueId>> {
        let success = self.builder.block(results, self.metadata.clone())?;
        self.end(Terminator::TryCall {
            callee: kernel,
            args,
            success,
            cleanup: None,
            sites: None,
        })?;
        self.block = success;
        Ok(self.builder.params(success)?.to_vec())
    }

    /// Borrow the cells of an argument, or copy floats out of their rows.
    fn argument(&mut self, outside: &Array, made: Made) -> Built<Array> {
        let mut inside = outside.clone();
        if let Outside::Rows { cells, .. } = self.storage.outside {
            inside.value = self.owner(cells, vec![outside.value], self.refused)?;
            self.owners.insert(made, inside.value);
        }
        Ok(inside)
    }

    fn run(&mut self, plan: &Plan, binds: &[Bind], steps: &[Step], results: &[usize]) -> Built<()> {
        let params = self.builder.params(self.block)?.to_vec();
        let mut rest = params.iter().copied();
        let mut args = Vec::new();
        for input in &plan.inputs {
            let value = rest.next().expect("the cells of an argument");
            let extents = match input.shape.len() {
                1 => vec![self.one(Code::Len(value))?],
                rank => rest.by_ref().take(rank).collect(),
            };
            args.push(Array { value, extents });
        }
        let schema: Vec<_> = rest.collect();
        for bind in binds {
            let actual = args[bind.argument].extents[bind.axis];
            let (expected, lanes) = match bind.known {
                Known::Fixed(extent) => (self.int(extent)?, vec![actual]),
                Known::Axis(argument, axis) => {
                    let expected = args[argument].extents[axis];
                    (expected, vec![expected, actual])
                }
            };
            let differ = self.compare(Compare::Ne, actual, expected)?;
            self.guard(differ, bind.site, lanes)?;
        }
        let mut slots = vec![self.argument(&args[0], (None, 0))?];
        let last = last_reads(steps, results);
        // The buffers of each layout step.
        let mut buffers: BTreeMap<usize, Vec<Array>> = BTreeMap::new();
        for (index, step) in steps.iter().enumerate() {
            self.metadata = step.metadata.clone();
            for (extents, site) in &step.guards {
                let mut lanes = Vec::new();
                for extent in extents {
                    lanes.push(match *extent {
                        calls::Extent::Fixed(extent) => self.int(extent)?,
                        calls::Extent::Axis(slot, axis) => slots[slot].extents[axis],
                    });
                }
                let differ = self.compare(Compare::Ne, lanes[0], lanes[1])?;
                self.guard(differ, *site, lanes)?;
            }
            let Some(next) = &step.next else { break };
            let number = |value| Array {
                value,
                extents: vec![],
            };
            let slot = match next {
                &Next::Argument(at) => self.argument(&args[at], (Some(index), 0))?,
                &Next::Flatten(at) => {
                    let from = slots[at].clone();
                    Array {
                        value: from.value,
                        extents: vec![self.count(&from.extents)?],
                    }
                }
                Next::Reshape {
                    source,
                    axes,
                    limit,
                    infer,
                    count,
                } => {
                    let extents = self.reshape(*source, axes, *limit, *infer, *count, &slots)?;
                    Array {
                        value: slots[*source].value,
                        extents,
                    }
                }
                &Next::Literal(value) => number(self.one(Code::Const(value))?),
                &Next::Length(at) => {
                    let len = slots[at].extents[0];
                    // Every length is exact in both, by the element limit.
                    number(match self.element {
                        Scalar::F32 => self.one(Code::I64ToF32(len))?,
                        Scalar::F64 => self.one(Code::I64ToF64(len))?,
                        _ => len,
                    })
                }
                Next::Plain {
                    kernel,
                    operands,
                    form,
                    limit,
                    refused,
                } => {
                    let operands: Vec<_> = operands.iter().map(|&at| slots[at].clone()).collect();
                    let (extents, scalars) = self.form(form, &operands, *limit)?;
                    let mut inputs: Vec<_> = operands.iter().map(|array| array.value).collect();
                    if matches!(form, Form::Number) {
                        let result = self.call(*kernel, inputs, &[Type::Scalar(self.element)])?;
                        number(result[0])
                    } else {
                        let count = self.count(&extents)?;
                        let value = self.owner(self.storage.allocate, vec![count], *refused)?;
                        self.owners.insert((Some(index), 0), value);
                        inputs.push(value);
                        inputs.extend(scalars);
                        match (form, self.storage.product) {
                            (Form::Matmul(_), Some(product)) => {
                                self.product(product, *kernel, inputs)?;
                            }
                            _ => {
                                self.call(*kernel, inputs, &[])?;
                            }
                        }
                        Array { value, extents }
                    }
                }
                Next::Layout {
                    kernel,
                    operands,
                    layout,
                    checks,
                    limit,
                    refused,
                } => {
                    self.checks(layout, checks, &slots)?;
                    let mut made = Vec::new();
                    let shapes = layout.buffers.iter();
                    let shapes: Vec<_> = shapes.map(|shape| resolve(shape, &slots)).collect();
                    for extents in &shapes {
                        self.limit(extents, *limit)?;
                    }
                    for extents in shapes {
                        let count = self.count(&extents)?;
                        let value = self.owner(self.storage.allocate, vec![count], *refused)?;
                        self.owners.insert((Some(index), made.len()), value);
                        made.push(Array { value, extents });
                    }
                    let mut inputs: Vec<_> = operands.iter().map(|&at| slots[at].value).collect();
                    inputs.extend(made.iter().map(|array| array.value));
                    inputs.extend(resolve(&layout.extents, &slots));
                    self.call(*kernel, inputs, &[])?;
                    let mut first = made[0].clone();
                    if first.extents.is_empty() {
                        let start = self.int(0)?;
                        let length = self.one(Code::Len(first.value))?;
                        let outside = self.compare(Compare::Ge, start, length)?;
                        self.guard(outside, *refused, vec![])?;
                        first = number(self.one(Code::Load(first.value, start))?);
                    }
                    buffers.insert(index, made);
                    first
                }
            };
            slots.push(slot);
            // Its scope ends with this block, which something always follows.
            for made in last.get(&index).into_iter().flatten() {
                if let Some(owner) = self.owners.remove(made) {
                    self.ends.entry(self.block).or_default().push(owner);
                }
            }
            if self.ends.contains_key(&self.block) {
                let next = self.builder.block(&[], self.metadata.clone())?;
                self.end(Terminator::Jump(Edge::new(next, [])))?;
                self.block = next;
            }
        }
        self.publish(&args, &slots, results, &schema)
    }

    /// The extents that a reshape gives, checked in the order of the interpreter.
    fn reshape(
        &mut self,
        source: usize,
        axes: &[ViewAxis],
        limit: SiteId,
        [zero, inexact]: [SiteId; 2],
        differs: SiteId,
        slots: &[Array],
    ) -> Built<Vec<ValueId>> {
        let mut extents = Vec::new();
        let mut inferred = None;
        for (at, axis) in axes.iter().enumerate() {
            extents.push(match axis {
                ViewAxis::Infer => {
                    inferred = Some(at);
                    self.int(1)?
                }
                &ViewAxis::Fixed(value) => self.int(value)?,
                &ViewAxis::Slot(slot, axis) => slots[slot].extents[axis],
                ViewAxis::Product(factors) => {
                    let mut known = Vec::new();
                    for factor in factors {
                        known.push(match *factor {
                            ViewFactor::Fixed(value) => self.int(value)?,
                            ViewFactor::Slot(slot, axis) => slots[slot].extents[axis],
                            ViewFactor::Entry(_) => unreachable!("refused before"),
                        });
                    }
                    self.limit(&known, limit)?;
                    self.count(&known)?
                }
                ViewAxis::Entry(_) => unreachable!("refused before"),
            });
        }
        self.limit(&extents, limit)?;
        let cells = self.count(&slots[source].extents)?;
        let rest = self.count(&extents)?;
        let Some(at) = inferred else {
            let differ = self.compare(Compare::Ne, rest, cells)?;
            self.guard(differ, differs, vec![])?;
            return Ok(extents);
        };
        let nothing = self.int(0)?;
        let empty = self.compare(Compare::Eq, rest, nothing)?;
        self.guard(empty, zero, vec![])?;
        let divided = self.emit(Code::Checked(ssa::Math::Div, cells, rest))?;
        self.guard(divided[1], inexact, vec![])?;
        let whole = self.one(Code::WrapMul(divided[0], rest))?;
        let left = self.compare(Compare::Ne, whole, cells)?;
        self.guard(left, inexact, vec![])?;
        extents[at] = divided[0];
        Ok(extents)
    }

    /// Multiply fast. If that does not prove that nothing fails, the ordered
    /// kernel fills the result again and finds the first failure.
    fn product(&mut self, fast: FunctionId, kernel: FunctionId, inputs: Vec<ValueId>) -> Built<()> {
        let proved = self.one(Code::Call(fast, inputs.clone()))?;
        let ordered = self.builder.block(&[], self.metadata.clone())?;
        let done = self.builder.block(&[], self.metadata.clone())?;
        self.end(Terminator::Branch(
            proved,
            Edge::new(done, []),
            Edge::new(ordered, []),
        ))?;
        self.block = ordered;
        self.call(kernel, inputs, &[])?;
        self.end(Terminator::Jump(Edge::new(done, [])))?;
        self.block = done;
        Ok(())
    }

    fn checks(&mut self, layout: &Layout<'_>, sites: &[SiteId], slots: &[Array]) -> Built<()> {
        for (check, &site) in layout.checks.iter().zip(sites) {
            let (bad, lanes) = match check {
                Check::Nonempty(shape, _) => (self.empty(&resolve(shape, slots))?, vec![]),
                Check::Volume(shape) => {
                    let [bad, count] = self.exceeds(&resolve(shape, slots))?;
                    (bad, vec![count])
                }
                Check::Terms(shape, reduced) => {
                    let reduced = resolve(reduced, slots);
                    let all: Vec<_> = reduced
                        .iter()
                        .copied()
                        .chain(resolve(shape, slots))
                        .collect();
                    let empty = self.empty(&all)?;
                    let [above, count] = self.exceeds(&reduced)?;
                    let no = self.one(Code::Const(Constant::Bool(false)))?;
                    (self.select(empty, no, above)?, vec![count])
                }
                Check::Equal(..) => unreachable!("only vector programs compare lengths"),
            };
            self.guard(bad, site, lanes)?;
        }
        Ok(())
    }

    /// Whether some extent is zero.
    fn empty(&mut self, extents: &[ValueId]) -> Built<ValueId> {
        let yes = self.one(Code::Const(Constant::Bool(true)))?;
        let zero = self.int(0)?;
        let mut found = self.one(Code::Const(Constant::Bool(false)))?;
        for &extent in extents {
            let empty = self.compare(Compare::Eq, extent, zero)?;
            found = self.select(empty, yes, found)?;
        }
        Ok(found)
    }

    /// The extents of the result, and the numbers that follow the buffers.
    fn form(
        &mut self,
        form: &Form,
        operands: &[Array],
        limit: SiteId,
    ) -> Built<(Vec<ValueId>, Vec<ValueId>)> {
        let from = &operands[0].extents;
        Ok(match form {
            Form::Number => (vec![], vec![]),
            Form::Same => {
                let count = self.count(from)?;
                (from.clone(), vec![count])
            }
            &Form::SumAxis(axis, places) => {
                let mut extents = from.clone();
                // What is left of an array within the limit is within it too.
                let depth = extents.remove(axis);
                let count = self.count(&extents)?;
                let inner = self.count(&from[axis + 1..])?;
                let mut scalars = vec![count, depth, inner];
                if places {
                    scalars.extend(&extents);
                }
                (extents, scalars)
            }
            &Form::Matmul(mismatch) => {
                let right = &operands[1].extents;
                let rank = from.len();
                let yes = self.one(Code::Const(Constant::Bool(true)))?;
                let mut bad = self.one(Code::Const(Constant::Bool(false)))?;
                for at in 0..rank - 1 {
                    // The batches agree, and the depth is the rows on the right.
                    let left = from[if at == rank - 2 { rank - 1 } else { at }];
                    let differ = self.compare(Compare::Ne, left, right[at])?;
                    bad = self.select(differ, yes, bad)?;
                }
                self.guard(bad, mismatch, vec![])?;
                let mut extents = from.clone();
                extents[rank - 1] = right[rank - 1];
                self.limit(&extents, limit)?;
                let batch = self.count(&from[..rank - 2])?;
                (
                    extents,
                    vec![batch, from[rank - 2], from[rank - 1], right[rank - 1]],
                )
            }
            &Form::Swap([a, b]) => {
                let mut extents = from.clone();
                let mut strides = self.strides(from)?;
                extents.swap(a, b);
                strides.swap(a, b);
                let mut scalars = vec![self.count(&extents)?];
                for (&extent, stride) in extents.iter().zip(strides) {
                    scalars.extend([extent, stride]);
                }
                (extents, scalars)
            }
            &Form::Slice(axis, [start, end], outside) => {
                // The compiler refuses a range that ends before it starts.
                let last = self.int(end)?;
                let beyond = self.compare(Compare::Gt, last, from[axis])?;
                self.guard(beyond, outside, vec![])?;
                let mut extents = from.clone();
                extents[axis] = self.int(end - start)?;
                let strides = self.strides(from)?;
                let mut scalars = vec![self.count(&extents)?];
                for (&extent, &stride) in extents.iter().zip(&strides) {
                    scalars.extend([extent, stride]);
                }
                let start = self.int(start)?;
                scalars.push(self.one(Code::WrapMul(start, strides[axis]))?);
                (extents, scalars)
            }
            Form::Broadcast(mismatch) => self.broadcast(operands, mismatch, limit)?,
        })
    }

    /// An extent of one repeats, from the last axis on.
    fn broadcast(
        &mut self,
        operands: &[Array],
        mismatch: &[SiteId],
        limit: SiteId,
    ) -> Built<(Vec<ValueId>, Vec<ValueId>)> {
        let rank = mismatch.len();
        let (unit, zero) = (self.int(1)?, self.int(0)?);
        let mut extents = vec![unit; rank];
        let mut strides = Vec::new();
        for operand in operands {
            let pad = rank - operand.extents.len();
            let mut steps = vec![zero; pad];
            for (at, stride) in self.strides(&operand.extents)?.into_iter().enumerate() {
                let (axis, extent) = (at + pad, operand.extents[at]);
                let repeats = self.compare(Compare::Eq, extent, unit)?;
                steps.push(self.select(repeats, zero, stride)?);
                if extents[axis] == unit {
                    extents[axis] = extent;
                } else if extents[axis] != extent {
                    let before = extents[axis];
                    let alone = self.compare(Compare::Eq, before, unit)?;
                    let joined = self.select(alone, extent, before)?;
                    let same = self.select(repeats, joined, extent)?;
                    let differ = self.compare(Compare::Ne, joined, same)?;
                    self.guard(differ, mismatch[rank - 1 - axis], vec![before, extent])?;
                    extents[axis] = joined;
                }
            }
            strides.push(steps);
        }
        self.limit(&extents, limit)?;
        let mut scalars = vec![self.count(&extents)?];
        for operand in operands {
            scalars.push(self.count(&operand.extents)?);
        }
        for axis in 0..rank {
            scalars.extend([extents[axis], strides[0][axis], strides[1][axis]]);
        }
        Ok((extents, scalars))
    }

    /// Return every array as an owner of its own.
    fn publish(
        &mut self,
        args: &[Array],
        slots: &[Array],
        results: &[usize],
        schema: &[ValueId],
    ) -> Built<()> {
        let mut taken: Vec<_> = args.iter().map(|arg| arg.value).collect();
        let mut values = Vec::new();
        for &slot in results {
            let Array { value, extents } = slots[slot].clone();
            if extents.is_empty() {
                values.push(value);
                continue;
            }
            values.push(match self.storage.outside {
                Outside::Rows { rows, .. } => {
                    let args = [value].into_iter().chain(schema.iter().copied());
                    self.owner(rows, args.collect(), self.refused)?
                }
                Outside::Words { copy } if taken.contains(&value) => {
                    self.owner(copy, vec![value], self.refused)?
                }
                Outside::Words { .. } => {
                    taken.push(value);
                    value
                }
            });
            if extents.len() > 1 {
                values.extend(extents);
            }
        }
        self.end(Terminator::Return(values))
    }
}

fn resolve(extents: &[Extent], slots: &[Array]) -> Vec<ValueId> {
    let extent = |extent: &Extent| match *extent {
        Extent::Axis(slot, axis) => slots[slot].extents[axis],
        _ => unreachable!("the extents of a helper are axes of its slots"),
    };
    extents.iter().map(extent).collect()
}

fn failure_origin(failure: &ExecutionFailure) -> Origin {
    Origin {
        graph_slot: None,
        operation: failure.declaration.as_deref().cloned(),
        inlined_at: failure
            .call
            .as_deref()
            .into_iter()
            .chain(failure.related.iter())
            .cloned()
            .collect(),
    }
}
