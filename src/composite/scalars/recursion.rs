//! Calls to recursive functions (bn-v1klh).
//!
//! Other calls are expanded in place, unless that makes the program too large
//! (see `called`). A recursive function is compiled once, as an entry of its
//! own, and called with checked arguments. Only groups that
//! `modules::descent` accepts get here, so every call finishes unless it
//! reaches the depth limit. A function compares its result with the declared
//! type before it returns, so callers may rely on that type.
use super::{Evaluation, Exit, Plan, Scalar, ScalarOp, Step, product_value};
use crate::{ExecutionFailure, ExecutionLimits, FailureClass, modules::Linked};
use std::{
    cell::Cell,
    sync::{Arc, OnceLock, Weak},
};

/// Calls that may be open at once.
pub(crate) const MAX_DEPTH: usize = 10_000;
/// Stack that recursion may use on an ordinary thread before it moves to one
/// with a larger stack. Such threads have at least 2 MB.
const SMALL: usize = 128 << 10;
/// Address space only. The system supplies pages as they are used.
const STACK: usize = 1 << 30;
/// Left for the work between two checks.
const RESERVE: usize = 64 << 20;

thread_local! {
    /// The highest stack address seen, and whether the stack is a large one.
    static THREAD: Cell<(usize, bool)> = const { Cell::new((0, false)) };
}

enum Room {
    Here,
    Move,
    None,
}

/// Where the next call can run. Stacks grow down on every supported target.
fn room() -> Room {
    let marker = 0u8;
    let here = std::hint::black_box(&raw const marker).addr();
    let (top, large) = THREAD.get();
    let top = top.max(here);
    THREAD.set((top, large));
    match (top - here, large) {
        (used, false) if used > SMALL => Room::Move,
        (used, true) if used > STACK - RESERVE => Room::None,
        _ => Room::Here,
    }
}

pub(crate) struct Function {
    pub name: String,
    /// The declared result type.
    pub result: String,
    /// Whether it calls itself. If not, it stands for the copies that the
    /// calls would have been expanded to, and its failures say the same.
    pub recursive: bool,
    /// Whether this is `offsets` of `std.seq`, which makes 0, 1, 2 and so on.
    pub offsets: bool,
    body: OnceLock<Body>,
}

struct Body {
    /// None if the body is a part of its caller's source.
    linked: Option<Linked>,
    plan: Plan,
    optimize: bool,
}

/// One function of a recursive group. The outermost plan owns the group, and
/// calls inside it must not keep it alive.
#[derive(Clone)]
pub(crate) struct Callee {
    pub name: String,
    pub result: String,
    /// The linked name, if there is a second version for I64 and the type check
    /// has to choose.
    pub either: Option<String>,
    function: Weak<Function>,
}

impl std::fmt::Debug for Callee {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Callee").field(&self.name).finish()
    }
}

impl std::fmt::Debug for Function {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Function").field(&self.name).finish()
    }
}

impl Function {
    pub fn new(name: &str, result: String) -> Self {
        Self {
            name: name.into(),
            result,
            recursive: true,
            offsets: false,
            body: OnceLock::new(),
        }
    }

    /// A function that does not call itself.
    pub fn once(name: &str, result: String, offsets: bool) -> Self {
        Self {
            recursive: false,
            offsets,
            ..Self::new(name, result)
        }
    }

    pub fn callee(self: &Arc<Self>) -> Callee {
        Callee {
            name: self.name.clone(),
            result: self.result.clone(),
            either: None,
            function: Arc::downgrade(self),
        }
    }

    pub fn compile(&self, mut linked: Linked) -> Result<(), String> {
        let types = linked.linked_types.as_mut();
        types.expect("recursion needs linked types").returns = true;
        let plan = linked.function_plan().map_err(|e| linked.diagnostic(e))?;
        self.set(Some(linked), plan);
        Ok(())
    }

    pub(super) fn set(&self, linked: Option<Linked>, mut plan: Plan) {
        plan.forget_return_site();
        let optimize = plan
            .optimization_refusal(None, ExecutionLimits::default(), false)
            .is_none();
        let body = Body {
            linked,
            plan,
            optimize,
        };
        if self.body.set(body).is_err() {
            unreachable!("a function is compiled once");
        }
    }

