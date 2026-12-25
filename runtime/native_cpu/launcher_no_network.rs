//! What the provider launcher has instead of `launcher_network.rs`: sockets
//! that no launch can open, so the compiler removes every use of them.
use super::{
    Failure,
    provider::{Caller, Refused, Success, TaskPath},
    provider_wire::Op,
};
use std::time::Duration;

pub(super) enum Sockets {}

pub(super) enum Waiting {}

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

    pub(super) unsafe fn call(
        &mut self,
        _: Op,
        _: u64,
        _: *const u64,
        _: Caller<'_>,
    ) -> Result<Success, Refused> {
        match *self {}
    }

    pub(super) fn block(wait: Waiting) {
        match wait {}
    }

    pub(super) fn sends(wait: &Waiting) -> bool {
        match *wait {}
    }

    pub(super) fn left(wait: &Waiting) -> i64 {
        match *wait {}
    }

    pub(super) fn watch(&mut self, _: u64, _: Waiting) {
        match *self {}
    }

    pub(super) fn count_turn(&mut self) -> bool {
        match *self {}
    }

    pub(super) fn watches(&mut self, _: impl Fn(u64) -> bool) -> bool {
        match *self {}
    }

    pub(super) fn look(&mut self, _: Duration) -> Vec<u64> {
        match *self {}
    }

    pub(super) fn abandon(&mut self, _: &TaskPath) {
        match *self {}
    }

    pub(super) fn close_task(&mut self, _: &TaskPath) {
        match *self {}
    }

    pub(super) fn close_scope(&mut self, _: u64) {
        match *self {}
    }
}
