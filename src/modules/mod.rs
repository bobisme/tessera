//! File interfaces and package discovery. Expressions and contract predicates
//! stay in source form until the appropriate typed frontend is selected.
mod contracts;
pub use contracts::{ContractBinding, ContractReference};
mod edit;
mod git;
mod link;
pub use edit::write_candidate;
mod package;
pub use git::Fetch;
pub use link::Linked;
mod resolve;
mod syntax;
pub use package::*;
pub use resolve::*;
pub use syntax::*;
