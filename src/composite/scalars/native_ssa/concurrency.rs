//! Structured tasks, task groups and channels. The body of a task is a function
//! of its own, which the runtime calls on its own stack. Captured values,
//! results and messages each cross between tasks as one owner of a single row;
//! the runtime takes that owner and returns an empty one, or the message that a
//! closed channel refused. See `runtime/native_cpu/task_stacks_v1.rs`.
use super::{
    effects::Helper,
    layouts::{self, Layouts},
    sequence::{self, Cell, REFUSED},
    *,
};
use crate::FailureClass;
use crate::modules::{ChannelOp, HostOp, NetworkOp, TaskOp};

/// The phases of the control helper for `scope`.
pub(super) const OPEN: u64 = 0;
pub(super) const CLOSE: u64 = 1;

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
        | Kind::Secret(item)
        | Kind::Task(item)
        | Kind::Branded(_, _, item) => uncompared(item),
        Kind::Map(a, b) | Kind::Result(a, b) | Kind::Transition(a, b) | Kind::Stream(a, b) => {
            uncompared(a) || uncompared(b)
        }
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

/// The function of a task.
#[derive(Clone)]
pub(super) struct Body<'a> {
    pub(super) function: FunctionId,
    pub(super) block: &'a Block,
    /// Captured slots, and the item of a task that has one.
    pub(super) captures: Vec<usize>,
    pub(super) captured: Message,
    /// The value it returns, and how.
    pub(super) shape: aggregate::Shape,
    pub(super) result: Message,
    pub(super) copy: sequence::Publication,
}

/// `mapConcurrent` or `both`: a loop that asks the runtime what to do next.
#[derive(Clone)]
pub(super) struct Group<'a> {
    pub(super) control: FunctionId,
    pub(super) rights: FunctionId,
    pub(super) give: FunctionId,
    pub(super) take: FunctionId,
    /// The slot of the concurrency limit. `both` has none.
    pub(super) limit: Option<usize>,
    /// The slot of the rights.
    pub(super) named: usize,
    /// The slot that each task finds its item in, and how the source holds it.
    pub(super) item: Option<(usize, Cell)>,
    /// The number of the first body. The next body has the next number.
    pub(super) number: usize,
    pub(super) bodies: Vec<Body<'a>>,
    /// Whether one of them can have something to release.
    pub(super) brackets: bool,
    /// The slot of the deadline. The result is then an Option.
    pub(super) deadline: Option<usize>,
    pub(super) output: Output,
    pub(super) failure: SiteId,
    pub(super) invalid: SiteId,
}

impl Group<'_> {
    pub(super) fn collect(&self) -> Collect {
        Collect {
            take: self.take,
            output: self.output,
            failure: self.failure,
            invalid: self.invalid,
        }
    }
}

/// How to take values from the runtime and put each in its place.
#[derive(Clone, Copy)]
pub(super) struct Collect {
    pub(super) take: FunctionId,
    pub(super) output: Output,
    pub(super) failure: SiteId,
    pub(super) invalid: SiteId,
}

