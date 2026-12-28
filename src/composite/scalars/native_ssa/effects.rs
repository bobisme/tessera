//! Opt-in ordered host calls from typed scalar plans. All authority and
//! provider behavior remain in the production `OrderedPlan`/`EffectBindings`.
use super::{
    super::{HostOp, streams::StreamOp},
    *,
};
use crate::modules::{DEFAULT_READ_LIMIT, EffectBindings, NetworkOp, OrderedPlan, ProcessOp};
use crate::native_ssa::{Effect, Verified, storage::StorageVerified};

#[path = "../../../../runtime/native_cpu/bytes_layout.rs"]
mod bytes_layout;
#[path = "../../../../runtime/native_cpu/io_errors.rs"]
mod io_errors;
mod runtime;
mod standalone;
#[allow(dead_code)] // The in-process host has no native arguments.
#[path = "../../../../runtime/native_cpu/effects_wire.rs"]
mod wire;

pub(super) use io_errors::VALUES;
pub(super) use wire::{COUNTED, STEP as METER_STEP, WORD_TOO_LONG};
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;

pub(crate) use runtime::Invocation;

/// The slots a transport passes after the context and the site.
type Arguments = [Option<usize>; 3];

#[derive(Clone, Copy)]
pub(super) enum Action {
    /// A call whose payload is a word, or nothing.
    Host {
        function: FunctionId,
        args: Arguments,
        modeled: bool,
        failure: SiteId,
    },
    /// A call that returns an independent owner of its value. The owner is
    /// empty unless the call succeeds.
    Acquire {
        function: FunctionId,
        args: Arguments,
        owner: Type,
        /// A scoped read passes an empty path; its site names the scope.
        scoped: bool,
        /// A last argument that the program left out.
        implied: Option<usize>,
        modeled: bool,
        failure: SiteId,
    },
    /// Check a stream of a file. Its value is its path, its chunk size and this
    /// step, so an unread one costs nothing but its path.
    Stream {
        function: FunctionId,
        count: usize,
        failure: SiteId,
    },
    /// Drop a stream that was not read.
    CancelStream,
    /// Consume a stream of bytes. The payload says whether the owner holds the
    /// word counts, or which limit a word exceeded.
    Count {
        function: FunctionId,
        limits: usize,
        failure: SiteId,
    },
    /// Look up a text. The payload says whether the owner holds a value.
    Find {
        function: FunctionId,
        failure: SiteId,
    },
    /// A call with at most one word whose payload is a word, or nothing.
    Ask {
        control: FunctionId,
        word: Option<usize>,
        failure: SiteId,
    },
    /// The text form of a path that is made from a String.
    Name {
        function: FunctionId,
        failure: SiteId,
    },
    /// The text that one or two paths make. It may have an error.
    Paths {
        function: FunctionId,
        child: Option<usize>,
        modeled: bool,
        failure: SiteId,
    },
    /// Borrow the argument as text, or return the modeled error.
    Decode {
        function: FunctionId,
        failure: SiteId,
    },
    Open {
        function: FunctionId,
        control: FunctionId,
        failure: SiteId,
    },
    Control {
        control: FunctionId,
        failure: SiteId,
    },
}