    /// A function of a stored plan, whose body follows.
    #[cfg_attr(not(any(test, feature = "evaluator")), allow(dead_code))]
    pub(super) fn stored(name: String, result: String, recursive: bool, offsets: bool) -> Self {
        Self {
            name,
            result,
            recursive,
            offsets,
            body: OnceLock::new(),
        }
    }

    /// Its places are resolved already.
    #[cfg_attr(not(any(test, feature = "evaluator")), allow(dead_code))]
    pub(super) fn restore(&self, plan: Plan, optimize: bool) {
        let body = Body {
            linked: None,
            plan,
            optimize,
        };
        if self.body.set(body).is_err() {
            unreachable!("a function is read once");
        }
    }

    pub(super) fn optimized(&self) -> bool {
        self.body().optimize
    }

    fn body(&self) -> &Body {
        self.body.get().expect("compiled before any call")
    }

    pub(super) fn linked(&self) -> Option<&Linked> {
        self.body().linked.as_ref()
    }

    pub(super) fn plan(&self) -> &Plan {
        &self.body().plan
    }

    pub(super) fn check_execution_limits(
        &self,
        limits: ExecutionLimits,
    ) -> Result<(), ExecutionFailure> {
        let Body { linked, plan, .. } = self.body();
        plan.check_execution_limits(limits)
            .map_err(|failure| remap(linked, failure))
    }

    fn run(
        &self,
        mut args: Vec<Scalar>,
        meter: super::limits::Meter,
        caller: Caller,
    ) -> (super::limits::Meter, Result<Scalar, ExecutionFailure>) {
        let Body {
            linked,
            plan,
            optimize,
        } = self.body();
        let mut values = Vec::with_capacity(plan.slots.len());
        values.resize_with(plan.slots.len(), || Scalar::Unit);
        // The first argument is slot 0. The others have a step each.
        if let Some(first) = args.first_mut() {
            values[0] = std::mem::replace(first, Scalar::Unit);
        }
        let mut run = Evaluation {
            inputs: args.into(),
            values,
            warnings: vec![],
            output: None,
            provider: None,
            reference: caller.reference,
            optimize: caller.optimize && *optimize,
            tasks: Default::default(),
            task_checkpoint: None,
            worker: caller.worker,
            meter,
            fold_indexes: Default::default(),
            depth: caller.depth + usize::from(self.recursive),
        };
        let result = match plan.evaluate_steps::<false>(
            0..plan.steps.len(),
            &mut run,
            &mut super::observer(&mut |_| {}),
        ) {
            Ok(()) => Ok(product_value(
                &plan.result_layout,
                &|&id| Some(run.values[id].clone()),
                |items| Scalar::Tuple(items.into()),
                |fields| Scalar::record(fields),
            )
            .unwrap()),
            Err(Exit::Return(value)) => Ok(value),
            Err(Exit::Failure(failure)) => Err(remap(linked, failure)),
            Err(_) => unreachable!("called functions have no effects"),
        };
        (run.meter, result)
    }
}

fn remap(linked: &Option<Linked>, failure: ExecutionFailure) -> ExecutionFailure {
    match linked {
        Some(linked) => linked.remap_execution_failure(failure),
        None => failure,
    }
}

#[derive(Clone, Copy)]
struct Caller {
    reference: bool,
    optimize: bool,
    worker: bool,
    depth: usize,
}

impl Callee {
    pub(super) fn function(&self) -> Arc<Function> {
        self.function.upgrade().expect("the outer plan owns it")
    }

    /// See [`Function::offsets`].
    pub(super) fn offsets(&self) -> bool {
        self.function
            .upgrade()
            .is_some_and(|function| function.offsets)
    }

    pub(super) fn facts(&self) -> (&String, &String, *const ()) {
        let Self {
            name,
            result,
            // Chosen before anything is compared.
            either: _,
            function,
        } = self;
        (name, result, function.as_ptr().cast())
    }