/// Where the results go, in whatever order the tasks end.
#[derive(Clone, Copy)]
pub(super) enum Output {
    /// The items of a sequence.
    Items(Cell, FunctionId, SiteId),
    /// One row that holds the result of each body, side by side.
    Row(Message),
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
        /// Whether nothing reads the ticket.
        unread: bool,
        /// Captured slots that hold a receiver, which the task then owns.
        receivers: Vec<usize>,
        body: Box<Body<'a>>,
        failure: SiteId,
    },
    Group(Box<Group<'a>>),
    /// The functions of a bracket: its body and its release.
    Bracket {
        give: FunctionId,
        number: usize,
        parts: Box<[Body<'a>; 2]>,
        failure: SiteId,
    },
    /// The functions of a serve loop: `next` and `work`.
    Serve {
        serve: FunctionId,
        number: usize,
        parts: Box<[Body<'a>; 2]>,
        failure: SiteId,
    },
    RequestStop {
        request: FunctionId,
        failure: SiteId,
    },
    /// What the release of a bracket gets, or an item of a serve loop.
    Outcome {
        outcome: FunctionId,
        message: Message,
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
    /// `joinUntil` or `receiveUntil`: a value, if there is one, and how the
    /// wait ended.
    TakeUntil {
        control: FunctionId,
        take: FunctionId,
        deadline: usize,
        message: Message,
        failure: SiteId,
    },
    /// `drainUntil`: a sequence of messages, and how the wait ended.
    Drain {
        control: FunctionId,
        deadline: usize,
        message: Message,
        /// The lanes of one message.
        width: usize,
        collect: Collect,
    },
    /// `http.receive` and `http.get`: the result crosses from the provider as a
    /// message does.
    Request {
        receive: FunctionId,
        limit: usize,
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

impl<'a> Operation<'a> {
    /// The functions of the tasks that this operation starts.
    pub(super) fn bodies(&self) -> &[Body<'a>] {
        match self {
            Self::Spawn { body, .. } => std::slice::from_ref(body),
            Self::Group(group) => &group.bodies,
            Self::Bracket { parts, .. } | Self::Serve { parts, .. } => parts.as_slice(),
            _ => &[],
        }
    }
}

impl Plan {
    /// Whether some step opens a scope for tasks: its own, or that of a group.
    pub(crate) fn opens_task_scope(&self) -> bool {
        self.steps.iter().any(|step| {
            matches!(
                step.op,
                ScalarOp::Task(TaskOp::Scope, _) | ScalarOp::TaskGroup(_)
            )
        })
    }

    /// The first step at which a started task would let others run inside its own
    /// `withFile`. `tessera run` lets none run there, and does not cancel the
    /// task. A task that owns a scope at that step can wait in both.
    pub(super) fn wait_in_file(&self, waits: impl Fn(usize) -> bool) -> Option<&Step> {
        // The bodies of scopes and of started tasks. Helpers are inlined, so the
        // smallest body around a step runs it.
        let bodies: Vec<_> = (self.steps.iter())
            .flat_map(|step| {
                let (blocks, started) = match &step.op {
                    ScalarOp::Task(TaskOp::Scope, body) => (body.as_slice(), false),
                    ScalarOp::Task(TaskOp::Spawn, body) => (body.as_slice(), true),
                    ScalarOp::TaskGroup(group) => (&group.bodies[..], true),
                    _ => (&[][..], false),
                };
                blocks.iter().map(move |block| (&block.steps, started))
            })
            .collect();
        let body = |at: usize| {
            let around = bodies.iter().filter(|(steps, _)| steps.contains(&at));
            around.min_by_key(|(steps, _)| steps.len())
        };
        self.steps.iter().enumerate().find_map(|(at, step)| {
            let ScalarOp::WithFile { body: inside, .. } = &step.op else {
                return None;
            };
            let task = body(at).filter(|(_, started)| *started)?;
            let mut steps = inside.steps.clone();
            let found = steps.find(|&at| waits(at) && body(at) == Some(task))?;
            Some(&self.steps[found])
        })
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

/// Lower a task operation. `task.openFile` is refused before this, where the
/// packaged provider is described.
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
    let (ScalarOp::Task(..)
    | ScalarOp::TaskGroup(_)
    | ScalarOp::TaskPair(_)
    | ScalarOp::PairInput(_)
    | ScalarOp::Channel(..)
    | ScalarOp::Host(HostOp::Network(NetworkOp::Receive | NetworkOp::HttpGet), _)) = step.op
    else {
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
        ($value:expr, $wrap:expr) => {
            match $value {
                Ok(value) => value,
                Err(why) => return $wrap(Err(why)),
            }
        };
        ($value:expr) => {
            admitted!($value, |why| Ok(Some(why)))
        };
    }
    // Storage for a sequence whose items come from the runtime.
    let items = |kind: &Kind, item: &aggregate::Shape, module: &mut Module, contracts: &mut _| {
        let cell = match layouts.cell(kind) {
            Some(cell) => cell,
            None => Cell::Row(admitted!(layouts.rows(kind), Ok)),
        };
        if let Cell::Row(row) = cell
            && layouts.row_shape(row).map(|row| row.types()) != Some(item.types())
        {
            return Ok(Err(layouts::CONVERT));
        }
        let (allocate, refused) =
            sequence::storage(cell, step, origin, layouts, module, contracts)?;
        Ok::<_, ExecutionFailure>(Ok(Output::Items(cell, allocate, refused)))
    };
    // The runtime calls a body by its number, in the order of declaration.
    let number = plan.steps[..index].iter().map(|step| match &step.op {
        ScalarOp::Task(TaskOp::Spawn, _) => 1,
        ScalarOp::TaskGroup(group) => group.bodies.len(),
        ScalarOp::TaskPair(pair) => pair.blocks.len(),
        _ => 0,
    });
    let number = number.sum::<usize>();
    let body = |block: &'a Block, item, name, module: &mut Module, contracts: &mut _| {
        let captures = plan.task_captures(block).into_iter().chain(item);
        let captures: Vec<_> = captures.collect();
        let kind = &plan.slots[block.result];
        let kinds: Vec<_> = captures.iter().map(|&id| plan.slots[id].clone()).collect();
        let captured = admitted!(message(&kinds, module)?, Ok);
        let result = admitted!(message(std::slice::from_ref(kind), module)?, Ok);
        let shape = admitted!(layouts.shape(kind), Ok);
        let function = module
            .declare(name, Signature::default())
            .map_err(invalid_ssa)?;
        let name = step.op.name();
        Ok::<_, ExecutionFailure>(Ok(Body {
            function,
            block,
            captures,
            captured,
            shape,
            result,
            copy: sequence::Publication::new(module, contracts, name, origin.clone(), access)?,
        }))
    };
    Ok(Some(Ok(match &step.op {
        ScalarOp::Task(TaskOp::Scope, Some(body)) => Operation::Scope {
            control: Helper::Control.declare(module, contracts)?,
            body,
            failure,
        },
        ScalarOp::Task(TaskOp::Spawn, Some(block)) => {
            let name = format!("{BODY}{}", index + 1);
            let body = admitted!(body(block, None, name, module, contracts)?);
            Operation::Spawn {
                control: Helper::Control.declare(module, contracts)?,
                rights: Helper::Rights.declare(module, contracts)?,
                give: Helper::Give.declare(module, contracts)?,
                number,
                unread: plan.continuations.unread(index),
                receivers: (body.captures.iter().copied())
                    .filter(|&slot| matches!(plan.slots[slot], Kind::Receiver(_)))
                    .collect(),
                body: Box::new(body),
                failure,
            }
        }
        ScalarOp::TaskGroup(group) => {
            let mut bodies = Vec::new();
            for (at, block) in group.bodies.iter().enumerate() {
                let name = format!("{BODY}{}.{at}", index + 1);
                bodies.push(admitted!(body(block, group.item, name, module, contracts)?));
            }
            let output = if group.op.maps() {
                let kind = match &plan.slots[index + 1] {
                    Kind::Option(kind) if group.op.timed() => kind,
                    kind => kind,
                };
                admitted!(items(kind, &bodies[0].shape, module, contracts)?)
            } else {
                let results = group
                    .bodies
                    .iter()
                    .map(|body| plan.slots[body.result].clone());
                Output::Row(admitted!(message(&results.collect::<Vec<_>>(), module)?))
            };
            let item = match group.item {
                Some(slot) => {
                    let source = &plan.slots[step.src];
                    let cell = layouts.cell(source).ok_or(super::COLLECTIONS);
                    Some((slot, admitted!(cell)))
                }
                None => None,
            };
            Operation::Group(Box::new(Group {
                control: Helper::Control.declare(module, contracts)?,
                rights: Helper::Rights.declare(module, contracts)?,
                give: Helper::Give.declare(module, contracts)?,
                take: Helper::Take.declare(module, contracts)?,
                limit: group.limit,
                named: group.rights,
                item,
                number,
                brackets: (group.bodies.iter()).any(|body| plan.brackets_in(body.steps.clone())),
                bodies,
                deadline: group.deadline,
                output,
                failure,
                invalid: sequence::invalid_cursor(step, origin, module)?,
            }))
        }
        ScalarOp::TaskPair(pair) => {
            let [first, second] = &pair.blocks;
            let name = |at| format!("{BODY}{}.{at}", index + 1);
            let first = admitted!(body(first, None, name(0), module, contracts)?);
            let second = admitted!(body(second, None, name(1), module, contracts)?);
            let parts = Box::new([first, second]);
            if pair.op.serves() {
                Operation::Serve {
                    serve: Helper::Serve.declare(module, contracts)?,
                    number,
                    parts,
                    failure,
                }
            } else {
                Operation::Bracket {
                    give: Helper::Give.declare(module, contracts)?,
                    number,
                    parts,
                    failure,
                }
            }
        }
        ScalarOp::Task(TaskOp::RequestStop, _) => Operation::RequestStop {
            request: Helper::RequestStop.declare(module, contracts)?,
            failure,
        },
        ScalarOp::PairInput(_) => Operation::Outcome {
            outcome: Helper::Outcome.declare(module, contracts)?,
            message: admitted!(message(
                std::slice::from_ref(&plan.slots[step.src]),
                module
            )?),
            failure,
        },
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
        ScalarOp::Channel(op, Some(deadline)) if op.timed() => {
            let (Kind::Task(kind) | Kind::Receiver(kind)) = &plan.slots[step.src] else {
                unreachable!("typed task ticket or channel endpoint")
            };
            let control = Helper::Control.declare(module, contracts)?;
            let take = Helper::Take.declare(module, contracts)?;
            let message = admitted!(message(std::slice::from_ref(kind), module)?);
            let deadline = *deadline;
            if *op == ChannelOp::DrainUntil {
                let shape = admitted!(layouts.shape(kind));
                let seq = Kind::seq(kind.as_ref().clone());
                Operation::Drain {
                    control,
                    deadline,
                    message,
                    width: shape.width(),
                    collect: Collect {
                        take,
                        output: admitted!(items(&seq, &shape, module, contracts)?),
                        failure,
                        invalid: sequence::invalid_cursor(step, origin, module)?,
                    },
                }
            } else {
                Operation::TakeUntil {
                    control,
                    take,
                    deadline,
                    message,
                    failure,
                }
            }
        }
        ScalarOp::Host(HostOp::Network(op), [Some(limit), _]) => {
            let helper = match op {
                NetworkOp::HttpGet => Helper::HttpGet,
                _ => Helper::HttpReceive,
            };
            let Kind::Result(request, _) = &plan.slots[index + 1] else {
                unreachable!("typed network operation")
            };
            Operation::Request {
                receive: helper.declare(module, contracts)?,
                limit: *limit,
                message: admitted!(message(std::slice::from_ref(request), module)?),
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
pub(super) fn item(layouts: &Layouts<'_>, kinds: &[Kind]) -> Result<usize, &'static str> {
    let mut kinds = kinds.to_vec();
    // A row has at least one lane.
    if layouts.shape(&Kind::Tuple(kinds.clone().into()))?.width() == 0 {
        kinds.push(Kind::INT);
    }
    layouts.crossing(&kinds)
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
