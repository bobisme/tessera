//! Opt-in ordered host calls from typed scalar plans. All authority and
//! provider behavior remain in the production `OrderedPlan`/`EffectBindings`.
use super::{
    super::{HostOp, TextOp, streams::StreamOp},
    *,
};
use crate::modules::{EffectBindings, OrderedPlan};
use crate::native_ssa::{Effect, Verified, storage::StorageVerified};

mod runtime;
mod standalone;
#[path = "../../../../runtime/native_cpu/effects_wire.rs"]
mod wire;

pub(super) use wire::STEP as METER_STEP;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;

pub(crate) use runtime::Invocation;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Literal(usize),
    Host {
        function: FunctionId,
        second: Option<usize>,
        modeled: bool,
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
    /// The length of a value held by the invocation.
    Measure {
        control: FunctionId,
        failure: SiteId,
    },
}

impl Action {
    /// Whether the call neither reaches a provider nor consumes a stream.
    pub(super) fn is_pure(self) -> bool {
        matches!(self, Self::Literal(_) | Self::Measure { .. })
    }
}

#[derive(Clone, Copy)]
enum Helper {
    Text,
    TwoTexts,
    TextWord,
    Control,
}

impl Helper {
    fn spec(self) -> (&'static str, Signature) {
        let (name, params) = match self {
            Self::Text => ("nc_effect_text_v1", vec![Type::I64, Type::I64, Type::TEXT]),
            Self::TwoTexts => (
                "nc_effect_two_texts_v1",
                vec![Type::I64, Type::I64, Type::TEXT, Type::TEXT],
            ),
            Self::TextWord => (
                "nc_effect_text_word_v1",
                vec![Type::I64, Type::I64, Type::TEXT, Type::I64],
            ),
            Self::Control => ("nc_effect_control_v1", vec![Type::I64; 5]),
        };
        (
            name,
            Signature {
                params,
                results: vec![Type::I64; 2],
                effects: [Effect::Host].into(),
                can_fail: false,
            },
        )
    }

    fn declare(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, ExecutionFailure> {
        let (name, signature) = self.spec();
        if let Some(index) = module
            .functions
            .iter()
            .position(|function| function.name == name)
        {
            return Ok(FunctionId(index));
        }
        let params = signature
            .params
            .iter()
            .map(|&ty| {
                if ty == Type::TEXT {
                    Param::Read
                } else {
                    Param::Scalar
                }
            })
            .collect();
        let id = module.declare(name, signature).map_err(invalid_ssa)?;
        contracts.insert(
            id,
            Contract {
                params,
                results: vec![ResultMode::Scalar; 2],
            },
        );
        Ok(id)
    }
}

pub(super) struct EffectPlan<'a> {
    source: &'a Plan,
    literals: Vec<&'a str>,
    literal_slots: std::collections::BTreeMap<usize, usize>,
}

impl<'a> EffectPlan<'a> {
    fn new(source: &'a Plan) -> Result<Self, ExecutionFailure> {
        for kind in &source.inputs {
            if !matches!(kind, Kind::String | Kind::Bytes) && plain_type(kind).is_none() {
                return Err(unsupported(
                    "entry",
                    format!("unsupported native effect input {kind}"),
                ));
            }
        }
        if source
            .output_kinds
            .iter()
            .any(|kind| !runtime::can_publish(kind))
        {
            return Err(unsupported(
                "entry",
                "native effects cannot publish this result layout",
            ));
        }
        let mut literals = Vec::new();
        let mut literal_slots = std::collections::BTreeMap::new();
        for (index, step) in source.steps.iter().enumerate() {
            if let ScalarOp::Constant(Scalar::String(text), _) = &step.op {
                literal_slots.insert(index, source.inputs.len() + 1 + literals.len());
                literals.push(text.as_ref());
            }
        }
        Ok(Self {
            source,
            literals,
            literal_slots,
        })
    }

