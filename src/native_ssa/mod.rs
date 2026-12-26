//! Shared native CPU SSA. See `README.md` for the semantic contract.
// No production backend consumes the verified entry boundary yet.
#![allow(dead_code)]

pub(crate) mod bounds;
pub(crate) mod branches;
pub(crate) mod builder;
pub(crate) mod bytes;
mod check;
#[cfg(feature = "native-cranelift")]
pub(crate) mod clif;
pub(crate) mod copy;
mod dump;
pub(crate) mod f64_math;
pub(crate) mod groups;
pub(crate) mod join;
pub(crate) mod launcher;
pub(crate) mod llvm;
pub(crate) mod direct;
pub(crate) mod merges;
pub(crate) mod ratio;
pub(crate) mod rows;
pub(crate) mod sequence;
pub(crate) mod snapshot;
pub(crate) mod storage;
pub(crate) mod text;
mod types;
mod verify;

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod aggregate_replay;
#[cfg(test)]
pub(crate) mod eval;
#[cfg(all(
    test,
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
pub(crate) mod scalar_replay;
#[cfg(test)]
mod tests;

pub(crate) use types::*;
pub(crate) use verify::Verified;
