//! File interfaces and package discovery. Expressions and contract predicates
//! stay in source form until the appropriate typed frontend is selected.
pub use crate::composite::scalars::adequacy::AdequacyReport;
pub use crate::composite::scalars::contract_check::{ContractCheck, ContractOutcome};
mod call_sites;
mod called_entry;
pub use call_sites::{CallSites, Checked, Outcome as HelperOutcome, unchecked as unchecked_helper};
pub mod api_diff;
pub mod codec;
mod completions;
pub use completions::{CompletionAnalysis, CompletionStatus, CompletionWitness, HoleChoice};
pub mod constants;
mod contracts;
mod descent;
pub use contracts::{ContractBinding, ContractReference};
pub mod context;
pub mod doc_tests;
mod edit;
mod effects;
pub mod errors;
pub(crate) mod forms;
mod git;
pub(crate) mod imports;
pub mod interface;
mod link;
pub(crate) mod local_types;
pub(crate) use aliases::type_paths;
pub use local_types::{LocalType, Role as LocalRole, local_type_problems, without_local_types};
pub mod machine;
#[cfg(not(feature = "evaluator"))]
pub mod migration;
mod native;
mod proof_dependencies;
pub mod reference;
mod refinements;
mod renames;
pub mod semantic_diff;
pub use refinements::{RefinementObligation, RefinementStatus, inspect_refinements};
mod test_link;
pub use edit::{fill_candidate, write_candidate};
pub use effects::{EffectParameters, EffectSummary};
pub use interface::{InterfaceItem, InterfaceSource};
pub use native::*;
mod package;
pub use git::Fetch;
pub use link::Linked;
pub use link::OrderedPlan;
pub(crate) mod bounded_read;
#[cfg(target_os = "linux")]
#[path = "directory_provider/atomic.rs"]
mod directory_atomic;
#[cfg(target_os = "linux")]
#[path = "directory_provider/linux.rs"]
mod directory_linux;
mod directory_provider;
pub(crate) mod http;
macro_rules! network_provider_contract {
    () => {
        /// Advertise the transport method family independently of endpoint grants.
        fn provider_contract(
            &self,
            signature: super::ProviderSignature,
        ) -> Option<super::ProviderContract> {
            use super::{Capability, ProviderContract, ProviderRecovery, ProviderSignature};
            matches!(
                signature,
                ProviderSignature::V1(
                    Capability::NetResolve
                        | Capability::NetConnect
                        | Capability::NetListen
                        | Capability::NetStream
                )
            )
            .then_some(ProviderContract::new(
                signature,
                ProviderRecovery::NonRecoverable,
            ))
        }
    };
}
mod network;
mod network_client;
// Built programs include this file. A packaged build only parses with it.
#[allow(dead_code)]
pub(crate) mod network_grants;
mod network_state;
#[cfg(target_os = "linux")]
mod poll;
mod provider;
#[cfg_attr(not(target_os = "linux"), path = "no_stop.rs")]
pub(crate) mod stop;
mod stop_request;
#[cfg(all(test, target_os = "linux"))]
mod stop_tests;
pub use bounded_read::{DEFAULT_READ_LIMIT, ReadOutput, ReadRequest};
pub use directory_provider::{DirectoryProvider, ReplaceError, ReplaceStage};
mod file_write;
pub use file_write::{WriteAllError, write_all};
pub use network::{
    ConnectTarget, LoopbackTransport, MAX_BODY_BYTES, NetworkListener, NetworkScheme,
    NetworkStream, NetworkTransport, ResolveTarget,
};
pub(crate) use network::{SocketDeadline, SocketOwner, SocketWait, block as block_on_socket};
pub use provider::ScopedFile;
pub use provider::{
    Capability, EffectBindings, EffectGrants, EffectProvider, FlowPolicy, IoError, OsSeedProvider,
    ProviderContract, ProviderError, ProviderRecovery, ProviderRequirements, ProviderSignature,
    Release, ReleaseAudit, StreamProvider, VirtualProvider, finish_stopped,
};
pub(crate) use provider::{
    ChannelOp, CryptoOp, HostOp, NetworkCeiling, NetworkOp, ProcessOp, STOPPED, TaskOp, TimeOp,
    flow_failure, provider_grant_denied,
};
pub(crate) use stop_request::Held;
pub use stop_request::{Interrupt, Stop, StopReason};
mod time;
pub use time::VirtualClock;
pub(crate) use time::{NEGATIVE_SLEEP, OVERFLOW as TIME_OVERFLOW, REGRESSED as CLOCK_REGRESSED};
pub(crate) mod time_values;
pub use time_values::{ClockDomain, Duration, Instant, Timestamp};
mod monotonic_clock;
mod resolve;
mod stdlib;
pub(crate) mod timestamp_text;
mod wall_clock;
pub(crate) use renames::hint as removed;
pub(crate) use stdlib::{in_library, std_alternative};
mod syntax;
pub use package::*;
pub use resolve::*;
pub use stdlib::{
    EDITION, PRELUDE, disk_path as std_disk_path, embedded_path as std_embedded_path,
    source as std_source,
};
pub use syntax::*;
mod aliases;
pub(crate) mod variants;