    pub(super) fn hidden_inputs(&self) -> impl Iterator<Item = aggregate::Shape> {
        std::iter::once(aggregate::Shape::Leaf(Type::I64)).chain(
            self.literals
                .iter()
                .map(|_| aggregate::Shape::Leaf(Type::TEXT)),
        )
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
        if let Some(&argument) = self.literal_slots.get(&index) {
            return Ok(Some(Action::Literal(argument)));
        }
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
        Ok(Some(match step.op {
            ScalarOp::Host(
                op @ (HostOp::Print | HostOp::TryPrint | HostOp::PrintOrFail | HostOp::PrintError),
                _,
            ) => Action::Host {
                function: Helper::Text.declare(module, contracts)?,
                second: None,
                modeled: op.returns_result(),
                failure: site(module)?,
            },
            ScalarOp::Host(
                op @ (HostOp::WriteText | HostOp::TryWriteText),
                [Some(second), None],
            ) if self.source.slots[step.src] == Kind::String => Action::Host {
                function: Helper::TwoTexts.declare(module, contracts)?,
                second: Some(second),
                modeled: op.returns_result(),
                failure: site(module)?,
            },
            ScalarOp::Host(
                op @ (HostOp::ReplaceFileAtomic | HostOp::ReadBytes | HostOp::TryReadBytes),
                [Some(second), None],
            ) if self.source.slots[step.src] == Kind::String => Action::Host {
                function: Helper::TextWord.declare(module, contracts)?,
                second: Some(second),
                modeled: op.returns_result(),
                failure: site(module)?,
            },
            ScalarOp::WithFile { .. } if self.source.slots[step.src] == Kind::String => {
                Action::Open {
                    function: Helper::Text.declare(module, contracts)?,
                    control: Helper::Control.declare(module, contracts)?,
                    failure: site(module)?,
                }
            }
            ScalarOp::ReadUpTo { .. } => Action::Control {
                control: Helper::Control.declare(module, contracts)?,
                failure: site(module)?,
                extra: None,
            },
            ScalarOp::Stream(StreamOp::File { count })
                if self.source.slots[step.src] == Kind::String =>
            {
                Action::Host {
                    function: Helper::TextWord.declare(module, contracts)?,
                    second: Some(count),
                    modeled: false,
                    failure: site(module)?,
                }
            }
            ScalarOp::Stream(StreamOp::Take(bound))
                if file_stream(&self.source.slots[step.src]) =>
            {
                Action::Control {
                    control: Helper::Control.declare(module, contracts)?,
                    failure: site(module)?,
                    extra: Some(bound),
                }
            }
            ScalarOp::Stream(StreamOp::Cancel) if file_stream(&self.source.slots[step.src]) => {
                Action::Control {
                    control: Helper::Control.declare(module, contracts)?,
                    failure: site(module)?,
                    extra: None,
                }
            }
            ScalarOp::Text(TextOp::Length, _)
                if self.source.slots[step.src] == Kind::Bytes
                    || byte_sequence(&self.source.slots[step.src]) =>
            {
                Action::Measure {
                    control: Helper::Control.declare(module, contracts)?,
                    failure: site(module)?,
                }
            }
            _ => return Ok(None),
        }))
    }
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
        let plan = EffectPlan::new(self.scalar_plan()).map_err(|f| linked.execution_failure(f))?;
        let (module, entry, contracts) = self.scalar_plan().lower_native(
            Some(linked),
            None,
            super::Profile::Effects(&plan),
            None,
        )?;
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(text::invalid_storage)?;
        Ok(consume(
            verified,
            entry,
            Invocation {
                ordered: self,
                plan: &plan,
                module: verified.ssa(),
                entry,
            },
        ))
    }
}

fn admitted_helpers(
    module: Verified<'_>,
    include: impl Fn(&str) -> bool,
) -> Vec<(&'static str, &'static Signature)> {
    static SPECS: std::sync::LazyLock<[(&str, Signature); 4]> = std::sync::LazyLock::new(|| {
        [
            Helper::Text,
            Helper::TwoTexts,
            Helper::Control,
            Helper::TextWord,
        ]
        .map(Helper::spec)
    });
    let mut admitted = crate::native_ssa::text::admitted(module);
    admitted.extend(SPECS.iter().filter_map(|(name, signature)| {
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
        matches!(
            name,
            "nc_effect_text_v1" | "nc_effect_control_v1" | "nc_effect_text_word_v1"
        )
    })
}