impl Action {
    /// Whether the call does not reach a provider.
    pub(super) fn is_pure(self) -> bool {
        matches!(
            self,
            Self::Decode { .. } | Self::Name { .. } | Self::Paths { .. } | Self::CancelStream
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Helper {
    Text,
    TwoTexts,
    TextWord,
    Control,
    TextBytes,
    Bytes,
    Arguments,
    OwnText,
    Chunks,
    Counts,
    Decode,
    ErrorText,
    /// The address and length of that text, for the words of a failure.
    KeepError,
    /// The text of a value that holds I/O failures.
    Show,
    /// Hand over the captured values of a task, or a message.
    Give,
    /// Take the result of a task, or a message.
    Take,
    Rights,
    /// How the body of a bracket ended, or the item of a serve loop.
    Outcome,
    /// Run a serve loop: the number and the captured values of each function. It
    /// reads those in every round, so the caller keeps them.
    Serve,
    RequestStop,
    NetRead,
    NetWrite,
    HttpReceive,
    HttpRespond,
    NetResolve,
    HttpGet,
    StdinText,
    StdinBytes,
    EnvGet,
    WriteText,
    Rename,
    SystemSeed,
    SeedRefused,
    PathJoin,
    PathDisplay,
}

const SERVE: &str = "nc_task_serve_v1";
const REQUEST_STOP: &str = "nc_task_request_stop_v1";

/// Whether the program has a serve loop, or asks itself to stop.
pub(crate) fn uses_loops(module: crate::native_ssa::Verified<'_>) -> bool {
    let functions = &module.functions;
    functions
        .iter()
        .any(|f| [SERVE, REQUEST_STOP].contains(&f.name.as_str()))
}

/// Whether the program joins or shows paths.
pub(crate) fn uses_paths(module: crate::native_ssa::Verified<'_>) -> bool {
    let helpers = [Helper::PathJoin, Helper::PathDisplay].map(|helper| helper.spec().0);
    let functions = &module.functions;
    functions.iter().any(|f| helpers.contains(&f.name.as_str()))
}

impl Helper {
    const ALL: [Self; 35] = [
        Self::Text,
        Self::TwoTexts,
        Self::TextWord,
        Self::Control,
        Self::TextBytes,
        Self::Bytes,
        Self::Arguments,
        Self::OwnText,
        Self::Chunks,
        Self::Counts,
        Self::Decode,
        Self::ErrorText,
        Self::KeepError,
        Self::Show,
        Self::Give,
        Self::Take,
        Self::Rights,
        Self::Outcome,
        Self::Serve,
        Self::RequestStop,
        Self::NetRead,
        Self::NetWrite,
        Self::HttpReceive,
        Self::HttpRespond,
        Self::NetResolve,
        Self::HttpGet,
        Self::StdinText,
        Self::StdinBytes,
        Self::EnvGet,
        Self::WriteText,
        Self::Rename,
        Self::SystemSeed,
        Self::SeedRefused,
        Self::PathJoin,
        Self::PathDisplay,
    ];

    fn spec(self) -> (&'static str, Signature, Contract) {
        const WORD: Type = Type::I64;
        let (name, params, value): (_, &[_], _) = match self {
            Self::Text => ("nc_effect_text_v1", &[Type::TEXT], None),
            Self::TwoTexts => ("nc_effect_two_texts_v1", &[Type::TEXT, Type::TEXT], None),
            Self::TextWord => ("nc_effect_text_word_v1", &[Type::TEXT, WORD], None),
            Self::Control => ("nc_effect_control_v1", &[WORD; 3], None),
            Self::TextBytes => ("nc_effect_text_bytes_v1", &[Type::TEXT, Type::BYTES], None),
            Self::Bytes => (
                "nc_effect_bytes_v1",
                &[Type::TEXT, WORD],
                Some((Type::BYTES, crate::native_ssa::bytes::OWNED)),
            ),
            Self::Arguments => ("nc_effect_args_v1", &[], Some((Type::ROWS, rows::OWNED))),
            Self::Chunks => (
                "nc_effect_chunks_v1",
                &[Type::TEXT, WORD, WORD, WORD],
                Some((Type::ROWS, rows::OWNED)),
            ),
            Self::Counts => (
                "nc_effect_counts_v1",
                &[Type::TEXT, WORD, WORD, WORD, WORD, WORD],
                Some((Type::ROWS, rows::OWNED)),
            ),
            Self::OwnText => (
                "nc_effect_own_text_v1",
                &[Type::TEXT, WORD],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            // The text borrows from the argument, or is empty on failure.
            Self::Decode => (
                "nc_effect_decode_v1",
                &[Type::TEXT],
                Some((Type::TEXT, ResultMode::View(2))),
            ),
            Self::ErrorText => (
                "nc_effect_error_text_v1",
                &[WORD],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            Self::KeepError => (crate::native_ssa::text::KEEP_ERROR, &[WORD], None),
            Self::Show => (
                "nc_effect_show_v1",
                &[Type::ROWS, Type::TEXT],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            Self::Give => (
                "nc_task_give_v1",
                &[WORD, Type::ROWS],
                Some((Type::ROWS, rows::OWNED)),
            ),
            Self::Take => (
                "nc_task_take_v1",
                &[WORD, Type::TEXT, WORD],
                Some((Type::ROWS, rows::OWNED)),
            ),
            Self::Rights => ("nc_task_rights_v1", &[Type::ROWS], None),
            // The runtime keeps the value as long as the captured values of the
            // release, so it counts as a part of them.
            Self::Outcome => (
                "nc_task_outcome_v1",
                &[Type::ROWS, Type::TEXT, WORD],
                Some((Type::ROWS, ResultMode::View(2))),
            ),
            Self::Serve => (SERVE, &[WORD, Type::ROWS, WORD, Type::ROWS], None),
            Self::RequestStop => (REQUEST_STOP, &[], None),
            Self::StdinText => (
                "nc_stdin_text_v1",
                &[WORD],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            Self::StdinBytes => (
                "nc_stdin_bytes_v1",
                &[WORD],
                Some((Type::BYTES, crate::native_ssa::bytes::OWNED)),
            ),
            Self::EnvGet => (
                "nc_env_get_v1",
                &[Type::TEXT],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            Self::WriteText => ("nc_fs_write_text_v1", &[Type::TEXT, Type::TEXT], None),
            Self::Rename => ("nc_fs_rename_v1", &[Type::TEXT, Type::TEXT], None),
            Self::SystemSeed => (
                "nc_random_system_v1",
                &[],
                Some((Type::BYTES, crate::native_ssa::bytes::OWNED)),
            ),
            Self::SeedRefused => ("nc_random_refused_v1", &[WORD], None),
            Self::PathJoin => (
                "nc_path_join_v1",
                &[Type::TEXT; 2],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            Self::PathDisplay => (
                "nc_path_display_v1",
                &[Type::TEXT],
                Some((Type::TEXT, crate::native_ssa::text::OWNED_TEXT)),
            ),
            Self::NetRead => (
                "nc_net_read_v1",
                &[WORD; 2],
                Some((Type::BYTES, crate::native_ssa::bytes::OWNED)),
            ),
            Self::NetWrite => ("nc_net_write_v1", &[WORD, Type::BYTES], None),
            Self::HttpReceive => (
                "nc_http_receive_v1",
                &[WORD, WORD, Type::TEXT, WORD],
                Some((Type::ROWS, rows::OWNED)),
            ),
            Self::HttpRespond => ("nc_http_respond_v1", &[WORD, WORD, Type::BYTES], None),
            Self::NetResolve => (
                "nc_net_resolve_v1",
                &[Type::TEXT, WORD],
                Some((Type::ROWS, rows::OWNED)),
            ),
            Self::HttpGet => (
                "nc_http_get_v1",
                &[Type::TEXT, WORD, Type::TEXT, WORD],
                Some((Type::ROWS, rows::OWNED)),
            ),
        };
        // Every call starts with the invocation context and the step.
        let params: Vec<_> = [WORD, WORD].iter().chain(params).copied().collect();
        let modes = params.iter().map(|&ty| {
            if matches!(ty, Type::Buffer(_)) {
                match self {
                    Self::Give => Param::Take(crate::native_ssa::storage::Owner::Unique),
                    _ => Param::Read,
                }
            } else {
                Param::Scalar
            }
        });
        let contract = Contract {
            params: modes.collect(),
            results: [ResultMode::Scalar; 2]
                .into_iter()
                .chain(value.map(|(_, mode)| mode))
                .collect(),
        };
        let signature = Signature {
            params,
            results: [WORD; 2]
                .into_iter()
                .chain(value.map(|(ty, _)| ty))
                .collect(),
            effects: [Effect::Host].into(),
            can_fail: false,
        };
        (name, signature, contract)
    }

    pub(super) fn declare(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, ExecutionFailure> {
        let (name, signature, contract) = self.spec();
        if let Some(index) = module
            .functions
            .iter()
            .position(|function| function.name == name)
        {
            return Ok(FunctionId(index));
        }
        let id = module.declare(name, signature).map_err(invalid_ssa)?;
        contracts.insert(id, contract);
        Ok(id)
    }
}

/// A host for the general value profile. Its effects lower to calls that
/// carry one hidden argument, the invocation context.
pub(super) struct EffectPlan<'a> {
    source: &'a Plan,
    /// Report each source step first, for a provider that meters them. The
    /// packaged provider does not, so its loops make no such call.
    pub(super) metered: bool,
    /// For each step what [`stopping`] says. Empty if metered.
    stops: Vec<Option<usize>>,
}

/// Whether the runtime has this operation in a form that stops the program instead of
/// giving an `Err`. `standalone::without_error` names it.
fn has_stopping_form(op: HostOp) -> bool {
    matches!(
        op,
        HostOp::Print
            | HostOp::TryPrint
            | HostOp::TryReadText
            | HostOp::TryReadBytes
            | HostOp::TryWriteText
            | HostOp::TryRename
    )
}

/// For each step the `must` that takes its result, if the step can stop the program
/// itself instead: with the words and the place of that `must`, for a fraction of
/// the code. It is the next step of the same region and the only reader, so nothing
/// happens between the two, and no program can tell.
pub(super) fn stopping(source: &Plan) -> Vec<Option<usize>> {
    let mut readers = vec![0; source.slots.len()];
    let mut starts = vec![false; source.steps.len() + 1];
    for step in &source.steps {
        for block in step.op.nested() {
            starts[block.steps.start] = true;
            readers[block.result] += 1;
        }
        super::super::flow::operands(step).for_each(|slot| readers[slot] += 1);
    }
    for &(_, slot) in &source.outputs {
        readers[slot] += 1;
    }
    let steps = source.steps.iter().enumerate();
    steps
        .map(|(index, step)| {
            let (slot, must) = (index + 1, index + 1);
            let ScalarOp::Host(op, _) = step.op else {
                return None;
            };
            let next = source.steps.get(must)?;
            let holds = has_stopping_form(op)
                && matches!(next.op, ScalarOp::Sum(super::super::Sum::Must))
                && next.src == slot
                && readers[slot] == 1
                && !starts[must];
            holds.then_some(must)
        })
        .collect()
}

impl<'a> EffectPlan<'a> {
    pub(super) fn new(source: &'a Plan, metered: bool) -> Self {
        let stops = if metered { vec![] } else { stopping(source) };
        Self {
            source,
            metered,
            stops,
        }
    }

    /// Whether this step stops the program at its own error.
    fn stops(&self, index: usize) -> bool {
        self.stops.get(index).is_some_and(Option::is_some)
    }

    /// Whether this step is a `must` whose value is there for certain.
    pub(super) fn is_given(&self, index: usize) -> bool {
        index
            .checked_sub(1)
            .is_some_and(|before| self.stops(before))
    }

    pub(super) fn hidden_input() -> aggregate::Shape {
        aggregate::Shape::Leaf(Type::I64)
    }

    pub(super) fn meter(
        module: &mut Module,
        contracts: &mut Contracts,
        origin: crate::native_ssa::OriginId,
    ) -> Result<(FunctionId, SiteId), ExecutionFailure> {
        let control = Helper::Control.declare(module, contracts)?;
        let failure = module
            .add_failure_site(FailureSite {
                class: crate::FailureClass::HostAbort,
                operation: "source step".into(),
                message: None,
                origin: Some(origin),
            })
            .map_err(invalid_ssa)?;
        Ok((control, failure))
    }

    pub(super) fn operation(
        &self,
        index: usize,
        origin: &Origin,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Option<Action>, ExecutionFailure> {
        let step = &self.source.steps[index];
        let input = &self.source.slots[step.src];
        // Only the packaged provider knows the text form of a path.
        let text = *input == Kind::String || *input == Kind::Path && !self.metered;
        let returns = |op: HostOp| op.returns_result() && !self.stops(index);
        let site = |module: &mut Module| {
            let origin = module.add_origin(origin.clone());
            module
                .add_failure_site(FailureSite {
                    class: crate::FailureClass::Diagnostic,
                    operation: step.op.name().into(),
                    message: None,
                    origin: Some(origin),
                })
                .map_err(invalid_ssa)
        };
        let host = |helper: Helper,
                    second: Option<usize>,
                    modeled: bool,
                    module: &mut Module,
                    contracts: &mut Contracts| {
            Ok::<_, ExecutionFailure>(Action::Host {
                function: helper.declare(module, contracts)?,
                args: [Some(step.src), second, None],
                modeled,
                failure: site(module)?,
            })
        };
        Ok(Some(match step.op {
            ScalarOp::Host(
                op @ (HostOp::Print | HostOp::TryPrint | HostOp::PrintOrFail | HostOp::PrintError),
                _,
            ) => host(Helper::Text, None, returns(op), module, contracts)?,
            ScalarOp::Host(
                op @ (HostOp::WriteText | HostOp::TryWriteText),
                [Some(second), None],
            ) if text => host(
                if self.metered {
                    Helper::TwoTexts
                } else {
                    Helper::WriteText
                },
                Some(second),
                returns(op),
                module,
                contracts,
            )?,
            ScalarOp::Host(op @ (HostOp::Rename | HostOp::TryRename), [Some(second), None])
                if text && !self.metered =>
            {
                host(Helper::Rename, Some(second), returns(op), module, contracts)?
            }
            ScalarOp::Host(HostOp::ReplaceFileAtomic, [Some(second), None]) if text => {
                host(Helper::TextBytes, Some(second), true, module, contracts)?
            }
            ScalarOp::Host(
                op @ (HostOp::ReadBytes | HostOp::TryReadBytes),
                [Some(limit), None],
            ) if text => Action::Acquire {
                function: Helper::Bytes.declare(module, contracts)?,
                args: [Some(step.src), Some(limit), None],
                owner: Type::BYTES,
                scoped: false,
                implied: None,
                modeled: returns(op),
                failure: site(module)?,
            },
            // Only the packaged provider returns text that it read.
            ScalarOp::Host(op @ (HostOp::ReadText | HostOp::TryReadText), [limit, None])
                if text && !self.metered =>
            {
                Action::Acquire {
                    function: Helper::OwnText.declare(module, contracts)?,
                    args: [Some(step.src), limit, None],
                    owner: Type::TEXT,
                    scoped: false,
                    implied: limit.is_none().then_some(DEFAULT_READ_LIMIT),
                    modeled: returns(op),
                    failure: site(module)?,
                }
            }
            // Only the packaged provider has standard input.
            ScalarOp::Host(op @ (HostOp::ReadStdinText | HostOp::ReadStdinBytes), _)
                if !self.metered =>
            {
                let (helper, owner) = match op {
                    HostOp::ReadStdinText => (Helper::StdinText, Type::TEXT),
                    _ => (Helper::StdinBytes, Type::BYTES),
                };
                Action::Acquire {
                    function: helper.declare(module, contracts)?,
                    args: [Some(step.src), None, None],
                    owner,
                    scoped: false,
                    implied: None,
                    modeled: true,
                    failure: site(module)?,
                }
            }
            ScalarOp::Host(HostOp::Process(ProcessOp::PathFromText), _) if !self.metered => {
                Action::Name {
                    function: Helper::OwnText.declare(module, contracts)?,
                    failure: site(module)?,
                }
            }
            // Only the packaged provider returns arguments as native storage.
            ScalarOp::Host(HostOp::Process(ProcessOp::Args), _) if !self.metered => {
                Action::Acquire {
                    function: Helper::Arguments.declare(module, contracts)?,
                    args: [None; 3],
                    owner: Type::ROWS,
                    scoped: false,
                    implied: None,
                    modeled: true,
                    failure: site(module)?,
                }
            }
            // Only the packaged provider has a source of seeds.
            ScalarOp::Host(HostOp::SystemSeed, _) if !self.metered => Action::Acquire {
                function: Helper::SystemSeed.declare(module, contracts)?,
                args: [None; 3],
                owner: Type::BYTES,
                scoped: false,
                implied: None,
                modeled: true,
                failure: site(module)?,
            },
            // Only the packaged provider knows the text form of a value.
            ScalarOp::Host(HostOp::Process(ProcessOp::EnvGet), _) if !self.metered => {
                Action::Find {
                    function: Helper::EnvGet.declare(module, contracts)?,
                    failure: site(module)?,
                }
            }
            ScalarOp::Host(
                HostOp::Process(op @ (ProcessOp::Join | ProcessOp::Display)),
                [child, _],
            ) if !self.metered => {
                let helper = match op {
                    ProcessOp::Join => Helper::PathJoin,
                    _ => Helper::PathDisplay,
                };
                Action::Paths {
                    function: helper.declare(module, contracts)?,
                    child,
                    modeled: op.returns_result(),
                    failure: site(module)?,
                }
            }
            ScalarOp::Host(HostOp::Process(ProcessOp::Decode), _) if !self.metered => {
                Action::Decode {
                    function: Helper::Decode.declare(module, contracts)?,
                    failure: site(module)?,
                }
            }
            // Only the packaged provider has a clock.
            ScalarOp::Host(
                HostOp::Time(
                    op @ (TimeOp::WallNow
                    | TimeOp::MonotonicNow
                    | TimeOp::Sleep
                    | TimeOp::SleepUntil),
                ),
                _,
            ) if !self.metered => Action::Ask {
                control: Helper::Control.declare(module, contracts)?,
                word: matches!(op, TimeOp::Sleep | TimeOp::SleepUntil).then_some(step.src),
                failure: site(module)?,
            },
            // Only the packaged provider has sockets. `receive` and `get` return
            // a row, whose layout `concurrency::operation` knows.
            ScalarOp::Host(HostOp::Network(op), args) if !self.metered => match (op, args) {
                (NetworkOp::Connect | NetworkOp::Listen, _) => {
                    host(Helper::Text, None, true, module, contracts)?
                }
                (NetworkOp::Accept | NetworkOp::Close, _) => Action::Control {
                    control: Helper::Control.declare(module, contracts)?,
                    failure: site(module)?,
                },
                (NetworkOp::Read, [Some(limit), _]) => Action::Acquire {
                    function: Helper::NetRead.declare(module, contracts)?,
                    args: [Some(step.src), Some(limit), None],
                    owner: Type::BYTES,
                    scoped: false,
                    implied: None,
                    modeled: true,
                    failure: site(module)?,
                },
                (NetworkOp::Resolve, [Some(port), _]) => Action::Acquire {
                    function: Helper::NetResolve.declare(module, contracts)?,
                    args: [Some(step.src), Some(port), None],
                    owner: Type::ROWS,
                    scoped: false,
                    implied: None,
                    modeled: true,
                    failure: site(module)?,
                },
                (NetworkOp::Write, [Some(bytes), _]) => {
                    host(Helper::NetWrite, Some(bytes), true, module, contracts)?
                }
                (NetworkOp::Respond, [Some(status), Some(body)]) => Action::Host {
                    function: Helper::HttpRespond.declare(module, contracts)?,
                    args: [Some(step.src), Some(status), Some(body)],
                    modeled: true,
                    failure: site(module)?,
                },
                _ => return Ok(None),
            },
            ScalarOp::WithFile { .. } if text => Action::Open {
                function: Helper::Text.declare(module, contracts)?,
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
            },
            ScalarOp::ReadUpTo { .. } => Action::Acquire {
                function: Helper::Bytes.declare(module, contracts)?,
                args: [Some(step.src), None, None],
                owner: Type::BYTES,
                scoped: true,
                implied: None,
                modeled: true,
                failure: site(module)?,
            },
            ScalarOp::Stream(StreamOp::File { count }) if text => Action::Stream {
                function: Helper::TextWord.declare(module, contracts)?,
                count,
                failure: site(module)?,
            },
            ScalarOp::Stream(StreamOp::Take(bound)) if file_stream(input) => Action::Acquire {
                function: Helper::Chunks.declare(module, contracts)?,
                args: [Some(step.src), Some(bound), None],
                owner: Type::ROWS,
                scoped: false,
                implied: None,
                modeled: true,
                failure: site(module)?,
            },
            // Only the runtime of a package can index the table.
            ScalarOp::Stream(StreamOp::WordFrequencies(limits))
                if file_stream(input) && !self.metered =>
            {
                Action::Count {
                    function: Helper::Counts.declare(module, contracts)?,
                    limits,
                    failure: site(module)?,
                }
            }
            ScalarOp::Stream(StreamOp::Cancel) if file_stream(input) => Action::CancelStream,
            _ => return Ok(None),
        }))
    }
}

/// The call that returns the text of an interned error.
pub(super) fn error_text(
    origin: &Origin,
    operation: &str,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    let message = Some("invalid native I/O error");
    let class = crate::FailureClass::HostAbort;
    Ok((
        Helper::ErrorText.declare(module, contracts)?,
        sequence::site(module, origin, class, operation, message)?,
    ))
}

/// Gives the text of an I/O failure for the words of a failure.
pub(super) fn keep_error(
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<FunctionId, ExecutionFailure> {
    Helper::KeepError.declare(module, contracts)
}

/// The same for a value that holds I/O failures.
pub(super) fn show(
    origin: &Origin,
    operation: &str,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    let (_, failure) = error_text(origin, operation, module, contracts)?;
    Ok((Helper::Show.declare(module, contracts)?, failure))
}

/// Says why `seedKey` has no key.
pub(super) fn seed_refused(
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<FunctionId, ExecutionFailure> {
    Helper::SeedRefused.declare(module, contracts)
}

pub(super) fn file_stream(kind: &Kind) -> bool {
    matches!(kind, Kind::Stream(item, error) if **item == Kind::Bytes && **error == Kind::IoError)
}

pub(super) fn byte_sequence(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(item) if **item == Kind::Bytes)
}

impl OrderedPlan<'_> {
    /// Consume the verified private entry plus its invocation context. This
    /// boundary neither runs the interpreter nor selects a fallback.
    #[allow(dead_code)]
    pub(crate) fn with_native_effects<T>(
        &self,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId, Invocation<'_>) -> T,
    ) -> Result<T, ExecutionFailure> {
        let linked = self.linked();
        let source = self.scalar_plan();
        for kind in source.inputs.iter().chain(&source.output_kinds) {
            if !runtime::can_publish(kind) {
                return Err(linked.execution_failure(unsupported(
                    "entry",
                    format!("the in-process effect boundary does not admit {kind}"),
                )));
            }
        }
        self.lower_effects(true, |verified, entry| {
            consume(
                verified,
                entry,
                Invocation {
                    ordered: self,
                    source,
                    module: verified.ssa(),
                    entry,
                },
            )
        })
    }

    fn lower_effects<T>(
        &self,
        metered: bool,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        let source = self.scalar_plan();
        let plan = EffectPlan::new(source, metered);
        let (module, entry, contracts) = source.lower_native(
            Some(self.linked()),
            super::Profile::Values(Some(&plan)),
            None,
        )?;
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(text::invalid_storage)?;
        Ok(consume(verified, entry))
    }
}

/// Every approved helper of an entry with effects.
fn admitted_helpers<'a>(
    module: Verified<'a>,
    include: impl Fn(&str) -> bool,
) -> Vec<(&'a str, &'a Signature)> {
    static SPECS: std::sync::LazyLock<[(&str, Signature, Contract); Helper::ALL.len()]> =
        std::sync::LazyLock::new(|| Helper::ALL.map(Helper::spec));
    let mut admitted = crate::native_ssa::launcher::flat::admitted(module);
    admitted.extend(SPECS.iter().filter_map(|(name, signature, _)| {
        (include(name)
            && module
                .functions
                .iter()
                .any(|f| f.body.is_none() && f.name == *name && f.signature == *signature))
        .then_some((*name, signature))
    }));
    admitted
}

#[cfg(test)]
pub(crate) fn admitted<'a>(module: Verified<'a>) -> Vec<(&'a str, &'a Signature)> {
    admitted_helpers(module, |_| true)
}

/// The transports exported by the packaged provider launcher.
pub(crate) fn admitted_standalone<'a>(module: Verified<'a>) -> Vec<(&'a str, &'a Signature)> {
    admitted_helpers(module, |name| name != "nc_effect_two_texts_v1")
}
