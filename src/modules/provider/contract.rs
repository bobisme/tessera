use super::{Capability, EffectBindings, EffectGrants, EffectProvider, missing};
use crate::{ExecutionFailure, FailureClass};
use std::{collections::BTreeSet, ffi::OsStr};

/// A versioned Rust provider method family. The argument and result types
/// are those of `EffectProvider` (or `NetworkTransport` for network effects).
/// A bounded read is a separate method family from a legacy text read,
/// even though both use the same `fs.read` authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderSignature {
    V1(Capability),
    BoundedReadV1,
}

impl ProviderSignature {
    pub const fn capability(self) -> Capability {
        match self {
            Self::V1(capability) => capability,
            Self::BoundedReadV1 => Capability::ReadText,
        }
    }

    pub(crate) fn supported_by(self, provider: &(impl EffectProvider + ?Sized)) -> bool {
        provider.supports(self.capability())
            && (self != Self::BoundedReadV1 || provider.supports_bounded_read())
    }
}

/// Recovery metadata for the bound implementation, not for the capability
/// name. Neither isolated model recovery mode implies live crash recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderRecovery {
    /// No recovery guarantee is supplied.
    NonRecoverable,
    /// The operation is covered by isolated replay from reconstructed model state.
    ModelReplay,
    /// An active comparator checks replay requests and outcomes against a transcript.
    CheckedReplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderContract {
    pub signature: ProviderSignature,
    pub recovery: ProviderRecovery,
}

impl ProviderContract {
    pub const fn new(signature: ProviderSignature, recovery: ProviderRecovery) -> Self {
        Self {
            signature,
            recovery,
        }
    }
}

/// Run-wide checks in addition to unconditional provider signature validation.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProviderRequirements {
    /// The minimum recovery promise for every provider operation in the plan.
    pub recovery: Option<ProviderRecovery>,
    /// Reject absent intersected authority before evaluating the entry.
    /// Dynamic resource keys still require authorization at dispatch.
    pub preflight_grants: bool,
}

impl EffectBindings<'_> {
    pub(crate) fn requires_preflight_grants(&self) -> bool {
        self.requirements.preflight_grants
    }

    pub(crate) fn preflight_signature(
        &self,
        signature: ProviderSignature,
    ) -> Result<(), ExecutionFailure> {
        let capability = signature.capability();
        self.preflight(capability)?;
        let provided = match capability {
            Capability::CryptoEntropy => {
                // This is a fixed, concrete provider, not the embedder's declaration.
                Some(ProviderContract::new(
                    ProviderSignature::V1(Capability::CryptoEntropy),
                    ProviderRecovery::NonRecoverable,
                ))
            }
            Capability::NetResolve
            | Capability::NetConnect
            | Capability::NetListen
            | Capability::NetStream => self
                .network
                .as_deref()
                .and_then(|transport| transport.provider_contract(signature)),
            _ => self.provider.provider_contract(signature),
        };
        let failure =
            |message| ExecutionFailure::new(FailureClass::HostAbort, capability.name(), message);
        let contract = provided.ok_or_else(|| {
            let mut failure = missing(capability);
            if signature == ProviderSignature::BoundedReadV1 {
                failure.message = "no bounded file read provider bound for fs.read".into();
            }
            failure
        })?;
        if contract.signature != signature {
            return Err(failure(format!(
                "provider signature mismatch: needs {signature:?}, bound {:?}",
                contract.signature
            )));
        }
        if let Some(required) = self.requirements.recovery
            && !matches!(
                (required, contract.recovery),
                (ProviderRecovery::NonRecoverable, _)
                    | (
                        ProviderRecovery::ModelReplay,
                        ProviderRecovery::CheckedReplay
                    )
            )
            && required != contract.recovery
        {
            return Err(failure(format!(
                "provider recovery mismatch: needs {required:?}, bound {:?}",
                contract.recovery
            )));
        }
        Ok(())
    }

    pub(crate) fn preflight_grant(
        &self,
        capability: Capability,
        package_grants: &[EffectGrants],
        keys: [Option<&OsStr>; 2],
    ) -> Result<(), ExecutionFailure> {
        let allowed = |check: &dyn Fn(&EffectGrants) -> bool| {
            self.allows(check) && package_grants.iter().all(check)
        };
        // Check common keys, not merely nonempty allowlists in each grant.
        let file = |select: fn(&EffectGrants) -> &BTreeSet<_>| {
            if !common_key(self.grants[0], allowed, select) {
                return false;
            }
            keys.into_iter()
                .flatten()
                .all(|key| allowed(&|grant| select(grant).contains(key)))
        };
        let authorized = match capability {
            Capability::ReadText | Capability::ReadFile => file(|grant| &grant.reads),
            Capability::WriteText | Capability::Rename | Capability::ReplaceFileAtomic => {
                file(|grant| &grant.writes)
            }
            Capability::Stdin => allowed(&|grant| grant.stdin),
            Capability::Stdout => allowed(&|grant| grant.stdout),
            Capability::Stderr => allowed(&|grant| grant.stderr),
            Capability::Arguments => allowed(&|grant| grant.args),
            Capability::TenantRestore => {
                common_key(self.grants[0], allowed, |grant| &grant.tenant_restore)
                    && keys.into_iter().flatten().all(|key| {
                        key.to_str()
                            .is_some_and(|id| allowed(&|grant| grant.tenant_restore.contains(id)))
                    })
            }
            Capability::Environment => {
                common_key(self.grants[0], allowed, |grant| &grant.env)
                    && keys.into_iter().flatten().all(|key| {
                        key.to_str()
                            .is_some_and(|name| allowed(&|grant| grant.env.contains(name)))
                    })
            }
            Capability::RandomSystem => allowed(&|grant| grant.random_system),
            Capability::CryptoEntropy => allowed(&|grant| grant.crypto_entropy),
            Capability::MonotonicClock => allowed(&|grant| grant.monotonic_clock),
            Capability::WallClock => allowed(&|grant| grant.wall_clock),
            Capability::Timer => allowed(&|grant| grant.timer),
            Capability::NetResolve => {
                common_key(self.grants[0], allowed, |grant| &grant.net_resolve)
            }
            Capability::NetConnect => {
                common_key(self.grants[0], allowed, |grant| &grant.net_connect)
            }
            Capability::NetListen => common_key(self.grants[0], allowed, |grant| &grant.net_listen),
            // Stream authority comes from the checked connect/listen operation.
            Capability::NetStream => true,
        };
        if authorized && self.task_allows(capability) {
            Ok(())
        } else {
            Err(denied(capability))
        }
    }
}

fn common_key<K: Ord>(
    operator: &EffectGrants,
    allowed: impl Fn(&dyn Fn(&EffectGrants) -> bool) -> bool,
    select: fn(&EffectGrants) -> &BTreeSet<K>,
) -> bool {
    select(operator)
        .iter()
        .any(|key| allowed(&|grant| select(grant).contains(key)))
}

pub(crate) fn denied(capability: Capability) -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::HostAbort,
        capability.name(),
        format!(
            "provider grant mismatch: no intersected authority for {}",
            capability.name()
        ),
    )
}
