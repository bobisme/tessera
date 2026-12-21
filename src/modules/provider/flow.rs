use super::{Capability, EffectBindings, EffectGrants, ProviderError};
use crate::{ExecutionFailure, FailureClass};
use std::collections::BTreeSet;

/// Extra interpreter restrictions selected by the trusted embedding host.
/// Entry arguments and provider results have untrusted integrity in this mode.
#[derive(Clone, Debug, Default)]
pub struct FlowPolicy {
    private: BTreeSet<Capability>,
    releases: BTreeSet<Capability>,
}

impl FlowPolicy {
    /// Classify the complete outcome of a provider read, including errors.
    pub fn protect(mut self, capability: Capability) -> Self {
        self.private.insert(capability);
        self
    }

    /// Request a release of the modeled outcome of a protected read.
    /// The request also needs an independent grant and an audit sink.
    pub fn release(mut self, capability: Capability) -> Self {
        self.releases.insert(capability);
        self
    }

    pub(crate) fn protects(&self, capability: Capability) -> bool {
        self.private.contains(&capability)
    }

    pub(crate) fn releases(&self, capability: Capability) -> bool {
        self.protects(capability) && self.releases.contains(&capability)
    }
}

/// A protected read was authorized for release before provider dispatch.
/// There are no arguments, response, error, or timing fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    pub capability: Capability,
    /// Ordered interpreter step, numbered from one.
    pub step: usize,
}

/// Return success only after accepting the receipt. A refusal aborts dispatch.
pub trait ReleaseAudit {
    fn record(&mut self, release: Release) -> bool;
}

impl EffectGrants {
    pub fn allow_release(mut self, capability: Capability) -> Self {
        self.releases.insert(capability.name().into());
        self
    }
}

impl<'a> EffectBindings<'a> {
    pub fn with_flow_policy(mut self, policy: &'a FlowPolicy) -> Self {
        self.flow = Some(policy);
        self
    }

    pub fn with_release_audit(mut self, audit: &'a mut dyn ReleaseAudit) -> Self {
        self.audit = Some(audit);
        self
    }

    pub(crate) fn flow_policy(&self) -> Option<&FlowPolicy> {
        self.flow
    }

    pub(crate) fn check_release(&self, capability: Capability) -> Result<(), ExecutionFailure> {
        if self.audit.is_none() || !self.allows(|grant| grant.releases.contains(capability.name()))
        {
            return Err(flow_failure(
                "protected provider release requires grants and an audit sink",
            ));
        }
        Ok(())
    }

    pub(crate) fn block_observation(&mut self) -> Result<(), ExecutionFailure> {
        if self.trace.is_some() || self.provider.replay_position().is_some() {
            return Err(flow_failure(
                "trace and replay cannot observe classified execution",
            ));
        }
        self.suppress_replay = true;
        Ok(())
    }

    pub(super) fn audit_release(&mut self, capability: Capability) -> Result<(), ProviderError> {
        if self.flow.is_some_and(|policy| policy.releases(capability)) {
            self.check_release(capability)?;
            let release = Release {
                capability,
                step: self.replay_site + 1,
            };
            if !self.audit.as_deref_mut().unwrap().record(release) {
                return Err(flow_failure("audit sink refused protected provider release").into());
            }
        }
        Ok(())
    }
}

pub(crate) fn flow_failure(message: &'static str) -> ExecutionFailure {
    ExecutionFailure::new(FailureClass::Diagnostic, "information flow", message)
}
