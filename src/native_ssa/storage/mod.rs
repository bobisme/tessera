//! Storage contracts for the private synchronous CPU profile. See `README.md`.

pub(crate) mod cleanup;
mod flow;

use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Unique,
    Shared,
    Scratch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Param {
    Scalar,
    /// Synchronous, read-only, nonescaping loan.
    Read,
    /// Synchronous, nonescaping loan of exclusive private staging.
    Write,
    /// Transfer one full owner to a defined callee, including on failure, or
    /// to an approved external helper that always returns a unique owner of
    /// the same type: the value updated, or unchanged after a refusal.
    Take(Owner),
    /// Infallible destruction of a full owner. Only an approved external helper.
    Release(Owner),
    /// A lane of a value that names a file, stream, task, channel or scope.
    /// A shared body never gets one, so every contract with it is refused.
    Resource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResultMode {
    Scalar,
    /// A read-only view tied to the root of the indicated read argument.
    /// The helper supplies a validated dense subview, a text field or nested
    /// collection of borrowed rows, the bytes of a text, or bytes that are
    /// valid text. A defined function can return a constant instead.
    View(usize),
    /// Static text or empty padding, which no owner holds. Only a defined
    /// function returns it.
    Constant,
    /// As `Param::Resource`.
    Resource,
    /// One new independent obligation, with initialized dense storage.
    /// An external helper may guarantee an exact logical length.
    Allocate {
        owner: Owner,
        length: Option<u32>,
    },
    /// Private publication result, not callable from SSA: a true Boolean at
    /// `present` transfers one unique text owner; false requires EmptyText.
    OptionalText {
        present: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Contract {
    pub(crate) params: Vec<Param>,
    pub(crate) results: Vec<ResultMode>,
}

/// External entries must come from the trusted, admitted helper registry.
/// Contracts for defined functions are checked against their bodies.
pub(crate) type Contracts = BTreeMap<FunctionId, Contract>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageProblem {
    UnknownContract(FunctionId),
    MissingContract(FunctionId),
    InvalidContract(&'static str),
    DeadBuffer(ValueId),
    Aliasing(ValueId),
    NotWritable(ValueId),
    NotOwner(ValueId),
    WrongOwner(ValueId),
    DuplicateTransfer(ValueId),
    LeakedOwner(ValueId),
    EscapingView(ValueId),
    ScratchBackedge(ValueId),
    JoinOwners(BlockId),
    UnprovenBounds {
        buffer: ValueId,
        index: ValueId,
    },
    AmbiguousView(ValueId),
    CleanupOrder(BlockId),
    /// Too much cleanup to verify and compile in reasonable time.
    TooManyLiveOwners,
    MissingRelease(ValueId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StorageError {
    pub(crate) location: Location,
    pub(crate) kind: StorageProblem,
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(function) = self.location.function {
            write!(f, "{function}: ")?;
        }
        if let Some(block) = self.location.block {
            write!(f, "{block}: ")?;
        }
        if let Some(instruction) = self.location.instruction {
            write!(f, "instruction {instruction}: ")?;
        }
        match self.kind {
            StorageProblem::UnknownContract(id) => write!(f, "storage contract for unknown {id}"),
            StorageProblem::MissingContract(id) => write!(f, "missing storage contract for {id}"),
            StorageProblem::InvalidContract(reason) => {
                write!(f, "invalid storage contract: {reason}")
            }
            StorageProblem::DeadBuffer(v) => write!(f, "{v}: no live buffer handle"),
            StorageProblem::Aliasing(v) => {
                write!(f, "{v}: exclusive access conflicts with a view or argument")
            }
            StorageProblem::NotWritable(v) => write!(f, "{v}: not private writable storage"),
            StorageProblem::NotOwner(v) => write!(f, "{v}: not a full owner"),
            StorageProblem::WrongOwner(v) => write!(f, "{v}: unexpected owner class"),
            StorageProblem::DuplicateTransfer(v) => {
                write!(f, "{v}: owner transferred more than once")
            }
            StorageProblem::LeakedOwner(v) => write!(f, "{v}: live owner would be lost"),
            StorageProblem::EscapingView(v) => write!(f, "{v}: borrow or scratch would escape"),
            StorageProblem::ScratchBackedge(v) => write!(f, "{v}: scratch live on a loop backedge"),
            StorageProblem::JoinOwners(b) => {
                write!(f, "{b}: incoming edges disagree on live owners")
            }
            StorageProblem::UnprovenBounds { buffer, index } => {
                write!(f, "no bounds proof for {buffer}[{index}]")
            }
            StorageProblem::AmbiguousView(v) => {
                write!(f, "{v}: selected views have different roots")
            }
            StorageProblem::TooManyLiveOwners => f.write_str(cleanup::TOO_MANY_LIVE),
            StorageProblem::CleanupOrder(b) => {
                write!(f, "{b}: incoming edges disagree on destruction order")
            }
            StorageProblem::MissingRelease(v) => write!(f, "{v}: no matching release helper"),
        }
    }
}

impl std::error::Error for StorageError {}

/// Borrows both the SSA and its contracts; either edit requires reverification.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StorageVerified<'a> {
    ssa: Verified<'a>,
    contracts: &'a Contracts,
}

impl<'a> StorageVerified<'a> {
    pub(crate) fn ssa(self) -> Verified<'a> {
        self.ssa
    }

    pub(crate) fn contracts(self) -> &'a Contracts {
        self.contracts
    }
}

impl<'a> Verified<'a> {
    pub(crate) fn verify_storage(
        self,
        contracts: &'a Contracts,
    ) -> Result<StorageVerified<'a>, StorageError> {
        let resolved = resolve(self, contracts)?;
        for (index, function) in self.functions.iter().enumerate() {
            if let Some(body) = &function.body {
                flow::check(FunctionId(index), body, &resolved)?;
            }
        }
        Ok(StorageVerified {
            ssa: self,
            contracts,
        })
    }
}

fn resolve<'a>(
    module: Verified<'_>,
    contracts: &'a Contracts,
) -> Result<Vec<Option<&'a Contract>>, StorageError> {
    for &id in contracts.keys() {
        if id.0 >= module.functions.len() {
            return Err(error(
                Location::function(id),
                StorageProblem::UnknownContract(id),
            ));
        }
    }
    let mut resolved = Vec::with_capacity(module.functions.len());
    for (index, function) in module.functions.iter().enumerate() {
        let id = FunctionId(index);
        let contract = contracts.get(&id);
        check_contract(id, function, contract)?;
        resolved.push(contract);
    }
    Ok(resolved)
}

