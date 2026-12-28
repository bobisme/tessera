//! Exact private runtime declarations for the Seq Int word ABI.
use super::{
    Effect, FunctionId, Module, Scalar, Signature, Type, Verified,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
};

pub(crate) const BUFFER: Type = Type::Buffer(Scalar::I64);
pub(crate) const OWNED: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Allocate,
    Copy,
    Release,
    Pair,
    Same,
    Extend,
    /// The exact sum or product, and whether it fits.
    Total,
}

impl Helper {
    const ALL: [Self; 7] = [
        Self::Allocate,
        Self::Copy,
        Self::Release,
        Self::Pair,
        Self::Same,
        Self::Extend,
        Self::Total,
    ];

    fn spec(self) -> (&'static str, Signature, Contract) {
        const LOAN: (Type, Param) = (BUFFER, Param::Read);
        const INT: (Type, Param) = (Type::I64, Param::Scalar);
        const NUMBER: (Type, ResultMode) = (Type::I64, ResultMode::Scalar);
        const FLAG: (Type, ResultMode) = (Type::BOOL, ResultMode::Scalar);
        const OWNER: (Type, ResultMode) = (BUFFER, OWNED);
        let (name, params, results, effects): (_, &[_], &[_], &[_]) = match self {
            Self::Allocate => (
                "nc_seq_i64_alloc_v1",
                &[INT],
                &[OWNER, FLAG],
                &[Effect::Host],
            ),
            Self::Copy => (
                "nc_seq_i64_copy_v1",
                &[LOAN],
                &[OWNER, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Release => (
                "nc_seq_i64_release_v1",
                &[(BUFFER, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::Same => (
                "nc_seq_i64_same_v1",
                &[LOAN, LOAN],
                &[FLAG],
                &[Effect::ReadMemory],
            ),
            Self::Extend => (
                "nc_seq_i64_extend_v1",
                &[(BUFFER, Param::Take(Owner::Unique)), LOAN],
                &[OWNER, FLAG],
                &[Effect::ReadMemory, Effect::WriteMemory, Effect::Host],
            ),
            Self::Total => (
                "nc_seq_i64_total_v1",
                &[LOAN, INT],
                &[NUMBER, FLAG],
                &[Effect::ReadMemory],
            ),
            Self::Pair => (
                "nc_table_i64_pair_v1",
                &[LOAN, INT],
                &[NUMBER, NUMBER, FLAG],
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
    ) -> Result<FunctionId, String> {
        let (name, signature, contract) = self.spec();
        if let Some(index) = module.functions.iter().position(|f| f.name == name) {
            let id = FunctionId(index);
            if module.functions[index].body.is_none()
                && module.functions[index].signature == signature
                && contracts.get(&id) == Some(&contract)
            {
                return Ok(id);
            }
            return Err("incompatible sequence runtime declaration".into());
        }
        let id = module.declare(name, signature).map_err(|e| e.to_string())?;
        contracts.insert(id, contract);
        Ok(id)
    }
}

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

#[cfg(all(
    test,
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
mod tests {
    use super::*;

    #[test]
    fn runtime_declaration_refuses_untrusted_symbol_collisions() {
        let mut module = Module::default();
        let name = Helper::Same.spec().0;
        let id = module.declare(name, Signature::default()).unwrap();
        let mut contracts = Contracts::new();
        assert!(Helper::Same.declare(&mut module, &mut contracts).is_err());
        assert!(!contracts.contains_key(&id));
        assert!(admitted(module.verify().unwrap()).is_empty());
    }
}
