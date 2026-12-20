//! File interfaces and package discovery. Expressions and contract predicates
//! stay in source form until the appropriate typed frontend is selected.
pub mod api_diff;
mod contracts;
pub use contracts::{ContractBinding, ContractReference};
pub mod doc_tests;
mod edit;
mod effects;
mod git;
pub mod interface;
mod link;
mod native;
pub mod reference;
mod test_link;
pub use edit::{fill_candidate, write_candidate};
pub use effects::EffectSummary;
pub use interface::{InterfaceItem, InterfaceSource};
pub use native::*;
mod package;
pub use git::Fetch;
pub use link::Linked;
mod resolve;
mod stdlib;
mod syntax;
pub use package::*;
pub use resolve::*;
pub use stdlib::{EDITION, PRELUDE, source as std_source};
pub use syntax::*;
mod aliases;
