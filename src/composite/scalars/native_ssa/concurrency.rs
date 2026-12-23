//! Structured tasks and channels. The body of a spawned task is a function of
//! its own, which the runtime calls on its own stack. Captured values, results
//! and messages each cross between tasks as one owner of a single row; the
//! runtime takes that owner and returns an empty one, or the message that a
//! closed channel refused. See `runtime/native_cpu/task_stacks_v1.rs`.
use super::{
    effects::Helper,
    layouts::{self, Layouts},
    sequence::{self, REFUSED},
    *,
};
use crate::FailureClass;
use crate::modules::{ChannelOp, TaskOp};

/// The phases of the control helper for `scope`.
pub(super) const OPEN: usize = 0;
pub(super) const CLOSE: usize = 1;

const BODY: &str = "task body %";

/// Workaround for bn-153bj, until `send` compares a message with this type.
pub(super) const UNCOMPARED: &str = "nothing compares a message with the fixed length in its channel's type (bn-153bj); give the channel a sample whose length the type does not fix";

/// Whether a value holds an endpoint of a channel whose item type fixes an
/// extent. `send` accepts a message of an unknown extent there, so the type of
/// what `receive` or a refused `send` returns proves nothing.
pub(super) fn uncompared(kind: &Kind) -> bool {
    match kind {
        Kind::Sender(item) | Kind::Receiver(item) => extents::fixes(item) || uncompared(item),
        Kind::Seq(item)
        | Kind::Set(item)
        | Kind::Dense(item, _)
        | Kind::Option(item)
        | Kind::Transition(item)
        | Kind::Secret(item)
        | Kind::Task(item)
        | Kind::Branded(_, _, item) => uncompared(item),
        Kind::Map(a, b) | Kind::Result(a, b) | Kind::Stream(a, b) => uncompared(a) || uncompared(b),
        Kind::Tuple(items) | Kind::Applied(_, items) => items.iter().any(uncompared),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| uncompared(kind)),
        _ => false,
    }
}

/// How a value crosses between tasks.
#[derive(Clone, Copy)]
pub(super) struct Message {
    /// The layout of its row.
    pub(super) item: usize,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

/// The function of a spawned task.
#[derive(Clone)]
pub(super) struct Body<'a> {
    pub(super) function: FunctionId,
    pub(super) block: &'a Block,
    pub(super) captures: Vec<usize>,
    pub(super) captured: Message,
    /// The value it returns, and how.
    pub(super) shape: aggregate::Shape,
    pub(super) result: Message,
    pub(super) copy: sequence::Publication,
}

#[derive(Clone)]
pub(super) enum Operation<'a> {
    Scope {
        control: FunctionId,
        body: &'a Block,
        failure: SiteId,
    },
    Spawn {
        control: FunctionId,
        rights: FunctionId,
        give: FunctionId,
        /// The number by which the runtime calls the body.
        number: usize,
        /// Captured slots that hold a receiver, which the task then owns.
        receivers: Vec<usize>,
        body: Box<Body<'a>>,
        failure: SiteId,
    },
    Send {
        give: FunctionId,
        value: usize,
        message: Message,
        failure: SiteId,
    },
    /// `join` or `receive`: a value, if there is one.
    Take {
        take: FunctionId,
        message: Message,
        failure: SiteId,
    },
    /// An operation on one word, or on none for `yield`.
    Word {
        control: FunctionId,
        operand: bool,
        failure: SiteId,
    },
}

impl Plan {
    pub(crate) fn opens_task_scope(&self) -> bool {
        let mut steps = self.steps.iter();
        steps.any(|step| matches!(step.op, ScalarOp::Task(TaskOp::Scope, _)))
    }

    /// The first step that calls a provider, as a refusal without a message.
    pub(crate) fn first_effect(&self) -> Option<ExecutionFailure> {
        let step = self
            .steps
            .iter()
            .find(|step| matches!(step.op, ScalarOp::Host(..) | ScalarOp::WithFile { .. }))?;
        let mut failure = unsupported(step.op.name(), "");
        failure.declaration = step.origin.clone().map(Box::new);
        failure.call = step.call.clone().map(Box::new);
        Some(failure)
    }
}

