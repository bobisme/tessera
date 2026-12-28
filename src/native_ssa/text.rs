//! Approved versioned UTF-8 runtime declarations for the private word ABI.
use super::{
    Effect, FunctionId, Module, Signature, Type, Verified,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
};

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Length,
    Slice,
    SplitCount,
    Lower,
    Upper,
    /// With the number of the form.
    Normalize,
    Trim,
    Compare,
    Real,
    Copy,
    Release,
    /// Take an owner and append a part.
    Extend,
    /// The address and length of a copy, for the words of a failure.
    Keep,
}

const LOAN: (Type, Param) = (Type::TEXT, Param::Read);
const INT: (Type, Param) = (Type::I64, Param::Scalar);
const NUMBER: (Type, ResultMode) = (Type::I64, ResultMode::Scalar);
const STATUS: (Type, ResultMode) = NUMBER;
const VIEW: (Type, ResultMode) = (Type::TEXT, ResultMode::View(0));
pub(crate) const OWNED_TEXT: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};
const OWNED: (Type, ResultMode) = (Type::TEXT, OWNED_TEXT);

impl Helper {
    const ALL: [Self; 13] = [
        Self::Length,
        Self::Slice,
        Self::SplitCount,
        Self::Lower,
        Self::Upper,
        Self::Normalize,
        Self::Trim,
        Self::Compare,
        Self::Real,
        Self::Copy,
        Self::Release,
        Self::Extend,
        Self::Keep,
    ];

    fn spec(self) -> (&'static str, Signature, Contract) {
        let (name, params, results, effects): (_, &[_], &[_], &[_]) = match self {
            Self::Length => (
                "nc_utf8_len_v1",
                &[LOAN],
                &[NUMBER, STATUS],
                &[Effect::ReadMemory],
            ),
            Self::Slice => (
                "nc_utf8_slice_v1",
                &[LOAN, INT, INT, INT],
                &[VIEW, STATUS],
                &[Effect::ReadMemory],
            ),
            Self::SplitCount => (
                "nc_utf8_split_count_v1",
                &[LOAN, LOAN],
                &[NUMBER, STATUS],
                &[Effect::ReadMemory],
            ),
            Self::Trim => (
                "nc_utf8_trim_v1",
                &[LOAN],
                &[VIEW, STATUS],
                &[Effect::ReadMemory],
            ),
            Self::Compare => (
                "nc_utf8_compare_v1",
                &[LOAN, LOAN],
                &[NUMBER, STATUS],
                &[Effect::ReadMemory],
            ),
            Self::Real => (
                "nc_utf8_to_f64_v1",
                &[LOAN],
                &[(Type::F64, ResultMode::Scalar), STATUS],
                &[Effect::ReadMemory],
            ),
            Self::Copy => (
                "nc_utf8_copy_v1",
                &[LOAN],
                &[OWNED, STATUS],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Lower => (
                "nc_unicode_lower_v1",
                &[LOAN],
                &[OWNED, STATUS],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Upper => (
                "nc_unicode_upper_v1",
                &[LOAN],
                &[OWNED, STATUS],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Normalize => (
                "nc_unicode_normalize_v1",
                &[LOAN, INT],
                &[OWNED, STATUS],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Release => (
                "nc_utf8_release_v1",
                &[(Type::TEXT, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::Extend => (
                "nc_utf8_extend_v1",
                &[(Type::TEXT, Param::Take(Owner::Unique)), LOAN],
                &[OWNED, (Type::BOOL, ResultMode::Scalar)],
                &[Effect::ReadMemory, Effect::WriteMemory, Effect::Host],
            ),
            Self::Keep => (
                "nc_utf8_keep_v1",
                &[LOAN],
                &[NUMBER, NUMBER],
                &[Effect::ReadMemory, Effect::Host],
            ),
        };
        let signature = Signature {
            params: params.iter().map(|p| p.0).collect(),
            results: results.iter().map(|r| r.0).collect(),
            effects: effects.iter().copied().collect(),
            can_fail: false,
        };
        let contract = Contract {
            params: params.iter().map(|p| p.1).collect(),
            results: results.iter().map(|r| r.1).collect(),
        };
        (name, signature, contract)
    }

    pub(crate) fn declare(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, super::Error> {
        let (name, signature, contract) = self.spec();
        if let Some(i) = module.functions.iter().position(|f| f.name == name) {
            // The fixed declaration was inserted earlier in this lowering.
            return Ok(FunctionId(i));
        }
        let id = module.declare(name, signature)?;
        contracts.insert(id, contract);
        Ok(id)
    }
}

/// Whether a program appends to an owner of text.
pub(crate) fn uses_extend(module: Verified<'_>) -> bool {
    uses(module, Helper::Extend)
}

/// Whether a program can stop with a text that it makes.
pub(crate) fn uses_keep(module: Verified<'_>) -> bool {
    let mut functions = module.functions.iter();
    uses(module, Helper::Keep) || functions.any(|f| f.body.is_none() && f.name == KEEP_ERROR)
}

/// The same for an I/O failure, whose text only the host knows.
pub(crate) const KEEP_ERROR: &str = "nc_effect_keep_error_v1";

fn uses(module: Verified<'_>, helper: Helper) -> bool {
    let (name, ..) = helper.spec();
    let functions = &module.functions;
    functions.iter().any(|f| f.body.is_none() && f.name == name)
}

/// Admit exact signatures from the fixed runtime registry, never arbitrary
/// external declarations found in the compiled source module.
pub(crate) fn admitted(module: Verified<'_>) -> Vec<(&'static str, &'static Signature)> {
    static SPECS: std::sync::LazyLock<[(&str, Signature, Contract); Helper::ALL.len()]> =
        std::sync::LazyLock::new(|| Helper::ALL.map(Helper::spec));
    SPECS
        .iter()
        .filter_map(|(name, signature, _)| {
            module
                .functions
                .iter()
                .any(|f| f.body.is_none() && f.name == *name && f.signature == *signature)
                .then_some((*name, signature))
        })
        .collect()
}

/// Whether a program needs more Unicode data than `lower` does.
pub(crate) fn uses_unicode(module: Verified<'_>) -> bool {
    module.functions.iter().any(|f| {
        f.body.is_none() && f.name.starts_with("nc_unicode_") && f.name != "nc_unicode_lower_v1"
    })
}
