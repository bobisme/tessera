//! Shared native CPU SSA. See `README.md` for the semantic contract.
// The production lowerer and emitters do not consume the core yet.
#![allow(dead_code)]

pub(crate) mod builder;
mod check;
mod dump;
mod types;
mod verify;

#[cfg(test)]
pub(crate) mod eval;
#[cfg(test)]
mod tests;

pub(crate) use types::*;
pub(crate) use verify::Verified;
