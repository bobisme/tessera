use super::{IoFailure, Kind, Nominal, Scalar};
use crate::products;

// These members share the very same runtime representation as ordinary
// variants. Do not admit applied variants: their type arguments are erased
// at runtime and could give identical constructors different payload types.
fn members(kind: &Kind) -> Option<&[Nominal]> {
    match kind {
        Kind::Nominal(id) if !id.opaque && !id.secret => Some(std::slice::from_ref(id)),
        Kind::ErrorSet(members) => Some(members),
        _ => None,
    }
}

fn normalize(mut members: Vec<Nominal>) -> Option<Kind> {
    members.sort_unstable();
    members.dedup();
    match members.len() {
        0 => None,
        1 => members.pop().map(Kind::Nominal),
        _ => Some(Kind::ErrorSet(members.into())),
    }
}

pub(super) fn parse(tail: &str, parse: impl Fn(&str) -> Option<Kind>) -> Option<Kind> {
    let names = tail.strip_prefix('(')?.strip_suffix(')')?;
    let mut flattened = Vec::new();
    for name in products::split(names, ',') {
        flattened.extend_from_slice(members(&parse(name)?)?);
    }
    normalize(flattened)
}

pub(super) fn includes(expected: &[Nominal], actual: &Kind) -> bool {
    members(actual).is_some_and(|actual| {
        actual
            .iter()
            .all(|member| expected.binary_search(member).is_ok())
    })
}

pub(super) fn union(left: &Kind, right: &Kind) -> Option<Kind> {
    let mut combined = members(left)?.to_vec();
    combined.extend_from_slice(members(right)?);
    normalize(combined)
}

pub(super) fn join(left: &Kind, right: &Kind) -> Option<Kind> {
    // Keep existing Result behavior for matching types and Never. Unrelated
    // primitive types still need an explicit mapErr conversion.
    if left == right || *right == Kind::Bottom {
        Some(left.clone())
    } else if *left == Kind::Bottom {
        Some(right.clone())
    } else {
        union(left, right)
    }
}

pub(super) fn member_for(subject: &Kind, id: &Nominal) -> Option<Kind> {
    match subject {
        Kind::ErrorSet(items) => items
            .binary_search(id)
            .ok()
            .map(|index| Kind::Nominal(items[index].clone())),
        _ if subject.nominal() == Some(id) => Some(subject.clone()),
        _ => None,
    }
}

pub(super) fn io_origin(error: &Scalar) -> Option<&crate::ExecutionFailure> {
    let Scalar::Variant(_, _, fields) = error else {
        return None;
    };
    let mut origins = fields.iter().filter_map(|field| match field {
        Scalar::IoError(IoFailure { diagnostic, .. }) => diagnostic.as_deref(),
        _ => None,
    });
    let origin = origins.next()?;
    origins.next().is_none().then_some(origin)
}
