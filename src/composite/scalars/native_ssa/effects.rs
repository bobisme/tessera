//! Opt-in ordered host calls from typed scalar plans. All authority and
//! provider behavior remain in the production `OrderedPlan`/`EffectBindings`.
use super::{
    super::{HostOp, TextOp, streams::StreamOp},
    *,
};
use crate::modules::{EffectBindings, OrderedPlan, ProcessOp};
use crate::native_ssa::{Effect, Verified, storage::StorageVerified};

#[path = "../../../../runtime/native_cpu/bytes_layout.rs"]
mod bytes_layout;
mod runtime;
mod standalone;
#[allow(dead_code)] // The in-process host has no native arguments.
#[path = "../../../../runtime/native_cpu/effects_wire.rs"]
mod wire;

pub(super) use wire::{SAME as SAME_ERROR, STEP as METER_STEP};
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;

pub(crate) use runtime::Invocation;

/// The slots a transport passes after the context and the site.
type Arguments = [Option<usize>; 2];

#[derive(Clone, Copy)]
pub(super) enum Action {
    /// A call whose payload is a word: nothing, or a handle.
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
        modeled: bool,
        failure: SiteId,
    },
    /// A call without arguments whose payload is a word.
    Ask {
        control: FunctionId,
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
        extra: Option<usize>,
    },
    /// The length of a byte sequence held by the invocation.
    Measure {
        control: FunctionId,
        failure: SiteId,
    },
}

impl Action {
    /// Whether the call neither reaches a provider nor consumes a stream.
    pub(super) fn is_pure(self) -> bool {
        matches!(self, Self::Measure { .. } | Self::Decode { .. })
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
    Decode,
    ErrorText,
    /// Hand over the captured values of a task, or a message.
    Give,
    /// Take the result of a task, or a message.
    Take,
    Rights,
}

impl Helper {
    const ALL: [Self; 12] = [
        Self::Text,
        Self::TwoTexts,
        Self::TextWord,
        Self::Control,
        Self::TextBytes,
        Self::Bytes,
        Self::Arguments,
        Self::Decode,
        Self::ErrorText,
        Self::Give,
        Self::Take,
        Self::Rights,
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
}

impl<'a> EffectPlan<'a> {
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
        let text = *input == Kind::String;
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
                args: [Some(step.src), second],
                modeled,
                failure: site(module)?,
            })
        };
        Ok(Some(match step.op {
            ScalarOp::Host(
                op @ (HostOp::Print | HostOp::TryPrint | HostOp::PrintOrFail | HostOp::PrintError),
                _,
            ) => host(Helper::Text, None, op.returns_result(), module, contracts)?,
            ScalarOp::Host(
                op @ (HostOp::WriteText | HostOp::TryWriteText),
                [Some(second), None],
            ) if text => host(
                Helper::TwoTexts,
                Some(second),
                op.returns_result(),
                module,
                contracts,
            )?,
            ScalarOp::Host(HostOp::ReplaceFileAtomic, [Some(second), None]) if text => {
                host(Helper::TextBytes, Some(second), true, module, contracts)?
            }
            ScalarOp::Host(
                op @ (HostOp::ReadBytes | HostOp::TryReadBytes),
                [Some(limit), None],
            ) if text => Action::Acquire {
                function: Helper::Bytes.declare(module, contracts)?,
                args: [Some(step.src), Some(limit)],
                owner: Type::BYTES,
                scoped: false,
                modeled: op.returns_result(),
                failure: site(module)?,
            },
            // Only the packaged provider returns arguments as native storage.
            ScalarOp::Host(HostOp::Process(ProcessOp::Args), _) if !self.metered => {
                Action::Acquire {
                    function: Helper::Arguments.declare(module, contracts)?,
                    args: [None; 2],
                    owner: Type::ROWS,
                    scoped: false,
                    modeled: true,
                    failure: site(module)?,
                }
            }
            ScalarOp::Host(HostOp::Process(ProcessOp::Decode), _) if !self.metered => {
                Action::Decode {
                    function: Helper::Decode.declare(module, contracts)?,
                    failure: site(module)?,
                }
            }
            // Only the packaged provider reads a clock.
            ScalarOp::Host(HostOp::Time(TimeOp::WallNow), _) if !self.metered => Action::Ask {
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
            },
            ScalarOp::WithFile { .. } if text => Action::Open {
                function: Helper::Text.declare(module, contracts)?,
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
            },
            ScalarOp::ReadUpTo { .. } => Action::Acquire {
                function: Helper::Bytes.declare(module, contracts)?,
                args: [Some(step.src), None],
                owner: Type::BYTES,
                scoped: true,
                modeled: true,
                failure: site(module)?,
            },
            ScalarOp::Stream(StreamOp::File { count }) if text => {
                host(Helper::TextWord, Some(count), false, module, contracts)?
            }
            ScalarOp::Stream(StreamOp::Take(bound)) if file_stream(input) => Action::Control {
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
                extra: Some(bound),
            },
            ScalarOp::Stream(StreamOp::Cancel) if file_stream(input) => Action::Control {
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
                extra: None,
            },
            ScalarOp::Text(TextOp::Length, _) if byte_sequence(input) => Action::Measure {
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
            },
            _ => return Ok(None),
        }))
    }
}

/// The call that compares two interned errors, and the site of an invalid one.
pub(super) fn compare_errors(
    origin: &Origin,
    operation: &str,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    on_errors(Helper::Control, origin, operation, module, contracts)
}

/// The call that returns the text of an interned error.
pub(super) fn error_text(
    origin: &Origin,
    operation: &str,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    on_errors(Helper::ErrorText, origin, operation, module, contracts)
}

fn on_errors(
    helper: Helper,
    origin: &Origin,
    operation: &str,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    let message = Some("invalid native I/O error");
    let class = crate::FailureClass::HostAbort;
    Ok((
        helper.declare(module, contracts)?,
        sequence::site(module, origin, class, operation, message)?,
    ))
}

/// Values that stay in the invocation, behind a handle.
pub(super) fn held(kind: &Kind) -> bool {
    file_stream(kind) || byte_sequence(kind)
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
        let plan = EffectPlan { source, metered };
        let (module, entry, contracts) = source.lower_native(
            Some(self.linked()),
            None,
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
fn admitted_helpers(
    module: Verified<'_>,
    include: impl Fn(&str) -> bool,
) -> Vec<(&'static str, &'static Signature)> {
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
pub(crate) fn admitted(module: Verified<'_>) -> Vec<(&'static str, &'static Signature)> {
    admitted_helpers(module, |_| true)
}

/// The transports exported by the packaged provider launcher.
pub(crate) fn admitted_standalone(module: Verified<'_>) -> Vec<(&'static str, &'static Signature)> {
    admitted_helpers(module, |name| {
        !matches!(name, "nc_effect_two_texts_v1" | "nc_effect_text_bytes_v1")
    })
}