/// Lower a task operation. Task groups, deadlines and file handles are refused
/// before this, where the packaged provider is described.
#[allow(clippy::too_many_arguments)]
pub(super) fn operation<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    layouts: &Layouts<'_>,
    access: Option<rows::Access>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Result<Operation<'a>, &'static str>>, ExecutionFailure> {
    let (ScalarOp::Task(..) | ScalarOp::Channel(..)) = step.op else {
        return Ok(None);
    };
    let failure = module.add_origin(origin.clone());
    let failure = module
        .add_failure_site(FailureSite {
            class: FailureClass::Diagnostic,
            operation: step.op.name().into(),
            message: None,
            origin: Some(failure),
        })
        .map_err(invalid_ssa)?;
    let message = |kinds: &[Kind], module: &mut Module| {
        let item = match item(layouts, kinds) {
            Ok(item) => item,
            Err(why) => return Ok(Err(why)),
        };
        let mut site = |message| {
            let class = FailureClass::HostAbort;
            sequence::site(module, origin, class, step.op.name(), Some(message))
        };
        Ok::<_, ExecutionFailure>(Ok(Message {
            item,
            refused: site(REFUSED)?,
            invalid: site("invalid native task message")?,
        }))
    };
    macro_rules! admitted {
        ($value:expr) => {
            match $value {
                Ok(value) => value,
                Err(why) => return Ok(Some(Err(why))),
            }
        };
    }
    Ok(Some(Ok(match &step.op {
        ScalarOp::Task(TaskOp::Scope, Some(body)) => Operation::Scope {
            control: Helper::Control.declare(module, contracts)?,
            body,
            failure,
        },
        ScalarOp::Task(TaskOp::Spawn, Some(block)) => {
            let captures: Vec<_> = plan.task_captures(block).into_iter().collect();
            let kinds: Vec<_> = captures.iter().map(|&id| plan.slots[id].clone()).collect();
            let captured = admitted!(message(&kinds, module)?);
            let Kind::Task(kind) = &plan.slots[index + 1] else {
                unreachable!("spawn makes a task")
            };
            let result = admitted!(message(std::slice::from_ref(kind), module)?);
            let shape = admitted!(layouts.shape(kind));
            let steps = plan.steps[..index].iter();
            let spawns = steps.filter(|step| matches!(step.op, ScalarOp::Task(TaskOp::Spawn, _)));
            let function = module
                .declare(format!("{BODY}{}", index + 1), Signature::default())
                .map_err(invalid_ssa)?;
            Operation::Spawn {
                control: Helper::Control.declare(module, contracts)?,
                rights: Helper::Rights.declare(module, contracts)?,
                give: Helper::Give.declare(module, contracts)?,
                number: spawns.count(),
                receivers: (captures.iter().copied())
                    .filter(|&slot| matches!(plan.slots[slot], Kind::Receiver(_)))
                    .collect(),
                body: Box::new(Body {
                    function,
                    block,
                    captures,
                    captured,
                    shape,
                    result,
                    copy: sequence::Publication::new(
                        module,
                        contracts,
                        step.op.name(),
                        origin.clone(),
                        access,
                    )?,
                }),
                failure,
            }
        }
        ScalarOp::Channel(ChannelOp::Send, Some(value)) => {
            let Kind::Sender(kind) = &plan.slots[step.src] else {
                unreachable!("typed channel endpoint")
            };
            Operation::Send {
                give: Helper::Give.declare(module, contracts)?,
                value: *value,
                message: admitted!(message(std::slice::from_ref(kind), module)?),
                failure,
            }
        }
        ScalarOp::Task(TaskOp::Join, _) | ScalarOp::Channel(ChannelOp::Receive, _) => {
            let (Kind::Task(kind) | Kind::Receiver(kind)) = &plan.slots[step.src] else {
                unreachable!("typed task ticket or channel endpoint")
            };
            Operation::Take {
                take: Helper::Take.declare(module, contracts)?,
                message: admitted!(message(std::slice::from_ref(kind), module)?),
                failure,
            }
        }
        op => Operation::Word {
            control: Helper::Control.declare(module, contracts)?,
            operand: !matches!(op, ScalarOp::Task(TaskOp::Yield, _)),
            failure,
        },
    })))
}

/// The layout of one row that holds these values, side by side.
fn item(layouts: &Layouts<'_>, kinds: &[Kind]) -> Result<usize, &'static str> {
    let mut kinds = kinds.to_vec();
    // A row has at least one lane.
    if layouts.shape(&Kind::Tuple(kinds.clone().into()))?.width() == 0 {
        kinds.push(Kind::INT);
    }
    layouts.rows(&Kind::seq(Kind::Tuple(kinds.into())))
}

/// The signature and contract of every task body: the invocation context and a
/// loan of its captured values in, an owner of its result out.
pub(super) fn signature(
    effects: &std::collections::BTreeSet<crate::native_ssa::Effect>,
) -> (Signature, Contract) {
    let signature = Signature {
        params: vec![Type::I64, Type::ROWS],
        results: vec![Type::ROWS],
        effects: effects.clone(),
        can_fail: true,
    };
    let contract = Contract {
        params: vec![Param::Scalar, Param::Read],
        results: vec![rows::OWNED],
    };
    (signature, contract)
}

/// Why a body cannot read its captured values: a slot has other lanes in the
/// program than its type has in a row.
pub(super) fn mismatch(
    body: &Body<'_>,
    layouts: &layouts::Table,
    shape: impl Fn(usize) -> Vec<Type>,
) -> Option<&'static str> {
    let lanes: Vec<_> = body.captures.iter().flat_map(|&slot| shape(slot)).collect();
    let row = layouts.shape(body.captured.item).types();
    let same = row.starts_with(&lanes);
    (!same).then_some("a captured value has no layout that tasks share")
}

/// The functions of the task bodies, in the order of their numbers.
pub(super) fn bodies(module: &Module) -> Vec<usize> {
    let bodies = module.functions.iter().enumerate();
    bodies
        .filter(|(_, function)| function.name.starts_with(BODY))
        .map(|(id, _)| id)
        .collect()
}
