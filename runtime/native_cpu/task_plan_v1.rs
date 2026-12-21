//! Typed descriptors for the first effect-free task continuation profile.
//! Kernel indices name verified machine entries; these are not source text.
#[derive(Debug)]
pub(crate) enum Program {
    Group(Group),
    Scope {
        actions: Vec<OwnerAction>,
        result: usize,
        single_yielding_child: bool,
    },
}

#[derive(Debug)]
pub(crate) enum Group {
    // One-shot Int -> Int kernel, with the item in the PC word.
    Map { kernel: usize, limit: usize },
    // A total literal worker may finish before the nested group is activated.
    // There is no effect, suspension or failure to reorder in that arm.
    Both { literal: usize, other: Box<Group> },
}

#[derive(Debug)]
pub(crate) enum OwnerAction {
    Spawn(usize),
    Yield,
    Cancel(usize),
    Join(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Ints(Vec<i64>),
    Pair(String, Box<Value>),
    Joined(Option<i64>),
}
