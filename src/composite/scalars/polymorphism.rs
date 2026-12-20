//! Calls are checked using the types inferred for their graph slots.
//! Unify signatures where a declaration or a value must stay monomorphic.
use super::Kind;
use crate::{SourceSpan, products::Layout};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

#[derive(Clone, Copy)]
pub(crate) enum Member {
    Data(usize),
    Function(usize),
    TakeCount,
    ReadOnly,
    FileLoan,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Declaration {
    Named(usize),
    Lambda(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Restriction {
    Computed(usize),
    Callback(usize),
}

pub(crate) struct Call {
    pub declaration: Option<Declaration>,
    pub site: SourceSpan,
    pub arguments: Vec<Layout<Member>>,
    pub result: Layout<Member>,
    pub effectful: bool,
    pub restriction: Option<Restriction>,
}

#[derive(Clone, PartialEq, Eq)]
enum Type {
    Data(Kind),
    Function(usize),
    TakeCount,
    ReadOnly,
    FileLoan,
}

impl Type {
    fn label(&self) -> String {
        match self {
            Self::Data(kind) => kind.to_string(),
            Self::Function(arity) => format!("function with {arity} arguments"),
            Self::TakeCount => "take count".into(),
            Self::ReadOnly => "ReadOnly".into(),
            Self::FileLoan => "scoped file borrow".into(),
        }
    }

    fn unify(&mut self, other: &Self) -> bool {
        if let (Self::Data(a), Self::Data(b)) = (&mut *self, other) {
            let Some(common) = a.common(b) else {
                return false;
            };
            *a = common;
            true
        } else {
            self == other
        }
    }
}

fn typed(layout: &Layout<Member>, slots: &[Kind]) -> Layout<Type> {
    let data = |member: &Member| match *member {
        Member::Data(slot) => Some(slots[slot].clone()),
        _ => None,
    };
    if let Some(kind) = Kind::from_layout(layout, data) {
        return Layout::Leaf(Type::Data(kind));
    }
    match layout {
        Layout::Leaf(Member::Function(arity)) => Layout::Leaf(Type::Function(*arity)),
        Layout::Leaf(Member::TakeCount) => Layout::Leaf(Type::TakeCount),
        Layout::Leaf(Member::ReadOnly) => Layout::Leaf(Type::ReadOnly),
        Layout::Leaf(Member::FileLoan) => Layout::Leaf(Type::FileLoan),
        Layout::Leaf(Member::Data(_)) => unreachable!("data slot has a type"),
        Layout::Tuple(items) => {
            Layout::Tuple(items.iter().map(|item| typed(item, slots)).collect())
        }
        Layout::Record(fields) => Layout::Record(
            fields
                .iter()
                .map(|(label, item)| (label.clone(), typed(item, slots)))
                .collect(),
        ),
    }
}

fn unify(a: &mut Layout<Type>, b: &Layout<Type>) -> bool {
    match (a, b) {
        (Layout::Leaf(a), Layout::Leaf(b)) => a.unify(b),
        (Layout::Tuple(a), Layout::Tuple(b)) => {
            a.len() == b.len() && a.iter_mut().zip(b).all(|(a, b)| unify(a, b))
        }
        (Layout::Record(a), Layout::Record(b)) => {
            a.len() == b.len()
                && a.iter_mut()
                    .zip(b)
                    .all(|((ka, a), (kb, b))| ka == kb && unify(a, b))
        }
        _ => false,
    }
}

#[derive(Clone)]
struct Signature {
    arguments: Layout<Type>,
    result: Layout<Type>,
}

impl Signature {
    fn label(&self) -> String {
        format!(
            "{} → {}",
            self.arguments.label(&Type::label),
            self.result.label(&Type::label)
        )
    }
}

fn constrain<K: Ord>(
    signatures: &mut BTreeMap<K, Signature>,
    key: K,
    signature: &Signature,
    site: &SourceSpan,
    what: &str,
) -> Result<(), String> {
    match signatures.entry(key) {
        Entry::Vacant(entry) => {
            entry.insert(signature.clone());
        }
        Entry::Occupied(mut entry) => {
            let prior = entry.get_mut();
            let mut common = prior.clone();
            if !unify(&mut common.arguments, &signature.arguments)
                || !unify(&mut common.result, &signature.result)
            {
                return Err(format!(
                    "line {}, byte {}: {what} is monomorphic: previous uses require {}, got {}",
                    site.line,
                    site.start + 1,
                    prior.label(),
                    signature.label(),
                ));
            }
            *prior = common;
        }
    }
    Ok(())
}

pub(super) fn check(calls: Vec<Call>, slots: &[Kind]) -> Result<(), String> {
    let effectful: BTreeSet<_> = calls
        .iter()
        .filter(|call| call.effectful)
        .filter_map(|call| call.declaration)
        .collect();
    let mut definitions = BTreeMap::new();
    let mut restricted = BTreeMap::new();
    for call in calls {
        let declaration = call.declaration.filter(|key| effectful.contains(key));
        if declaration.is_none() && call.restriction.is_none() {
            continue;
        }
        let signature = Signature {
            arguments: Layout::Tuple(call.arguments.iter().map(|arg| typed(arg, slots)).collect()),
            result: typed(&call.result, slots),
        };
        if let Some(declaration) = declaration {
            constrain(
                &mut definitions,
                declaration,
                &signature,
                &call.site,
                "effectful definition",
            )?;
        }
        if let Some(restriction) = call.restriction {
            let what = match restriction {
                Restriction::Computed(_) => "effectful computed function",
                Restriction::Callback(_) => "callback parameter",
            };
            constrain(&mut restricted, restriction, &signature, &call.site, what)?;
        }
    }
    Ok(())
}
