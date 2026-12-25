//! What the provider launcher has instead of `launcher_network.rs`: sockets
//! that no launch can open, so the compiler removes every use of them.
use super::{
    Failure,
    provider::{Refused, Success},
    provider_wire::Op,
};

pub(super) enum Sockets {}

impl Sockets {
    pub(super) const EXIST: bool = false;

    pub(super) fn takes(_: &[u8]) -> bool {
        false
    }

    pub(super) fn open(_: &[&[u8]], _: Option<&[u8]>) -> Result<Option<Self>, Failure<'static>> {
        Ok(None)
    }

    pub(super) fn bound(&self) -> bool {
        match *self {}
    }

    pub(super) unsafe fn call(&mut self, _: Op, _: u64, _: *const u64) -> Result<Success, Refused> {
        match *self {}
    }
}
