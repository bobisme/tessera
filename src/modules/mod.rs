//! File interfaces and package discovery. Expressions and contract predicates
//! stay in source form until the appropriate typed frontend is selected.
mod link;
mod package;
pub use link::Linked;
mod resolve;
mod syntax;
pub use package::*;
pub use resolve::*;
pub use syntax::*;