    pub(super) fn call(
        &self,
        args: Vec<Scalar>,
        run: &mut Evaluation<'_, '_, '_>,
        step: &Step,
    ) -> Result<Scalar, Exit> {
        let function = self.function.upgrade().expect("the outer plan owns it");
        let fail = |message: String| {
            let mut failure =
                ExecutionFailure::new(FailureClass::ResourceLimit, "call_depth", message);
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            failure
        };
        if function.recursive && run.depth >= MAX_DEPTH {
            let message = format!("{} calls itself more than {MAX_DEPTH} deep", self.name);
            return Err(fail(message)
                .with_counts("call_depth", run.depth + 1, MAX_DEPTH)
                .into());
        }
        let place = room();
        if matches!(place, Room::None) {
            let message = format!(
                "{} needs too much stack, {} calls deep",
                self.name, run.depth
            );
            return Err(fail(message).into());
        }
        run.meter.enter_call(step, function.plan().slots.len())?;
        let meter = std::mem::take(&mut run.meter);
        let caller = Caller {
            reference: run.reference,
            optimize: run.optimize,
            worker: run.worker,
            depth: run.depth,
        };
        let (meter, result) = if matches!(place, Room::Move) {
            std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .name("recursion".into())
                    .stack_size(STACK)
                    .spawn_scoped(scope, || {
                        THREAD.set((0, true));
                        // Start measuring at the top of this stack.
                        room();
                        function.run(args, meter, caller)
                    })
                    .map(|thread| {
                        thread
                            .join()
                            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    })
                    .map_err(|e| fail(format!("no stack for deeper calls: {e}")))
            })?
        } else {
            function.run(args, meter, caller)
        };
        run.meter = meter;
        // Only the outermost call is named. A chain of thousands helps nobody.
        result.map_err(|mut failure| {
            // Only the comparison of the result has no place of its own. An
            // expanded call reports that where the function is called.
            let returned = failure.declaration.is_none();
            if returned {
                failure.declaration = step.origin.clone().map(Box::new);
            }
            if !function.recursive {
                // Steps of the body itself have no call in its plan.
                if failure.call.is_none() {
                    failure.call = step.origin.clone().map(Box::new);
                }
                return failure.into();
            }
            if caller.depth > 0 {
                return failure.into();
            }
            if returned {
                failure.call = step.origin.clone().map(Box::new);
                return failure.into();
            }
            crate::composite::arrays::ArrayCall::at_scalar_call(
                failure,
                step.origin.clone(),
                step.call.clone(),
            )
            .into()
        })
    }
}

impl Plan {
    /// The step of a recursive function that compares its result.
    pub(super) fn return_step(&self) -> usize {
        let slot = self.outputs[0].1;
        match &self.steps[slot - 1].op {
            ScalarOp::Boundary(block) => block.result - 1,
            _ => slot - 1,
        }
    }

    /// The step that compares the result has no place of its own, because each
    /// call reports it at its own site.
    fn forget_return_site(&mut self) {
        let step = self.return_step();
        let step = &mut self.steps[step];
        debug_assert!(matches!(
            step.op,
            ScalarOp::Ascribe(..) | ScalarOp::ToSeq | ScalarOp::Text(super::TextOp::Stack, _)
        ));
        step.origin = None;
        step.call = None;
    }

    /// Recursive functions reached from this plan. Their steps are not in it.
    pub(crate) fn recursive_functions(&self) -> impl Iterator<Item = &str> {
        self.recursive.iter().map(|function| function.name.as_str())
    }

    /// Whether running this plan can construct an opaque value, also in the
    /// functions that it calls.
    pub(super) fn constructs_opaque(&self) -> bool {
        let opaque =
            |op: &ScalarOp| matches!(op, ScalarOp::Construct(ctor, _) if ctor.nominal.opaque);
        self.steps.iter().any(|step| opaque(&step.op))
            || self
                .recursive
                .iter()
                .any(|f| f.body().plan.constructs_opaque())
    }

    /// A function that this plan calls, for backends that have no calls.
    pub(super) fn first_call(&self) -> Option<(&str, bool)> {
        let functions = self.recursive.iter();
        self.steps.iter().find_map(|step| match &step.op {
            ScalarOp::Recurse(callee, _) => {
                let same = |f: &&Arc<Function>| Arc::as_ptr(f) == callee.function.as_ptr();
                let recursive = functions.clone().find(same).is_none_or(|f| f.recursive);
                Some((callee.name.as_str(), recursive))
            }
            _ => None,
        })
    }
}
