//! Which appends may continue in the storage of the sequence they extend.
//!
//! The storage of [`items`](super::items) is counted, so an item that holds
//! an older version of the sequence it is added to would keep itself alive.
//! That needs an element type through which a sequence of the same elements
//! can be reached, such as `type Tree ← Leaf(Int) | Node(Seq Tree)`. Appends
//! to those sequences copy, which adds no reference to an old version.
//!
//! A value may reach the append at a wider type than the one it was made at
//! (`Seq (Option Bottom)` is also a `Seq (Option (Seq Int))`). Storage keeps
//! the mark of the element type it grew at and only grows at that type again.
use super::{Kind, LinkedTypes, Plan, ScalarOp, TextOp};
use std::{
    collections::{BTreeMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

/// More distinct types than this below one element type count as recursive.
const KINDS: usize = 512;

impl Plan {
    /// The mark of each `concatSeq` step that may grow its first part.
    pub(super) fn growing(&self, types: &LinkedTypes) -> BTreeMap<usize, u64> {
        let mut known: Vec<(Kind, Option<u64>)> = Vec::new();
        let mut growing = BTreeMap::new();
        for (index, step) in self.steps.iter().enumerate() {
            let (ScalarOp::Text(TextOp::ConcatSeq, _), Kind::Seq(item)) =
                (&step.op, &self.slots[index + 1])
            else {
                continue;
            };
            let item = plain(item);
            let mark = match known.iter().find(|(kind, _)| *kind == item) {
                Some((_, mark)) => *mark,
                None => {
                    let mark = (!holds_itself(&item, types)).then(|| mark(&item));
                    known.push((item, mark));
                    mark
                }
            };
            growing.extend(mark.map(|mark| (index, mark)));
        }
        growing
    }
}

/// The kind without what does not change its storage: ranges and brands.
fn plain(kind: &Kind) -> Kind {
    let each = |kinds: &[Kind]| kinds.iter().map(plain).collect();
    match kind {
        Kind::Int(_) | Kind::I64 | Kind::U8 => Kind::INT,
        Kind::Seq(item) => Kind::Seq(plain(item).into()),
        Kind::Set(item) => Kind::Set(plain(item).into()),
        Kind::Option(item) => Kind::Option(plain(item).into()),
        Kind::Map(key, value) => Kind::Map(plain(key).into(), plain(value).into()),
        Kind::Result(ok, error) => Kind::Result(plain(ok).into(), plain(error).into()),
        Kind::Tuple(items) => Kind::Tuple(each(items)),
        Kind::Record(fields) => Kind::Record(
            fields
                .iter()
                .map(|(name, kind)| (name.clone(), plain(kind)))
                .collect(),
        ),
        Kind::Applied(id, args) => Kind::Applied(id.clone(), each(args)),
        Kind::Branded(_, _, item) => plain(item),
        kind => kind.clone(),
    }
}

fn mark(item: &Kind) -> u64 {
    let mut hasher = DefaultHasher::new();
    format!("{item:?}").hash(&mut hasher);
    hasher.finish()
}

/// Whether a value of this plain element kind can hold a sequence that has
/// items of the same kind. Unknown contents count as holding one.
fn holds_itself(item: &Kind, types: &LinkedTypes) -> bool {
    let mut seen = vec![item.clone()];
    let mut next = 0;
    while let Some(kind) = seen.get(next).cloned() {
        next += 1;
        let mut inner = Vec::new();
        match &kind {
            Kind::Seq(of) => {
                if fits(item, of) {
                    return true;
                }
                inner.push(plain(of));
            }
            Kind::Dense(of, _)
            | Kind::Set(of)
            | Kind::Option(of)
            | Kind::Secret(of)
            | Kind::Branded(_, _, of) => inner.push(plain(of)),
            Kind::Map(a, b) | Kind::Result(a, b) | Kind::Transition(a, b) => inner.extend([plain(a), plain(b)]),
            Kind::Tuple(items) => inner.extend(items.iter().map(plain)),
            Kind::Record(fields) => inner.extend(fields.iter().map(|(_, kind)| plain(kind))),
            Kind::ErrorSet(members) => {
                inner.extend(members.iter().map(|id| Kind::Nominal(id.clone())));
            }
            Kind::Nominal(id) | Kind::Applied(id, _) => {
                let Some(cases) = types.cases.get(id) else {
                    return true;
                };
                for case in cases {
                    let Ok(payload) = case.payload_kinds(&kind, &types.names) else {
                        return true;
                    };
                    inner.extend(payload.iter().map(plain));
                }
            }
            // A producer keeps captured values that its type does not name.
            Kind::Stream(..) => return true,
            // Tasks, channels, files and sockets are numbers in a table that
            // no storage owns. The others hold no value of a program.
            Kind::Task(_)
            | Kind::Sender(_)
            | Kind::Receiver(_)
            | Kind::OwnedFile
            | Kind::NetHandle
            | Kind::Int(_)
            | Kind::I64
            | Kind::U8
            | Kind::Real
            | Kind::F32
            | Kind::Bool
            | Kind::Unit
            | Kind::Rune
            | Kind::String
            | Kind::Bytes
            | Kind::Bottom
            | Kind::Utf8Error
            | Kind::IoError
            | Kind::RandomKey
            | Kind::RandomSeedError
            | Kind::EntropyError
            | Kind::SigningKey
            | Kind::Duration
            | Kind::Instant
            | Kind::Timestamp
            | Kind::NativeString
            | Kind::Path => {}
        }
        for kind in inner {
            if !seen.contains(&kind) {
                seen.push(kind);
            }
        }
        if seen.len() > KINDS {
            return true;
        }
    }
    false
}

/// Whether a value of plain kind `from` may also be used at kind `to`. This
/// accepts at least every conversion that keeps a sequence's storage.
fn fits(from: &Kind, to: &Kind) -> bool {
    let all = |from: &[Kind], to: &[Kind]| {
        from.len() == to.len() && from.iter().zip(to).all(|(from, to)| fits(from, to))
    };
    match (from, to) {
        (Kind::Bottom, _) => true,
        (from, Kind::Branded(_, _, to)) => fits(from, to),
        (Kind::Branded(_, _, from), to) => fits(from, to),
        (a, b) if a.whole() && b.whole() => true,
        (Kind::Seq(a) | Kind::Dense(a, _), Kind::Seq(b))
        | (Kind::Set(a), Kind::Set(b))
        | (Kind::Option(a), Kind::Option(b))
        | (Kind::Dense(a, _), Kind::Dense(b, _)) => fits(a, b),
        (Kind::Map(a, b), Kind::Map(c, d)) | (Kind::Result(a, b), Kind::Result(c, d)) => {
            fits(a, c) && fits(b, d)
        }
        (Kind::Tuple(a), Kind::Tuple(b)) => all(a, b),
        (Kind::Record(a), Kind::Record(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(name, kind)| b.iter().any(|(other, to)| name == other && fits(kind, to)))
        }
        (Kind::Applied(a, from), Kind::Applied(b, to)) => a == b && all(from, to),
        (
            Kind::ErrorSet(_) | Kind::Nominal(_) | Kind::Utf8Error | Kind::IoError,
            Kind::ErrorSet(_),
        ) => true,
        (Kind::Applied(..), Kind::ErrorSet(_)) => true,
        (from, to) => {
            from == to || std::mem::discriminant(from) == std::mem::discriminant(to) && opaque(from)
        }
    }
}

/// Kinds with parts that `fits` does not compare.
fn opaque(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Stream(..)
            | Kind::Secret(_)
            | Kind::Transition(..)
            | Kind::Task(_)
            | Kind::Sender(_)
            | Kind::Receiver(_)
    )
}

#[cfg(test)]
#[path = "grows/tests.rs"]
mod tests;