fn error(location: Location, kind: StorageProblem) -> StorageError {
    StorageError { location, kind }
}

/// Only memory may be owned across the call of a shared body.
pub(crate) const RESOURCE: &str =
    "a file, stream, task, channel or scope cannot cross the call of a shared body";

fn check_contract(
    id: FunctionId,
    function: &Function,
    contract: Option<&Contract>,
) -> Result<(), StorageError> {
    let signature = &function.signature;
    let external = function.body.is_none();
    let at = Location::function(id);
    let invalid = |why| error(at, StorageProblem::InvalidContract(why));
    let Some(contract) = contract else {
        if external
            || signature
                .params
                .iter()
                .chain(&signature.results)
                .any(is_buffer)
        {
            return Err(error(at, StorageProblem::MissingContract(id)));
        }
        return Ok(());
    };
    if contract.params.len() != signature.params.len()
        || contract.results.len() != signature.results.len()
    {
        return Err(invalid("arity must match the SSA signature"));
    }
    if external && super::rows::keyed_contract(&function.name).is_some_and(|own| own != *contract) {
        return Err(invalid("a helper that takes a key has other loans"));
    }
    if contract.params.contains(&Param::Resource)
        || contract.results.contains(&ResultMode::Resource)
    {
        return Err(invalid(RESOURCE));
    }
    if external && signature.can_fail {
        return Err(invalid("fallible external helper has no SSA failure edge"));
    }
    // Pair the taken owners of a type with the owners returned of that type.
    let returns = |ty: &Type, owner| {
        let taken = contract.params.iter().zip(&signature.params);
        let taken = taken.filter(|&(mode, other)| other == ty && matches!(mode, Param::Take(_)));
        let made = contract.results.iter().zip(&signature.results);
        let unique = ResultMode::Allocate {
            owner: Owner::Unique,
            length: None,
        };
        let made = made.filter(|&(mode, other)| other == ty && *mode == unique);
        owner == Owner::Unique && made.count() >= taken.count()
    };
    for (&param, ty) in contract.params.iter().zip(&signature.params) {
        if is_buffer(ty) == (param == Param::Scalar) {
            return Err(invalid("parameter mode must match the SSA type"));
        }
        match param {
            Param::Release(_) if !external || !signature.effects.contains(&Effect::Host) => {
                return Err(invalid("release requires an approved external host helper"));
            }
            Param::Take(owner)
                if owner == Owner::Scratch || !signature.effects.contains(&Effect::Host) =>
            {
                return Err(invalid("owner transfer requires a host-effect function"));
            }
            Param::Take(owner) if external && !returns(ty, owner) => {
                return Err(invalid(
                    "an external helper must return a unique owner for each one it takes",
                ));
            }
            Param::Write if *ty == Type::TEXT => {
                return Err(invalid("UTF-8 handles are immutable"));
            }
            Param::Write if !signature.effects.contains(&Effect::WriteMemory) => {
                return Err(invalid("write loan requires the write-memory effect"));
            }
            _ => {}
        }
    }
    for (&result, ty) in contract.results.iter().zip(&signature.results) {
        if is_buffer(ty) == (result == ResultMode::Scalar) {
            return Err(invalid("result mode must match the SSA type"));
        }
        match result {
            ResultMode::View(arg)
                if contract.params.get(arg) != Some(&Param::Read)
                    || !signature
                        .params
                        .get(arg)
                        .is_some_and(|source| can_view(source, ty)) =>
            {
                return Err(invalid(
                    "view must refer to a same-type read loan, lie in a rows loan, or exchange text and bytes",
                ));
            }
            ResultMode::Constant if external => {
                return Err(invalid("a constant result needs a body that shows it"));
            }
            ResultMode::Allocate { owner, length } => {
                if !signature.effects.contains(&Effect::Host) {
                    return Err(invalid("owned result requires the host effect"));
                }
                if !external && (owner == Owner::Scratch || length.is_some()) {
                    return Err(invalid(
                        "defined function cannot export scratch or assert a result length",
                    ));
                }
                if length.is_some_and(|n| n as usize > crate::array_view::LIMIT) {
                    return Err(invalid("allocation exceeds the CPU element limit"));
                }
            }
            ResultMode::OptionalText { present } => {
                if external
                    || *ty != Type::TEXT
                    || signature.results.get(present) != Some(&Type::BOOL)
                    || !signature.effects.contains(&Effect::Host)
                {
                    return Err(invalid(
                        "optional text publication requires a Boolean presence result",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether a value of this type can lie in the storage of `source`.
pub(crate) fn can_view(source: &Type, ty: &Type) -> bool {
    source == ty
        || *source == Type::ROWS && within_rows(ty)
        || super::bytes::same_storage(source, ty)
}

/// Rows hold text, bytes, word spans and nested rows.
fn within_rows(ty: &Type) -> bool {
    matches!(
        *ty,
        Type::TEXT | Type::BYTES | Type::ROWS | Type::Buffer(Scalar::I64)
    )
}

fn is_buffer(ty: &Type) -> bool {
    matches!(ty, Type::Buffer(_))
}

#[cfg(test)]
mod tests;
