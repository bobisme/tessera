//! Where the steps of each expanded call are. Native builds and `check` can
//! use this to compile a repeated body once.
use crate::{SourceSpan, parser::Call};

mod compare;
mod facts;
mod select;
#[cfg(test)]
mod tests;
pub(super) use facts::Fact;
pub(super) use select::{Policy, Reason, select};

pub(crate) struct Region {
    pub name: String,
    /// Token where the body of the function or lambda begins. Equal for calls
    /// of the same one in a plan.
    pub code: usize,
    pub site: SourceSpan,
    /// How many expanded calls the body is in, with this one.
    pub depth: usize,
    /// First step of the body, after the checks of the arguments.
    pub body: usize,
    /// After the last step. The check of the result belongs to the body.
    pub end: usize,
}

impl Region {
    pub(crate) fn new(call: Call<'_>) -> Self {
        let Call {
            name,
            code,
            site,
            depth,
            layouts: _, // the steps name the slots
            start: _,
            body,
            end,
        } = call;
        Self {
            name: name.into(),
            code,
            site,
            depth,
            body,
            end,
        }
    }
}
