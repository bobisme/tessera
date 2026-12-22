//! Exact private runtime declarations for `buffer<byte>`, one owner of raw
//! bytes. It has the storage of `buffer<utf8>` without its encoding.
use super::{
    Effect, FunctionId, Module, Signature, Type, Verified,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
};

pub(crate) const OWNED: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Copy,
    Release,
    Same,
}

impl Helper {
    const ALL: [Self; 3] = [Self::Copy, Self::Release, Self::Same];

    fn spec(self) -> (&'static str, Signature, Contract) {
        const LOAN: (Type, Param) = (Type::BYTES, Param::Read);
        const FLAG: (Type, ResultMode) = (Type::BOOL, ResultMode::Scalar);
        let (name, params, results, effects): (_, &[_], &[_], &[_]) = match self {
            Self::Copy => (
                "nc_bytes_copy_v1",
                &[LOAN],
                &[(Type::BYTES, OWNED), FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Release => (
                "nc_bytes_release_v1",
                &[(Type::BYTES, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::Same => (
                "nc_bytes_same_v1",
                &[LOAN, LOAN],
                &[FLAG],
                &[Effect::ReadMemory],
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
        if let Some(index) = module.functions.iter().position(|f| f.name == name) {
            // The fixed declaration was inserted earlier in this lowering.
            return Ok(FunctionId(index));
        }
        let id = module.declare(name, signature)?;
        contracts.insert(id, contract);
        Ok(id)
    }
}

/// Admit exact signatures from the fixed runtime registry.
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
