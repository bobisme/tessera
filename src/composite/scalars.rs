//! Type-check scalar slots lowered by the pipeline parser.
#[cfg(feature = "native-ir-trial")]
#[path = "../../performance/native-ir/src/scalars.rs"]
mod trial_scalars;
use super::{Graph, Op, parser, stages::Stage, types};
use crate::modules::variants::{Constructor, LinkedTypes};
use crate::modules::{
    Capability, ChannelOp, EffectBindings, EffectGrants, HostOp, ProviderError, ProviderSignature,
    TaskOp, provider_grant_denied, time_values,
};
use crate::observe::{
    Progress,
    coverage::{BranchKind, ScalarEvent, StepShape},
};
use crate::products::{self, Layout};
use crate::{ExecutionFailure, FailureClass, SourceSpan, source};
pub(crate) use runtime::{Nominal, NominalInfo};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fmt::Write;
use std::ops::Range;
use std::sync::Mutex;

pub(crate) mod adequacy;
#[cfg(test)]
mod admission_trial;
mod affine;
mod bytes;
mod call_lengths;
mod called;
pub(crate) mod contract_check;
pub(crate) use bytes::ByteOp;
mod collections;
mod context;
mod crypto;
mod data_plan;
mod durable;
mod equality;
mod error_sets;
mod exact;
pub(crate) mod examples;
mod expectations;
#[cfg(not(feature = "evaluator"))]
mod f64_math;
mod flow;
mod folding;
pub(crate) mod generate;
pub(crate) mod reach;
mod grows;
pub use folding::FoldBudget;
pub(crate) mod integer;
mod items;
mod json;
pub(crate) use json::JsonOp;
mod keys;
mod known_lengths;
mod lengths;
#[cfg(not(feature = "evaluator"))]
mod library;
// Until a build provides them.
#[cfg_attr(not(feature = "evaluator"), allow(dead_code))]
mod library_symbols;
#[cfg(feature = "evaluator")]
#[path = "scalars/library_table.rs"]
pub(crate) mod library;
mod limits;
pub(crate) mod local_types;
pub(crate) mod machine;
mod native_control;
mod native_durable;
mod native_effects;
#[cfg(not(feature = "evaluator"))]
pub(in crate::composite) mod native_ssa;
/// What the evaluator uses of it.
#[cfg(feature = "evaluator")]
mod native_ssa {
    pub(super) mod readers;
    /// Only the backend for Rust asks, which nothing here calls.
    pub(super) mod parts {
        use super::{super::Plan, readers::Readers};
        pub(in super::super) struct Parts {
            pub(in super::super) slots: Vec<usize>,
        }
        impl Parts {
            pub(in super::super) fn of(_: &Plan, _: &Readers, _: usize) -> Option<Self> {
                None
            }
        }
    }
}
#[cfg(not(feature = "evaluator"))]
pub(crate) use native_ssa::Dynamic as DynamicFailure;
#[cfg(not(feature = "evaluator"))]
pub(crate) use native_ssa::bench;
#[cfg(not(feature = "evaluator"))]
pub(crate) use native_ssa::effects::admitted_standalone as admitted_provider_imports;
#[cfg(not(feature = "evaluator"))]
pub(crate) use native_ssa::effects::{uses_loops, uses_paths};
#[cfg(test)]
#[cfg(not(feature = "evaluator"))]
pub(crate) use native_ssa::tasks::TaskKernels;
pub(crate) mod mutate;
mod native_tasks;
mod native_values;
mod network;
mod order;
mod origin_runtime;
pub(crate) mod origins;
pub(crate) use runtime::{Brand, BrandRole};
pub(crate) mod patterns;
pub(crate) mod polymorphism;
mod process;
mod random;
#[cfg(any(not(feature = "evaluator"), feature = "regex"))]
mod regex;
#[cfg(all(feature = "evaluator", not(feature = "regex")))]
mod regex {
    /// Only the launcher for programs with `std.regex` has it.
    pub(super) fn search(
        _: &str,
        _: &str,
        _: usize,
        _: impl FnMut(&mut dyn ExactSizeIterator<Item = Option<[usize; 2]>>),
    ) -> Result<(), String> {
        Err("this program was built without regular expressions".into())
    }
}
pub(crate) mod recursion;
mod ranges;
pub(crate) mod regions;
pub(crate) use random::RandomOp;
mod refinements;
mod repetition;
mod resources;
mod runtime;
mod schema;
mod sha256;
pub(crate) mod sized;
pub(crate) use schema::SchemaOp;
mod sums;
pub(crate) use sums::Sum;
// Only the evaluator reads plans. The rest writes them.
#[cfg_attr(not(any(test, feature = "evaluator")), allow(dead_code))]
pub(crate) mod stored;
mod streams;
pub(crate) mod symbolic;
pub(crate) use streams::{Region as StreamRegion, StreamOp};
mod table_storage;
mod tables;
mod tasks;
mod text;
mod texts;
mod time;
mod value_ops;
#[cfg(test)]
mod value_ops_tests;
mod words;
pub(crate) use repetition::{Repeat, Repetition};
use runtime::Binary;
pub use runtime::IoError;
use runtime::IoFailure;
pub(crate) use runtime::Unary;
pub(crate) use runtime::{Kind, Scalar};
pub(crate) use text::TextOp;

type IoDiagnostic = ExecutionFailure;

/// Variant types by linked name. An expanded plan repeats a few type texts many
/// thousands of times, so each one is parsed once.
#[derive(Default)]
pub(crate) struct TypeNames {
    names: BTreeMap<String, Nominal>,
    parsed: Mutex<HashMap<String, Option<Kind>>>,
}

impl From<BTreeMap<String, Nominal>> for TypeNames {
    fn from(names: BTreeMap<String, Nominal>) -> Self {
        Self {
            names,
            parsed: Mutex::default(),
        }
    }
}

/// Read only, since parsed types keep the names they were parsed with.
impl std::ops::Deref for TypeNames {
    type Target = BTreeMap<String, Nominal>;

    fn deref(&self) -> &Self::Target {
        &self.names
    }
}

impl TypeNames {
    /// Parse a type, asking `parameter` for each `Type` symbol in it.
    fn parse(&self, text: &str, parameter: &impl Fn(&str) -> Option<Kind>) -> Option<Kind> {
        let parse = || Kind::parse_in(text, 0, &self.names, parameter);
        // The same text can stand for another type at the next call.
        if text.contains("Type") {
            return parse();
        }
        if let Some(kind) = self.parsed.lock().unwrap().get(text) {
            return kind.clone();
        }
        let kind = parse();
        let mut parsed = self.parsed.lock().unwrap();
        parsed.insert(text.to_owned(), kind.clone());
        kind
    }
}

/// `S` and `R` in `Transition S R`, or None for `Transition Seq Int`.
fn transition_parts(ty: &str) -> Option<(&str, &str)> {
    let first = products::split_where(ty, char::is_whitespace).next()?;
    let stop = ty[first.len()..].trim_start();
    (!takes_argument(first) && !stop.is_empty()).then_some((first, stop))
}

fn takes_argument(ty: &str) -> bool {
    matches!(
        ty,
        "Seq" | "Set" | "Option" | "Secret" | "Type" | "Task" | "Sender" | "Receiver"
            | "Map" | "Result" | "Stream" | "Vec" | "Matrix" | "Array" | "Transition"
    )
}

/// Whether a type can start with this word in every program. `Counts` is the
/// type of `frequencies` in the vector graph.
pub(crate) fn type_word(name: &str) -> bool {
    takes_argument(name) || name == "Counts" || Kind::parse(name).is_some()
}

impl Kind {
    /// The generated accessor for a kind whose values own no storage.
    fn copy_name(&self) -> Option<&'static str> {
        Some(match self {
            Self::Int(_) | Self::I64 | Self::U8 => "int",
            Self::Real => "real",
            Self::F32 => "f32",
            Self::Bool => "bool",
            _ => return None,
        })
    }

    fn is_copy(&self) -> bool {
        self.copy_name().is_some()
    }

    /// Generated code that borrows this kind, building it only once.
    fn rust_ref(&self) -> String {
        rust_once("Kind", &self.rust())
    }

    fn rust(&self) -> String {
        match self {
            Self::Dense(el, shape) => {
                format!("Kind::Dense(({}).into(), {:?}.into())", el.rust(), shape)
            }
            Self::Seq(el) => format!("Kind::Seq(({}).into())", el.rust()),
            Self::Set(el) => format!("Kind::Set(({}).into())", el.rust()),
            Self::Option(el) => format!("Kind::Option(({}).into())", el.rust()),
            Self::Transition(state, stop) => format!(
                "Kind::Transition(({}).into(), ({}).into())",
                state.rust(),
                stop.rust()
            ),
            Self::Task(el) => format!("Kind::Task(({}).into())", el.rust()),
            Self::Sender(el) => format!("Kind::Sender(({}).into())", el.rust()),
            Self::Receiver(el) => format!("Kind::Receiver(({}).into())", el.rust()),
            Self::Map(a, b) => format!("Kind::Map(({}).into(), ({}).into())", a.rust(), b.rust()),
            Self::Result(a, b) => {
                format!("Kind::Result(({}).into(), ({}).into())", a.rust(), b.rust())
            }
            Self::Stream(a, b) => {
                format!("Kind::Stream(({}).into(), ({}).into())", a.rust(), b.rust())
            }
            Self::Tuple(items) => {
                let items = items.iter().map(Self::rust).collect::<Vec<_>>().join(", ");
                format!("Kind::Tuple(vec![{items}].into())")
            }
            Self::Record(fields) => {
                let fields = fields
                    .iter()
                    .map(|(key, kind)| format!("({key:?}.into(), {})", kind.rust()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("Kind::Record(vec![{fields}].into())")
            }
            Self::Nominal(id) => format!("Kind::Nominal({}.clone())", id.rust_ref()),
            Self::Applied(id, args) => {
                let args = args.iter().map(Self::rust).collect::<Vec<_>>().join(", ");
                format!(
                    "Kind::Applied({}.clone(), vec![{args}].into())",
                    id.rust_ref()
                )
            }
            Self::ErrorSet(ids) => {
                let ids = ids.iter().map(Nominal::rust).collect::<Vec<_>>().join(", ");
                format!("Kind::ErrorSet(vec![{ids}].into())")
            }
            Self::Branded(role, brand, payload) => {
                let file = brand.file.as_deref().map_or_else(
                    || "None".into(),
                    |file| format!("Some({})", rust_path(file)),
                );
                format!(
                    "Kind::Branded(BrandRole::{role:?}, Brand {{ scope: {}, file: {file}, line: {} }}, ({}).into())",
                    brand.scope,
                    brand.line,
                    payload.rust(),
                )
            }
            _ => format!("Kind::{self:?}"),
        }
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        Self::parse_in(text, 0, &BTreeMap::new(), &|_| None)
    }

    fn parse_at(text: &str, names: &TypeNames) -> Option<Self> {
        names.parse(text, &|_| None)
    }

    fn parse_in(
        text: &str,
        depth: usize,
        names: &BTreeMap<String, Nominal>,
        parameter: &impl Fn(&str) -> Option<Self>,
    ) -> Option<Self> {
        if depth >= 96 {
            return None;
        }
        let text = text.trim();
        let parse = |ty: &str| Self::parse_in(ty, depth + 1, names, parameter);
        if text.starts_with(['(', '⟨']) {
            return Self::from_layout(&products::parse_type_with_unit(text, true).ok()?, |ty| {
                parse(ty)
            });
        }
        if let Some((head, args)) = symbolic::application(text, names) {
            return Some(Self::Applied(
                head.clone(),
                args.map(parse).collect::<Option<_>>()?,
            ));
        }
        if let Some(("Type", symbol)) = text.split_once(char::is_whitespace) {
            return parameter(symbol.trim());
        }
        Some(match text {
            "Int" => Self::INT,
            "I64" => Self::I64,
            "U8" => Self::U8,
            "F64" => Self::Real,
            "F32" => Self::F32,
            "Bool" => Self::Bool,
            "Unit" => Self::Unit,
            "Never" => Self::Bottom,
            "Rune" => Self::Rune,
            "String" => Self::String,
            "Bytes" => Self::Bytes,
            "RandomKey" => Self::RandomKey,
            ty if ty
                .split_once(char::is_whitespace)
                .is_some_and(|(head, _)| head == "Secret") =>
            {
                let (_, inner) = ty.split_once(char::is_whitespace)?;
                Self::Secret(parse(inner)?.into())
            }
            "Duration" => Self::Duration,
            "Instant" => Self::Instant,
            "Timestamp" => Self::Timestamp,
            "NativeString" => Self::NativeString,
            "NetHandle" => Self::NetHandle,
            "OwnedFile" => Self::OwnedFile,
            "Path" => Self::Path,
            "RandomSeedError" => Self::RandomSeedError,
            "CryptoEntropyError" => Self::EntropyError,
            "Ed25519SigningKey" => Self::SigningKey,
            "Utf8Error" => Self::Utf8Error,
            "IOError" => Self::IoError,
            ty => {
                return names
                    .get(ty)
                    .filter(|id| id.arity == 0)
                    .cloned()
                    .map(Self::Nominal)
                    .or_else(|| {
                        types::interval(ty)
                            .map(|range| Self::Int(Some(range)))
                            .or_else(|| Self::parse_collection(ty, parse))
                            .or_else(|| {
                                let state = ty.strip_prefix("Transition ")?;
                                if let Some(state) = parse(state) {
                                    return Some(Self::transition(state));
                                }
                                let (state, stop) = transition_parts(state)?;
                                Some(Self::Transition(parse(state)?.into(), parse(stop)?.into()))
                            })
                    });
            }
        })
    }

    fn nominal(&self) -> Option<&Nominal> {
        match self {
            Self::Nominal(id) | Self::Applied(id, _) => Some(id),
            _ => None,
        }
    }

    fn from_layout<T>(layout: &Layout<T>, leaf: impl Fn(&T) -> Option<Self>) -> Option<Self> {
        product_value(
            layout,
            &leaf,
            |items| Self::Tuple(items.into()),
            |fields| Self::Record(fields.into()),
        )
    }

    fn ordered(&self) -> bool {
        match self {
            Self::Tuple(items) => items.iter().all(Self::ordered),
            _ => self.numeric() || matches!(self, Self::Rune | Self::String),
        }
    }

    /// Check that a destructuring pattern names every part in order.
    fn check_parts(&self, names: &[String]) -> Result<(), String> {
        let same = match self {
            Self::Tuple(items) => (0..items.len())
                .map(|i| i.to_string())
                .eq(names.iter().cloned()),
            Self::Record(fields) => fields.iter().map(|(name, _)| name).eq(names),
            _ => false,
        };
        same.then_some(()).ok_or_else(|| {
            format!(
                "destructuring pattern does not match product kind, arity or field order of {self}"
            )
        })
    }

    fn field(&self, name: &str) -> Option<(usize, &Self)> {
        match self {
            Self::Tuple(items) => {
                let i = source::natural(name).ok()?;
                Some((i, items.get(i)?))
            }
            Self::Record(fields) => fields
                .iter()
                .enumerate()
                .find_map(|(i, (key, kind))| (key == name).then_some((i, kind))),
            _ => None,
        }
    }

    pub(super) fn accepts(&self, actual: &Self) -> bool {
        self == actual
            || *actual == Self::Bottom
            || match (self, actual) {
                (&Self::INT, Self::Int(_)) => true,
                (Self::Int(Some((lo, hi))), Self::Int(Some((a, b)))) => a >= lo && b <= hi,
                (Self::Seq(a), Self::Seq(b)) | (Self::Set(a), Self::Set(b)) => a.accepts(b),
                (Self::Transition(a, b), Self::Transition(c, d)) => a.accepts(c) && b.accepts(d),
                (Self::Map(k, v), Self::Map(a, b)) => k.accepts(a) && v.accepts(b),
                (Self::Option(a), Self::Option(b)) => a.accepts(b),
                (Self::ErrorSet(members), actual) => error_sets::includes(members, actual),
                (Self::Result(a, b), Self::Result(c, d)) => a.accepts(c) && b.accepts(d),
                (Self::Stream(a, b), Self::Stream(c, d)) => a.accepts(c) && b.accepts(d),
                (Self::Tuple(a), Self::Tuple(b)) => {
                    a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| a.accepts(b))
                }
                (Self::Record(a), Self::Record(b)) => {
                    a.len() == b.len()
                        && a.iter()
                            .zip(b.iter())
                            .all(|((k, a), (l, b))| k == l && a.accepts(b))
                }
                (Self::Dense(a, dims), Self::Dense(b, actual)) => {
                    a.accepts(b)
                        && dims.len() == actual.len()
                        && dims
                            .iter()
                            .zip(actual.iter())
                            .all(|(a, b)| a.is_none() || b.is_none() || a == b)
                }
                _ => false,
            }
    }

    /// Whether a value of kind `actual` has this kind once its arrays are read
    /// as sequences. An array is a sequence whose length is known; the other
    /// direction needs a check, so it stays explicit.
    fn takes(&self, actual: &Self) -> bool {
        self.accepts(actual)
            || match (self, actual) {
                (Self::Seq(item), Self::Dense(_, shape)) if !shape.is_empty() => {
                    actual.element().is_some_and(|row| item.takes(&row))
                }
                (Self::Seq(a), Self::Seq(b))
                | (Self::Option(a), Self::Option(b)) => a.takes(b),
                (Self::Transition(a, b), Self::Transition(c, d)) => a.takes(c) && b.takes(d),
                (Self::Result(a, b), Self::Result(c, d)) => a.takes(c) && b.takes(d),
                (Self::Tuple(a), Self::Tuple(b)) => {
                    a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| a.takes(b))
                }
                (Self::Record(a), Self::Record(b)) => {
                    a.len() == b.len()
                        && a.iter()
                            .zip(b.iter())
                            .all(|((k, a), (l, b))| k == l && a.takes(b))
                }
                _ => false,
            }
    }

    /// Whether this is a one-dimensional array and `actual` a `Seq` that can be
    /// read as one if its length is known (`known_lengths`).
    fn needs_length(&self, actual: &Self) -> bool {
        matches!((self, actual), (Self::Dense(cell, shape), Self::Seq(item))
            if shape.len() == 1 && cell.accepts(item) && **item != Self::Bottom)
    }

    /// As [`Self::takes`], or if `actual` has such a `Seq` for an array.
    fn takes_measured(&self, actual: &Self) -> bool {
        self.takes(actual)
            || self.needs_length(actual)
            || match (self, actual) {
                (Self::Tuple(a), Self::Tuple(b)) => {
                    a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| a.takes_measured(b))
                }
                (Self::Record(a), Self::Record(b)) => {
                    let mut fields = a.iter().zip(b.iter());
                    a.len() == b.len()
                        && fields.all(|((k, a), (l, b))| k == l && a.takes_measured(b))
                }
                _ => false,
            }
    }

    /// The fields that lead to such arrays, through the products of a value.
    fn needed_lengths(&self, actual: &Self) -> Vec<Vec<usize>> {
        fn collect(to: &Kind, from: &Kind, path: &mut Vec<usize>, found: &mut Vec<Vec<usize>>) {
            let mut fields = |pairs: &mut dyn Iterator<Item = (&Kind, &Kind)>| {
                for (at, (to, from)) in pairs.enumerate() {
                    path.push(at);
                    collect(to, from, path, found);
                    path.pop();
                }
            };
            match (to, from) {
                (Kind::Tuple(a), Kind::Tuple(b)) => fields(&mut a.iter().zip(b.iter())),
                (Kind::Record(a), Kind::Record(b)) => {
                    fields(&mut a.iter().zip(b.iter()).map(|((_, a), (_, b))| (a, b)));
                }
                _ if to.needs_length(from) => found.push(path.clone()),
                _ => {}
            }
        }
        let mut found = Vec::new();
        collect(self, actual, &mut Vec::new(), &mut found);
        found
    }

    /// The kind where two values meet, reading an array as a sequence if the
    /// other value is one. It fixes a length only if both kinds do, because
    /// nothing compares the values here (bn-143g0).
    fn joined(&self, other: &Self) -> Option<Self> {
        self.common(other)
            .or_else(|| self.takes(other).then(|| self.proved_by(other)))
            .or_else(|| other.takes(self).then(|| other.proved_by(self)))
            .or_else(|| self.completed(other))
            .or_else(|| other.completed(self))
    }

    /// This kind, which takes `actual`, without the lengths that `actual` does
    /// not fix. `takes` lets an unknown length stand for any other.
    fn proved_by(&self, actual: &Self) -> Self {
        match (self, actual) {
            (Self::Dense(cell, dims), Self::Dense(_, known)) => {
                let dims = dims.iter().zip(known.iter());
                let dims = dims.map(|(dim, known)| dim.filter(|_| dim == known));
                Self::Dense(cell.clone(), dims.collect())
            }
            (Self::Seq(item), Self::Dense(..)) => actual
                .element()
                .map_or_else(|| self.clone(), |row| Self::seq(item.proved_by(&row))),
            (Self::Seq(a), Self::Seq(b)) => Self::seq(a.proved_by(b)),
            (Self::Option(a), Self::Option(b)) => Self::Option(a.proved_by(b).into()),
            (Self::Transition(a, b), Self::Transition(c, d)) => {
                Self::Transition(a.proved_by(c).into(), b.proved_by(d).into())
            }
            (Self::Map(k, v), Self::Map(_, b)) => Self::Map(k.clone(), v.proved_by(b).into()),
            (Self::Result(a, b), Self::Result(c, d)) => {
                Self::result(a.proved_by(c), b.proved_by(d))
            }
            (Self::Stream(a, b), Self::Stream(c, d)) => {
                Self::Stream(a.proved_by(c).into(), b.proved_by(d).into())
            }
            (Self::Tuple(a), Self::Tuple(b)) => {
                let items = a.iter().zip(b.iter());
                Self::Tuple(items.map(|(a, b)| a.proved_by(b)).collect())
            }
            (Self::Record(a), Self::Record(b)) => {
                let fields = a.iter().zip(b.iter());
                let fields = fields.map(|((name, a), (_, b))| (name.clone(), a.proved_by(b)));
                Self::Record(fields.collect())
            }
            // Other kinds fix no length, or take only themselves.
            _ => self.clone(),
        }
    }

    /// This kind with what `actual` says about the parts that are not known,
    /// as in the type of `[]` or `None()`. `None` if it is already complete.
    fn completed(&self, actual: &Self) -> Option<Self> {
        if !self.has_unresolved_component() {
            return None;
        }
        self.common(actual).or_else(|| match self {
            Self::Seq(item) if matches!(actual, Self::Dense(..)) => {
                let row = actual.element()?;
                Some(Self::seq(item.completed(&row)?))
            }
            _ => None,
        })
    }

    /// What a loop's step returns if `Continue` and `Stop` hold the same type.
    fn transition(state: Self) -> Self {
        let state = std::sync::Arc::new(state);
        Self::Transition(state.clone(), state)
    }

    /// What a loop with this state returns after `Stop` with this value.
    fn stopped(&self, stop: &Self) -> Self {
        if self.accepts(stop) { self } else { stop }.clone()
    }

    fn mentions_sequence(&self) -> bool {
        match self {
            Self::Seq(_) | Self::Bytes => true,
            Self::Option(item) => item.mentions_sequence(),
            Self::Result(ok, error) | Self::Transition(ok, error) => ok.mentions_sequence() || error.mentions_sequence(),
            Self::Tuple(items) => items.iter().any(Self::mentions_sequence),
            Self::Record(fields) => fields.iter().any(|(_, kind)| kind.mentions_sequence()),
            _ => false,
        }
    }

    fn common(&self, other: &Self) -> Option<Self> {
        match (self, other) {
            (a, b) if a == b => Some(a.clone()),
            (Self::Bottom, kind) | (kind, Self::Bottom) => Some(kind.clone()),
            (Self::Int(Some((a, b))), Self::Int(Some((c, d)))) => {
                Some(Self::Int(Some((*a.min(c), *b.max(d)))))
            }
            (Self::Int(_), Self::Int(_)) => Some(Self::INT),
            (Self::Seq(a), Self::Seq(b)) => Some(Self::seq(a.common(b)?)),
            (Self::Transition(a, b), Self::Transition(c, d)) => {
                let (state, stop) = (a.common(c)?, b.common(d)?);
                // `Stop([])` beside `Continue(names)` still means one type.
                if [&state, &stop].iter().all(|kind| **kind != Self::Bottom)
                    && (state.accepts(&stop) || stop.accepts(&state))
                {
                    return state.common(&stop).map(Self::transition);
                }
                Some(Self::Transition(state.into(), stop.into()))
            }
            (Self::Set(a), Self::Set(b)) => Some(Self::Set(a.common(b)?.into())),
            (Self::Map(k, v), Self::Map(a, b)) => {
                Some(Self::Map(k.common(a)?.into(), v.common(b)?.into()))
            }
            (Self::Option(a), Self::Option(b)) => Some(Self::Option(a.common(b)?.into())),
            (Self::Result(a, b), Self::Result(c, d)) => Some(Self::result(
                a.common(c)?,
                b.common(d).or_else(|| error_sets::union(b, d))?,
            )),
            (Self::ErrorSet(_), _) | (_, Self::ErrorSet(_)) => error_sets::union(self, other),
            (Self::Stream(a, b), Self::Stream(c, d)) => {
                Some(Self::Stream(a.common(c)?.into(), b.common(d)?.into()))
            }
            (Self::Tuple(a), Self::Tuple(b)) if a.len() == b.len() => Some(Self::Tuple(
                a.iter()
                    .zip(b.iter())
                    .map(|(a, b)| a.common(b))
                    .collect::<Option<_>>()?,
            )),
            (Self::Record(a), Self::Record(b)) if a.len() == b.len() => Some(Self::Record(
                a.iter()
                    .zip(b.iter())
                    .map(|((k, a), (l, b))| {
                        if k != l {
                            return None;
                        }
                        Some((k.clone(), a.common(b)?))
                    })
                    .collect::<Option<_>>()?,
            )),
            (Self::Dense(a, dims), Self::Dense(b, other)) if dims.len() == other.len() => {
                let shape = dims
                    .iter()
                    .zip(other.iter())
                    .map(|(a, b)| if a == b { *a } else { None })
                    .collect();
                Some(Self::Dense(a.common(b)?.into(), shape))
            }
            _ => None,
        }
    }

    fn require_bool(&self, operation: &str) -> Result<(), String> {
        self.require_public(operation)?;
        if *self == Self::Bool {
            Ok(())
        } else {
            Err(format!("{operation} needs scalar Bool, got {self}"))
        }
    }

    fn require_public(&self, operation: &str) -> Result<(), String> {
        if self.is_secret() {
            Err(format!("{operation} cannot disclose Secret data"))
        } else {
            Ok(())
        }
    }

    fn has_unresolved_component(&self) -> bool {
        match self {
            Self::Bottom => true,
            Self::Seq(element)
            | Self::Set(element)
            | Self::Dense(element, _)
            | Self::Option(element) => element.has_unresolved_component(),
            Self::Map(a, b) | Self::Result(a, b) => {
                a.has_unresolved_component() || b.has_unresolved_component()
            }
            Self::Tuple(items) | Self::Applied(_, items) => {
                items.iter().any(Self::has_unresolved_component)
            }
            Self::Record(fields) => fields
                .iter()
                .any(|(_, field)| field.has_unresolved_component()),
            _ => false,
        }
    }
}

fn rust_path(path: &std::path::Path) -> String {
    match path.to_str() {
        Some(path) => format!("{path:?}.into()"),
        None if cfg!(unix) => format!(
            "std::path::PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(vec!{:?}))",
            path.as_os_str().as_encoded_bytes()
        ),
        None => format!(
            "{:?}.into()",
            format!("\0{:?}", path.as_os_str().as_encoded_bytes())
        ),
    }
}

impl Nominal {
    fn rust_ref(&self) -> String {
        rust_once("Nominal", &self.rust())
    }

    fn rust(&self) -> String {
        // Preserve both module identity and the path shown in type errors.
        let module = rust_path(&self.module);
        format!(
            "Nominal::from(NominalInfo {{ module: {module}, name: {:?}.into(), snapshot: {:?}, opaque: {}, secret: {}, key: {}, arity: {} }})",
            self.name, self.snapshot, self.opaque, self.secret, self.key, self.arity,
        )
    }
}

/// Generated code that borrows a value which is the same on every use.
/// `share_constants` must rewrite the result before it is compiled.
fn rust_once(ty: &str, value: &str) -> String {
    // Generated literals escape control characters, so these cannot occur in
    // the value except around a constant nested in it.
    format!("\u{1}{ty}\u{2}{value}\u{3}")
}

/// Declare each distinct `rust_once` value in `code` once, and return the
/// declarations. Equal type identities then also compare by address.
/// Without threads, values are not `Sync`, so each belongs to the one thread
/// that uses it. It lives until the program exits, like a static.
fn share_constants(code: &mut String, threads: bool) -> String {
    let mut names = BTreeMap::new();
    let mut declarations = String::new();
    let mut open = vec![String::new()];
    for piece in code.split_inclusive(['\u{1}', '\u{3}']) {
        let text = piece.trim_end_matches(['\u{1}', '\u{3}']);
        open.last_mut().expect("balanced constants").push_str(text);
        if piece.ends_with('\u{1}') {
            open.push(String::new());
        } else if piece.ends_with('\u{3}') {
            let constant = open.pop().expect("balanced constants");
            let next = names.len();
            let index = *names.entry(constant).or_insert_with_key(|constant| {
                let (ty, value) = constant.split_once('\u{2}').expect("typed constant");
                if threads {
                    writeln!(declarations, "static ONCE_{next}: std::sync::LazyLock<{ty}> = std::sync::LazyLock::new(|| {value});")
                } else {
                    writeln!(declarations, "thread_local!(static ONCE_{next}: &'static {ty} = Box::leak(Box::new({value})));")
                }
                .unwrap();
                next
            });
            let use_site = open.last_mut().expect("balanced constants");
            if threads {
                write!(use_site, "(&*ONCE_{index})").unwrap();
            } else {
                write!(use_site, "ONCE_{index}.with(|once| *once)").unwrap();
            }
        }
    }
    *code = open.pop().expect("balanced constants");
    declarations
}

/// Generated code that compares the shapes inside `value` with `kind`. Most
/// kinds hold no arrays, so need no check.
fn rust_check(value: &str, kind: &Kind, failure: &str) -> String {
    if !kind.has_shape() {
        return String::new();
    }
    let kind = kind.rust_ref();
    format!("check_value({value}, {kind}).map_err(|e| {failure})?;")
}

/// Check a value whose type is known to be `actual`. An equal type has nothing
/// left to check, and a check in a loop would visit every item each time.
fn check_from(actual: &Kind, value: &Scalar, expected: &Kind) -> Result<(), String> {
    if actual == expected {
        return Ok(());
    }
    collections::check_value(value, expected)
}

/// Generated code for `check_from`.
fn rust_check_from(actual: &Kind, value: &str, kind: &Kind, failure: &str) -> String {
    if actual == kind {
        return String::new();
    }
    rust_check(value, kind, failure)
}

/// Generated code for a copy of the value at `place`, or for `place` itself
/// when a reference is enough.
fn rust_copy(place: String, borrow: bool, kind: &Kind) -> String {
    match kind.copy_name() {
        Some(name) => format!("{place}.copy_{name}()"),
        None if borrow => place,
        None => format!("{place}.clone()"),
    }
}

pub(crate) fn validate_type(text: &str, names: &BTreeMap<String, Nominal>) -> Result<(), String> {
    Kind::parse_in(text, 0, names, &|_| None)
        .ok_or_else(|| format!("unsupported or unknown scalar type '{text}'"))?
        .check_table_keys()
}

pub(crate) fn validate_payload(
    text: &str,
    names: &BTreeMap<String, Nominal>,
    parameters: &[String],
) -> Result<(), String> {
    Kind::parse_in(text, 0, names, &|name| {
        parameters.iter().any(|p| p == name).then_some(Kind::Bottom)
    })
    .ok_or_else(|| format!("unsupported or unknown scalar type '{text}'"))?
    .check_table_keys()
}

pub(crate) fn mentions_secret(signature: &str) -> bool {
    type_names(signature).any(is_secret_type_name)
}

pub(crate) fn is_secret_type_name(name: &str) -> bool {
    matches!(name, "Secret" | "Ed25519SigningKey")
}

/// Types of table keys. A variant with payloads of these types is a key too.
pub(crate) fn is_key_type_name(name: &str) -> bool {
    matches!(
        name,
        "Int" | "I64" | "U8" | "Bool" | "Rune" | "String" | "Bytes" | "Seq"
    )
}

pub(crate) fn type_names(text: &str) -> impl Iterator<Item = &str> {
    let mut tokens = source::scan(text).tokens.into_iter().peekable();
    std::iter::from_fn(move || {
        while let Some(token) = tokens.next() {
            if &text[token.span.clone()] == "Type"
                && tokens
                    .peek()
                    .is_some_and(|next| next.kind == source::Kind::Name)
            {
                tokens.next();
                continue;
            }
            if token.kind == source::Kind::Name
                && !tokens
                    .peek()
                    .is_some_and(|next| &text[next.span.clone()] == ":")
            {
                return Some(&text[token.span]);
            }
        }
        None
    })
}

pub(super) fn product_value<T, V>(
    layout: &Layout<T>,
    leaf: &impl Fn(&T) -> Option<V>,
    tuple: impl Copy + Fn(Vec<V>) -> V,
    record: impl Copy + Fn(Vec<(String, V)>) -> V,
) -> Option<V> {
    match layout {
        Layout::Leaf(id) => leaf(id),
        Layout::Tuple(items) => Some(tuple(
            items
                .iter()
                .map(|item| product_value(item, leaf, tuple, record))
                .collect::<Option<_>>()?,
        )),
        Layout::Record(fields) => Some(record(
            fields
                .iter()
                .map(|(key, item)| Some((key.clone(), product_value(item, leaf, tuple, record)?)))
                .collect::<Option<_>>()?,
        )),
    }
}

/// Generated code for a fixed list of values. Shared storage made from an array
/// needs one allocation, where a `Vec` needs two. A long array could overflow
/// the stack.
fn rust_cells(cells: &[String]) -> String {
    let vec = if cells.len() > 64 { "vec!" } else { "" };
    format!("{vec}[{}]", cells.join(", "))
}

pub(super) fn rust_product<T>(
    layout: &Layout<T>,
    value: &str,
    label: impl Fn(&str) -> String,
    leaf: impl Fn(&T) -> String,
) -> String {
    product_value(
        layout,
        &|id| Some(leaf(id)),
        |items| format!("{value}::Tuple({}.into())", rust_cells(&items)),
        |fields| {
            let fields = fields
                .iter()
                .map(|(key, value)| format!("({}, {value})", label(key)))
                .collect::<Vec<_>>();
            format!("{value}::Record({}.into())", rust_cells(&fields))
        },
    )
    .unwrap()
}

impl Unary {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "not" => Self::Not,
            "toInt" => Self::ToInt,
            "toI64" => Self::ToI64,
            "toU8" => Self::ToU8,
            "unicodeRune" => Self::ToRune,
            "toF64" => Self::ToReal,
            "toF32" => Self::ToF32,
            "sqrt" => Self::Sqrt,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Neg => "negate",
            Self::Not => "not",
            Self::Assert => "assert",
            Self::Require => REQUIRE,
            Self::Measure => "measure",
            Self::ToInt => "toInt",
            Self::ToI64 => "toI64",
            Self::ToRange(..) => "toInt",
            Self::ToU8 => "toU8",
            Self::ToRune => "unicodeRune",
            Self::ToReal => "toF64",
            Self::ToF32 => "toF32",
            Self::Sqrt => "sqrt",
        }
    }

    fn kind(self, arg: Kind) -> Result<Kind, String> {
        if matches!(self, Self::Measure) {
            return Ok(Kind::Unit);
        }
        if matches!(self, Self::Assert | Self::Require) {
            return arg.require_bool(self.name()).map(|()| Kind::Unit);
        }
        if matches!(self, Self::Not) {
            return if arg == Kind::Bool {
                Ok(Kind::Bool)
            } else {
                Err(format!("not needs Bool, got {arg}"))
            };
        }
        if !arg.numeric() {
            return Err(format!("{} needs a number, got {arg}", self.name()));
        }
        Ok(match self {
            Self::Not | Self::Assert | Self::Require | Self::Measure => unreachable!(),
            Self::Neg if arg.integer() => Kind::INT,
            Self::Neg if arg == Kind::U8 => {
                return Err("negate needs a type with negative values, and a U8 has none".into());
            }
            Self::Neg => arg,
            Self::ToInt => Kind::INT,
            Self::ToI64 => Kind::I64,
            Self::ToU8 => Kind::U8,
            Self::ToRune if arg.integer() => Kind::Rune,
            Self::ToRune => return Err(format!("unicodeRune needs an Int, got {arg}")),
            Self::ToRange(lo, hi) => Kind::Int(Some((lo, hi))),
            Self::ToReal => Kind::Real,
            Self::ToF32 => Kind::F32,
            Self::Sqrt if arg.whole() => {
                return Err(format!("sqrt needs an F64 or F32, got {arg}; use toF64"));
            }
            Self::Sqrt => arg,
        })
    }
}

impl Binary {
    fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Equal
                | Self::Unequal
                | Self::Less
                | Self::LessEqual
                | Self::Greater
                | Self::GreaterEqual
        )
    }

    fn is_order(self) -> bool {
        matches!(
            self,
            Self::Less | Self::LessEqual | Self::Greater | Self::GreaterEqual
        )
    }

    fn comparison(token: &str) -> Option<Self> {
        Some(match token {
            "=" | "==" => Self::Equal,
            "≠" | "!=" => Self::Unequal,
            "<" => Self::Less,
            "≤" | "<=" => Self::LessEqual,
            ">" => Self::Greater,
            "≥" | ">=" => Self::GreaterEqual,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "subtract",
            Self::Mul => "multiply",
            Self::Div => "divide",
            Self::Quotient => "quotient",
            Self::QuotientResult => "quotientResult",
            Self::Equal | Self::Unequal => "equality",
            Self::Less | Self::LessEqual | Self::Greater | Self::GreaterEqual => "order",
        }
    }

    fn kind(self, a: &Kind, b: &Kind) -> Result<Kind, String> {
        if matches!(self, Self::Equal | Self::Unequal) {
            if a.contains_brand(None) || b.contains_brand(None) {
                return Err("scoped origin values cannot be compared".into());
            }
            let common = a.joined(b).ok_or_else(|| {
                format!("equality (Eq) needs operands of the same kind, got {a} and {b}")
            })?;
            if common.has_unresolved_component() {
                return Err(format!(
                    "ambiguous equality (Eq) for {common}; supply an operand with a concrete type"
                ));
            }
            return Ok(Kind::Bool);
        }
        if self.is_order() {
            if matches!(a, Kind::Dense(..)) || matches!(b, Kind::Dense(..)) {
                return collections::mask_kind(a, b, true);
            }
            return if a.ordered() && a.common(b).is_some() {
                Ok(Kind::Bool)
            } else {
                Err(format!(
                    "ordering needs numbers, runes, strings or comparable tuples of the same kind, got {a} and {b}; use explicit sort keys for records and variants"
                ))
            };
        }
        if matches!(self, Self::Quotient | Self::QuotientResult) {
            return if a.whole() && b.whole() {
                let kind = whole_kind(a, b).ok_or_else(|| sized::mixed(self.name(), a, b))?;
                Ok(if matches!(self, Self::QuotientResult) {
                    Kind::result(kind, Kind::String)
                } else {
                    kind
                })
            } else {
                Err(format!("{} needs integers, got {a} and {b}", self.name()))
            };
        }
        if !a.numeric() || !b.numeric() {
            return Err(format!("{} needs numbers, got {a} and {b}", self.name()));
        }
        match (a, b) {
            (Kind::F32, Kind::F32) => Ok(Kind::F32),
            (Kind::F32, _) | (_, Kind::F32) => Err(format!(
                "cannot mix typed {a} with {b}; use an explicit numeric conversion"
            )),
            _ if a.whole() && b.whole() => {
                let kind = whole_kind(a, b).ok_or_else(|| sized::mixed(self.name(), a, b))?;
                Ok(if self == Self::Div { Kind::Real } else { kind })
            }
            _ => Ok(Kind::Real),
        }
    }
}

/// The type of arithmetic on two whole numbers, unless they have different
/// types.
fn whole_kind(a: &Kind, b: &Kind) -> Option<Kind> {
    match (a, b) {
        (Kind::Int(_), Kind::Int(_)) => Some(Kind::INT),
        (a, b) if a == b && a.sized() => Some(a.clone()),
        _ => None,
    }
}

/// A contiguous range of graph steps that executes only when selected.
#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub steps: Range<usize>,
    pub result: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum Interpolation {
    Text(String),
    Value(usize),
}

#[derive(Clone, Debug)]
pub(crate) enum ScalarOp {
    Argument(usize),
    Constant(Scalar, Option<f32>),
    Collection(Vec<usize>),
    Product(Layout<usize>, Vec<usize>),
    Construct(Constructor, Vec<usize>),
    Ascribe(String, Option<symbolic::Boundary>),
    /// An ascription that reads an array as a sequence. Type inference turns an
    /// `Ascribe` into this, so passes may treat `Ascribe` as the same value.
    ToSeq,
    Field(String),
    RecordUpdate(Vec<(String, usize)>),
    MatchProject(patterns::Projection),
    Match(patterns::Match),
    Unary(Unary),
    Binary(Binary, usize),
    /// `Binary` with a collection on either side. Type checking selects it.
    Elementwise(Binary, usize),
    Text(TextOp, [Option<usize>; 2]),
    Interpolate(Vec<Interpolation>),
    Host(HostOp, [Option<usize>; 2]),
    Task(TaskOp, Option<Block>),
    TaskGroup(TaskGroup),
    TaskPair(TaskPair),
    /// What the first block of a `TaskPair` hands to the second.
    PairInput(TaskOp),
    Channel(ChannelOp, Option<usize>),
    Origin(origins::Op),
    WithFile {
        scope: usize,
        body: Block,
    },
    ReadUpTo {
        scope: usize,
    },
    ArrayCall(std::sync::Arc<super::arrays::ArrayCall>, Vec<usize>),
    /// An operation on arrays, such as `x @ y`. It becomes an `ArrayCall` after
    /// type inference, so no later pass sees it.
    ArrayStep(super::arrays::ArrayOp, Vec<usize>),
    Recurse(recursion::Callee, Vec<usize>),
    Sum(Sum),
    Stream(StreamOp),
    Boundary(Block),
    /// `std.test.assertNear`. Only tests contain these two.
    Near {
        expected: usize,
        absolute: f64,
        relative: f64,
    },
    /// `std.test.expectFailure`. The origin is the lines of a declaration.
    ExpectFailure {
        class: FailureClass,
        origin: Option<std::ops::RangeInclusive<usize>>,
        body: Block,
    },
    Contract {
        predicate: Block,
        result: Option<usize>,
    },
    MapErrInput,
    MapErr {
        input: usize,
        mapper: Block,
    },
    Map {
        item: usize,
        body: Block,
        parallel: bool,
    },
    ParSum,
    MapItem,
    FoldItem,
    FoldState,
    TryFold {
        seed: usize,
        arguments: [usize; 2],
        body: Block,
    },
    Select {
        arms: [Block; 2],
    },
    Logical {
        rhs: Block,
        and: bool,
    },
    Chain(Vec<Block>),
    Repeat(Repeat),
    LoopInput {
        item: bool,
    },
    Transition {
        stop: bool,
    },
}

/// `std.task.bracket` runs the first block, then always the second with the
/// outcome of the first. `std.task.serve` runs the first block and then the
/// second with its result, again and again until the program should stop.
#[derive(Clone, Debug)]
pub(crate) struct TaskPair {
    pub(crate) op: TaskOp,
    pub(crate) blocks: [Block; 2],
    /// The slot of the second block's `PairInput`.
    pub(crate) input: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct TaskGroup {
    pub(crate) op: TaskOp,
    pub(crate) bodies: Vec<Block>,
    pub(crate) rights: usize,
    pub(crate) limit: Option<usize>,
    pub(crate) item: Option<usize>,
    pub(crate) deadline: Option<usize>,
}

impl ScalarOp {
    /// Whether the step runs no other steps and reaches neither the host nor
    /// the scheduler. It may still fail.
    fn only_makes_value(&self) -> bool {
        matches!(
            self,
            Self::Argument(_)
                | Self::Constant(..)
                | Self::Collection(_)
                | Self::Product(..)
                | Self::Construct(..)
                | Self::Ascribe(..)
                | Self::ToSeq
                | Self::Field(_)
                | Self::RecordUpdate(_)
                | Self::MatchProject(_)
                | Self::Unary(_)
                | Self::Binary(..)
                | Self::Elementwise(..)
                | Self::Text(..)
                | Self::Interpolate(_)
                | Self::Transition { .. }
        )
    }

    pub(crate) fn effect(&self) -> Option<&'static str> {
        if matches!(
            self,
            Self::Task(..) | Self::TaskGroup(_) | Self::Channel(..)
        ) || matches!(self, Self::TaskPair(pair) if pair.op.serves())
        {
            return Some("task.schedule");
        }
        match self {
            Self::Host(host, _) => host.effects().next(),
            Self::Origin(op) => op.capability().map(Capability::name),
            Self::WithFile { .. } | Self::ReadUpTo { .. } => Some(Capability::ReadText.name()),
            _ => None,
        }
    }

    pub(crate) fn product(layout: Layout<usize>) -> Self {
        fn collect(layout: &Layout<usize>, ids: &mut Vec<usize>) {
            match layout {
                Layout::Leaf(id) => ids.push(*id),
                Layout::Tuple(items) => items.iter().for_each(|item| collect(item, ids)),
                Layout::Record(fields) => fields.iter().for_each(|(_, item)| collect(item, ids)),
            }
        }
        let mut ids = vec![];
        collect(&layout, &mut ids);
        Self::Product(layout, ids)
    }

    pub(crate) fn literal(word: &str, negative: bool) -> Result<Self, &'static str> {
        let signed = if negative {
            format!("-{word}")
        } else {
            word.to_owned()
        };
        let (scalar, single) = if source::int_literal(word) {
            let x = source::signed_int(&signed)?;
            let single = if negative && x == 0 { -0.0 } else { x as f32 };
            (Scalar::int(x), single)
        } else {
            let x = source::real(word, negative)?;
            let single = signed
                .replace('_', "")
                .parse::<f32>()
                .map_err(|_| "invalid F32 literal")?;
            (Scalar::Real(x), single)
        };
        Ok(Self::Constant(scalar, Some(single)))
    }

    pub(crate) fn boolean(value: bool) -> Self {
        Self::Constant(Scalar::Bool(value), None)
    }

    pub(crate) fn unit() -> Self {
        Self::Constant(Scalar::Unit, None)
    }

    pub(crate) fn text_literal(raw: &str) -> Result<Self, String> {
        let scanned = source::scan(raw);
        let token = scanned.tokens.first().ok_or("expected text or rune")?;
        let scalar = match source::lower_text(raw, token)? {
            source::TextLiteral::Plain(s) => Scalar::String(s.into()),
            source::TextLiteral::Rune(ch) => Scalar::Rune(ch),
            source::TextLiteral::Interpolated(_) => {
                return Err(
                    "cannot execute interpolation: disclosure rights are unavailable".into(),
                );
            }
        };
        Ok(Self::Constant(scalar, None))
    }

    pub(crate) fn quotient(rhs: usize, recover: bool) -> Self {
        let op = if recover {
            Binary::QuotientResult
        } else {
            Binary::Quotient
        };
        Self::Binary(op, rhs)
    }

    pub(crate) fn comparison(token: &str, rhs: usize) -> Option<Self> {
        Some(Self::Binary(Binary::comparison(token)?, rhs))
    }

    pub(crate) fn is_equality(token: &str) -> bool {
        matches!(
            Binary::comparison(token),
            Some(Binary::Equal | Binary::Unequal)
        )
    }

    fn first_nested_step(&self) -> Option<usize> {
        self.nested().first().map(|block| block.steps.start)
    }

    fn repeats_region(&self) -> bool {
        matches!(
            self,
            Self::Repeat(_) | Self::TryFold { .. } | Self::Map { .. }
        )
    }

    fn nested(&self) -> &[Block] {
        match self {
            Self::Select { arms } => arms,
            Self::Logical { rhs, .. } => std::slice::from_ref(rhs),
            Self::Chain(links) => links,
            Self::Match(branch) => &branch.blocks,
            Self::Task(_, body) => body.as_slice(),
            Self::TaskGroup(group) => &group.bodies,
            Self::TaskPair(pair) => &pair.blocks,
            Self::Boundary(block)
            | Self::ExpectFailure { body: block, .. }
            | Self::Contract {
                predicate: block, ..
            }
            | Self::MapErr { mapper: block, .. }
            | Self::Map { body: block, .. }
            | Self::WithFile { body: block, .. }
            | Self::Origin(origins::Op::Scope { body: block, .. })
            | Self::TryFold { body: block, .. } => std::slice::from_ref(block),
            Self::Stream(op) => op
                .region()
                .map_or(&[], |region| std::slice::from_ref(&region.body)),
            Self::Repeat(repeat) => std::slice::from_ref(&repeat.body),
            _ => &[],
        }
    }

    fn operands(&self) -> impl Iterator<Item = usize> + '_ {
        let mut extra = [None; 3];
        match self {
            Self::Binary(_, rhs) | Self::Elementwise(_, rhs) => extra[0] = Some(*rhs),
            Self::Text(_, args) | Self::Host(_, args) => extra[..2].copy_from_slice(args),
            Self::Task(_, body) => extra[0] = body.as_ref().map(|body| body.result),
            Self::TaskGroup(group) => extra = [Some(group.rights), group.limit, group.deadline],
            Self::Channel(_, arg) => extra[0] = *arg,
            Self::Origin(op) => extra[0] = op.operand(),
            Self::Select { arms, .. } => {
                extra[..2].copy_from_slice(&arms.each_ref().map(|arm| Some(arm.result)));
            }
            Self::Logical { rhs, .. } => extra[0] = Some(rhs.result),
            Self::Sum(Sum::GetOr(fallback)) => extra[0] = Some(*fallback),
            Self::Stream(op) => extra[0] = op.operand(),
            Self::MapErr { mapper, .. } => extra[0] = Some(mapper.result),
            Self::Map { body, .. } => extra[0] = Some(body.result),
            Self::WithFile { body, .. } => extra[0] = Some(body.result),
            Self::TryFold { seed, body, .. } => extra = [Some(*seed), Some(body.result), None],
            Self::Contract { result, .. } => extra[0] = *result,
            Self::Near { expected, .. } => extra[0] = Some(*expected),
            Self::Repeat(repeat) => extra = [repeat.seed, Some(repeat.body.result), repeat.offsets],
            _ => {}
        }
        let (elements, links) = match self {
            Self::Collection(elements)
            | Self::Product(_, elements)
            | Self::ArrayCall(_, elements)
            | Self::ArrayStep(_, elements)
            | Self::Recurse(_, elements)
            | Self::Construct(_, elements) => (elements.as_slice(), &[][..]),
            Self::Chain(links) => (&[][..], links.as_slice()),
            Self::Match(branch) => (&[][..], branch.blocks.as_slice()),
            Self::TaskGroup(group) => (&[][..], group.bodies.as_slice()),
            Self::TaskPair(pair) => (&[][..], pair.blocks.as_slice()),
            _ => (&[][..], &[][..]),
        };
        extra
            .into_iter()
            .flatten()
            .chain(elements.iter().copied())
            .chain(
                match self {
                    Self::RecordUpdate(fields) => fields.as_slice(),
                    _ => &[],
                }
                .iter()
                .map(|(_, id)| *id),
            )
            .chain(links.iter().map(|link| link.result))
            .chain(
                match self {
                    Self::Interpolate(parts) => parts.as_slice(),
                    _ => &[],
                }
                .iter()
                .filter_map(|part| match part {
                    Interpolation::Value(id) => Some(*id),
                    Interpolation::Text(_) => None,
                }),
            )
    }

    fn kind(
        &self,
        src: usize,
        slots: &[Kind],
        inputs: &[Kind],
        hint: Option<&Kind>,
        names: &TypeNames,
    ) -> Result<Kind, String> {
        Ok(match *self {
            Self::Argument(i) => inputs[i].clone(),
            Self::Constant(Scalar::Int(_), _) => Kind::INT,
            Self::Constant(Scalar::Real(_), _) => Kind::Real,
            Self::Constant(Scalar::F32(_), _) => Kind::F32,
            Self::Constant(Scalar::Bool(_), _) => Kind::Bool,
            Self::Constant(Scalar::Unit, _) => Kind::Unit,
            Self::Constant(Scalar::Rune(_), _) => Kind::Rune,
            Self::Constant(Scalar::String(_), _) => Kind::String,
            Self::Constant(Scalar::Bytes(_), _) => Kind::Bytes,
            Self::Constant(
                Scalar::Seq(_)
                | Scalar::Map(_)
                | Scalar::Set(_)
                | Scalar::Dense { .. }
                | Scalar::Record(_)
                | Scalar::Tuple(_)
                | Scalar::Option(_)
                | Scalar::Result(_)
                | Scalar::Stream(_)
                | Scalar::SecretBytes(_)
                | Scalar::SigningKey(_)
                | Scalar::Task(..)
                | Scalar::Sender(_)
                | Scalar::Receiver(_)
                | Scalar::OwnedFile(..)
                | Scalar::Variant(..)
                | Scalar::Branded(..)
                | Scalar::Fragments(_)
                | Scalar::Transition { .. },
                _,
            ) => {
                unreachable!("collection literal has its own operation")
            }
            Self::Constant(Scalar::Utf8Error(_), _) => Kind::Utf8Error,
            Self::Constant(Scalar::IoError(_), _) => Kind::IoError,
            Self::Constant(Scalar::RandomKey(_), _) => Kind::RandomKey,
            Self::Constant(Scalar::RandomSeedError(_), _) => Kind::RandomSeedError,
            Self::Constant(Scalar::EntropyError(_), _) => Kind::EntropyError,
            Self::Constant(Scalar::Duration(_), _) => Kind::Duration,
            Self::Constant(Scalar::Instant(_), _) => Kind::Instant,
            Self::Constant(Scalar::Timestamp(_), _) => Kind::Timestamp,
            Self::Constant(Scalar::NativeString(_), _) => Kind::NativeString,
            Self::Constant(Scalar::Path(_), _) => Kind::Path,
            Self::Constant(Scalar::NetHandle(_), _) => Kind::NetHandle,
            Self::Collection(ref elements) => collections::literal_kind(elements, slots, hint)?,
            Self::Product(ref layout, _) => {
                Kind::from_layout(layout, |&id| Some(slots[id].clone())).unwrap()
            }
            Self::Construct(ref ctor, _) => Kind::Nominal(ctor.nominal.clone()),
            Self::Elementwise(op, rhs) => {
                collections::elementwise_kind(op, &slots[src], &slots[rhs])?
                    .expect("collection operand")
            }
            Self::ArrayCall(ref call, ref args) => call.kind(args.iter().map(|&id| &slots[id]))?,
            Self::ArrayStep(ref op, ref args) => {
                op.step_kind(&args.iter().map(|&id| &slots[id]).collect::<Vec<_>>())?
            }
            Self::Recurse(ref callee, ref args) => {
                let sized = callee.either.is_some() && args.iter().any(|&id| slots[id] == Kind::I64);
                let result = if sized {
                    sized::with_i64(&callee.result)
                } else {
                    callee.result.clone()
                };
                Kind::parse_at(&result, names)
                    .ok_or_else(|| format!("unsupported scalar type '{result}'"))?
            }
            Self::Ascribe(ref ty, _) => {
                let expected = match ty.as_str() {
                    sized::MEASURE if slots[src].sized() => slots[src].clone(),
                    sized::MEASURE => Kind::INT,
                    ty => Kind::parse_at(ty, names)
                        .ok_or_else(|| format!("unsupported scalar type '{ty}'"))?,
                };
                expected.check_table_keys()?;
                if !expected.takes_measured(&slots[src]) {
                    if slots[src].is_secret() {
                        return Err("type ascription cannot erase a Secret classification".into());
                    }
                    return Err(format!("expected {expected}, got {}", slots[src]));
                }
                expected
            }
            Self::ToSeq => unreachable!("introduced after type inference"),
            Self::Field(ref key) => {
                let kind = &slots[src];
                if matches!(kind, Kind::Secret(_)) {
                    kind.require_public("projection")?;
                }
                kind.field(key)
                    .map(|(_, field)| field.clone())
                    .ok_or_else(|| format!("type {kind} has no product field {key}"))?
            }
            Self::RecordUpdate(ref updates) => {
                let kind = &slots[src];
                if matches!(kind, Kind::Secret(_)) {
                    kind.require_public("record update")?;
                }
                if !matches!(kind, Kind::Record(_)) {
                    return Err("record update requires a structural record".into());
                }
                let mut updated = kind.clone();
                for (label, id) in updates {
                    let (at, expected) = kind
                        .field(label)
                        .ok_or_else(|| format!("record update has no field {label}"))?;
                    let actual = &slots[*id];
                    if let Some(complete) = expected.completed(actual) {
                        let Kind::Record(fields) = &updated else {
                            unreachable!("checked record")
                        };
                        let mut fields = fields.to_vec();
                        fields[at].1 = complete;
                        updated = Kind::Record(fields.into());
                        continue;
                    }
                    if !expected.takes(actual) {
                        if expected.is_secret() || actual.is_secret() {
                            return Err(format!(
                                "record update field {label} cannot change Secret classification"
                            ));
                        }
                        return Err(format!(
                            "record update field {label} expects {expected}, got {actual}"
                        ));
                    }
                }
                updated
            }
            Self::Unary(op) => {
                slots[src].require_public(op.name())?;
                op.kind(slots[src].clone())?
            }
            Self::Binary(op, rhs) => {
                slots[src].require_public(op.name())?;
                slots[rhs].require_public(op.name())?;
                if slots[src].contains_task() || slots[rhs].contains_task() {
                    return Err("task tickets cannot be compared".into());
                }
                op.kind(&slots[src], &slots[rhs])?
            }
            Self::Text(op, args) => {
                let arg = &slots[src];
                // A collection's length inherits its classification. A
                // Secret wrapper itself cannot be opened to compute length.
                if !matches!(op, TextOp::Length) || matches!(arg, Kind::Secret(_)) {
                    arg.require_public(op.name())?;
                }
                for id in args.into_iter().flatten() {
                    slots[id].require_public(op.name())?;
                }
                let kind = op.kind(arg, args.into_iter().flatten().map(|id| &slots[id]), hint)?;
                if arg.is_secret() {
                    Kind::Secret(kind.into())
                } else {
                    kind
                }
            }
            Self::MatchProject(ref field) => {
                slots[src].require_public("match")?;
                field.kind(&slots[src], names)?
            }
            Self::Match(ref branch) => branch.kind(slots)?,
            Self::Interpolate(_) => {
                for operand in self.operands() {
                    let kind = &slots[operand];
                    kind.require_public("interpolation")?;
                    if !kind.formats() {
                        return Err(format!("interpolation cannot format {kind}"));
                    }
                }
                Kind::String
            }
            Self::Host(HostOp::SystemSeed, _) => {
                Kind::result(Kind::RandomKey, Kind::RandomSeedError)
            }
            Self::Host(HostOp::Crypto(op), args) => {
                let [second, third] = args.map(|id| id.map(|i| &slots[i]));
                op.kind(&slots[src], second, third)?
            }
            Self::Host(HostOp::Time(op), args) => op.kind(
                std::iter::once(&slots[src]).chain(args.into_iter().flatten().map(|i| &slots[i])),
            )?,
            Self::Task(op, ref body) => {
                op.kind(&slots[src], body.as_ref().map(|body| &slots[body.result]))?
            }
            Self::TaskGroup(ref group) => group.kind(&slots[src], slots)?,
            Self::TaskPair(ref pair) => pair.kind(slots)?,
            Self::PairInput(op) if op.serves() => slots[src].clone(),
            Self::PairInput(_) => Kind::result(slots[src].clone(), Kind::Bool),
            Self::Channel(op, arg) => op.kind(&slots[src], arg.map(|arg| &slots[arg]))?,
            Self::Origin(ref op) => op.kind(&slots[src], slots)?,
            Self::WithFile { ref body, .. } => {
                resources::with_file_kind(&slots[src], &slots[body.result])?
            }
            Self::ReadUpTo { .. } => resources::read_kind(&slots[src])?,
            Self::Host(HostOp::ReplaceFileAtomic, args) => {
                let bytes = args[0].expect("checked host arity");
                slots[src].require_public("replaceFileAtomic")?;
                slots[bytes].require_public("replaceFileAtomic")?;
                if !matches!(slots[src], Kind::String | Kind::Path) || slots[bytes] != Kind::Bytes {
                    return Err("replaceFileAtomic expects a String or Path and Bytes".into());
                }
                Kind::result(Kind::Unit, Kind::IoError)
            }
            Self::Host(HostOp::Process(op), args) => {
                op.kind([&slots[src], &slots[args[0].unwrap_or(0)]])?
            }
            Self::Host(HostOp::Network(op), args) => op.kind(
                std::iter::once(&slots[src]).chain(args.into_iter().flatten().map(|i| &slots[i])),
            )?,
            Self::Host(op, args) if let Some(text) = op.read_is_text() => {
                slots[src].require_public(op.name())?;
                let limit = if op.capability() == Some(Capability::Stdin) {
                    Some(src)
                } else {
                    if !matches!(slots[src], Kind::Path | Kind::String) {
                        return Err(format!("{} expects a Path or String", op.name()));
                    }
                    args[0]
                };
                if let Some(limit) = limit {
                    slots[limit].require_public(op.name())?;
                    if !slots[limit].integer() {
                        return Err(format!("{} expects an Int byte limit", op.name()));
                    }
                }
                let value = if text { Kind::String } else { Kind::Bytes };
                if op.returns_result() {
                    Kind::result(value, Kind::IoError)
                } else {
                    value
                }
            }
            Self::Host(op, args) => {
                for (index, id) in std::iter::once(src)
                    .chain(args.into_iter().flatten())
                    .enumerate()
                {
                    slots[id].require_public(op.name())?;
                    let path = match op.capability() {
                        Some(Capability::Rename) => true,
                        Some(Capability::WriteText) => index == 0,
                        _ => false,
                    };
                    if slots[id] != Kind::String && !(path && slots[id] == Kind::Path) {
                        let expected = if path { "Path or String" } else { "String" };
                        return Err(format!("{} expects {expected} arguments", op.name()));
                    }
                }
                if op.returns_result() {
                    Kind::result(Kind::Unit, Kind::IoError)
                } else {
                    Kind::Unit
                }
            }
            Self::Sum(op) => op.kind(&slots[src], slots)?,
            Self::Stream(ref op) => op.kind(&slots[src], slots)?,
            Self::Boundary(_) | Self::FoldState => slots[src].clone(),
            Self::Near { expected, .. } => {
                expectations::near_kind(&slots[src], &slots[expected])?;
                Kind::Unit
            }
            Self::ExpectFailure { .. } => Kind::Unit,
            Self::Contract { result, .. } => {
                slots[src].require_bool(if result.is_some() {
                    "ensures"
                } else {
                    "requires"
                })?;
                Kind::Unit
            }
            Self::MapErrInput => {
                slots[src].require_public("mapErr")?;
                match &slots[src] {
                    Kind::Result(_, err) => err.as_ref().clone(),
                    other => return Err(format!("mapErr expects a Result, got {other}")),
                }
            }
            Self::MapErr { ref mapper, .. } => {
                let Kind::Result(ok, _) = &slots[src] else {
                    unreachable!("checked mapErr operand")
                };
                Kind::result(ok.as_ref().clone(), slots[mapper.result].clone())
            }
            Self::MapItem | Self::FoldItem => {
                let operation = if matches!(self, Self::MapItem) {
                    "map"
                } else {
                    "tryFold"
                };
                slots[src].require_public(operation)?;
                slots[src].linear_element().cloned().ok_or_else(|| {
                    format!(
                        "{operation} expects a sequence or vector, got {}",
                        slots[src]
                    )
                })?
            }
            Self::Map { ref body, .. } => Kind::seq(slots[body.result].clone()),
            Self::ParSum => {
                slots[src].require_public("parSum")?;
                let item = slots[src].linear_element();
                if !item.is_some_and(Kind::whole) {
                    return Err(format!(
                        "parSum expects an integer sequence or vector, got {}",
                        slots[src]
                    ));
                }
                item.filter(|item| item.sized()).cloned().unwrap_or(Kind::INT)
            }
            Self::TryFold { seed, ref body, .. } => {
                let state = &slots[seed];
                slots[body.result].require_public("tryFold")?;
                let Kind::Result(next, err) = &slots[body.result] else {
                    return Err(format!(
                        "tryFold step must return Result, got {}",
                        slots[body.result]
                    ));
                };
                if !state.accepts(next) {
                    return Err(format!(
                        "tryFold step must preserve state type {state}, got {next}"
                    ));
                }
                Kind::result(state.clone(), err.as_ref().clone())
            }
            Self::Select { ref arms, .. } => {
                slots[src].require_bool(self.name())?;
                let [yes, no] = arms.each_ref().map(|arm| &slots[arm.result]);
                yes.joined(no).ok_or_else(|| {
                    format!(
                        "{} needs a common arm type, got {yes} and {no}",
                        self.name()
                    )
                })?
            }
            Self::Logical { ref rhs, .. } => {
                slots[src].require_bool(self.name())?;
                slots[rhs.result].require_bool(self.name())?;
                Kind::Bool
            }
            Self::Chain(ref links) => {
                slots[src].require_bool(self.name())?;
                for link in links {
                    slots[link.result].require_bool(self.name())?;
                }
                Kind::Bool
            }
            Self::LoopInput { item: false } => slots[src].clone(),
            Self::LoopInput { item: true } => slots[src].element().ok_or_else(|| {
                format!(
                    "ordered traversal needs a Seq or dense array, got {}",
                    slots[src]
                )
            })?,
            Self::Repeat(ref repeat) => repeat.kind.kind(
                &slots[src],
                repeat.offsets.map(|id| &slots[id]),
                repeat.seed.map(|id| &slots[id]),
                &slots[repeat.body.result],
            )?,
            Self::Transition { stop } => {
                let (value, other) = (slots[src].clone().into(), Kind::Bottom.into());
                if stop {
                    Kind::Transition(other, value)
                } else {
                    Kind::Transition(value, other)
                }
            }
        })
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Argument(_) => "input",
            Self::Constant(..) | Self::Collection(_) | Self::Product(..) => "literal",
            Self::Construct(..) => "constructor",
            Self::Ascribe(..) => "type ascription",
            Self::ToSeq => "array to Seq",
            Self::Field(_) => "projection",
            Self::RecordUpdate(_) => "record update",
            Self::MatchProject(_) => "pattern projection",
            Self::Match(_) => "match",
            Self::Unary(op) => op.name(),
            Self::Binary(op, _) => op.name(),
            Self::Text(op, _) => op.name(),
            Self::Interpolate(_) => "interpolation",
            Self::Host(op, _) => op.name(),
            Self::Task(op, _) => op.name(),
            Self::TaskGroup(group) => group.op.name(),
            Self::TaskPair(TaskPair { op, .. }) | Self::PairInput(op) => op.pair_name(),
            Self::Channel(op, _) => op.name(),
            Self::WithFile { .. } => "withFile",
            Self::Origin(op) => op.name(),
            Self::ReadUpTo { .. } => "readUpTo",
            Self::Elementwise(op, _) => op.name(),
            Self::ArrayCall(call, _) => call.operation().unwrap_or("array_call"),
            Self::ArrayStep(op, _) => op.step_name(),
            Self::Recurse(..) => "recursive call",
            Self::Sum(op) => op.name(),
            Self::Stream(op) => op.name(),
            Self::Boundary(_) => "result boundary",
            Self::Contract {
                result: Some(_), ..
            } => "ensures",
            Self::Contract { result: None, .. } => "requires",
            Self::Near { .. } => "assertNear",
            Self::ExpectFailure { .. } => "expectFailure",
            Self::MapErrInput | Self::MapItem | Self::FoldItem | Self::FoldState => {
                "callback argument"
            }
            Self::MapErr { .. } => "mapErr",
            Self::Map { parallel: true, .. } => "parMap",
            Self::Map {
                parallel: false, ..
            } => "map",
            Self::ParSum => "parSum",
            Self::TryFold { .. } => "tryFold",
            Self::Select { .. } => "if",
            Self::Logical { and: true, .. } => "and",
            Self::Logical { and: false, .. } => "or",
            Self::Chain(_) => "comparison chain",
            Self::Repeat(repeat) => repeat.kind.name(),
            Self::LoopInput { item: true } => "loop item",
            Self::LoopInput { item: false } => "loop state",
            Self::Transition { stop: true } => "Stop",
            Self::Transition { stop: false } => "Continue",
        }
    }
}

/// The values that meet at a step, each with the kind it takes there.
fn joined_operands<'a>(
    step: &'a Step,
    index: usize,
    slots: &'a [Kind],
) -> impl Iterator<Item = (Kind, usize)> + 'a {
    let result = &slots[index + 1];
    let operands: Vec<_> = match &step.op {
        ScalarOp::ToSeq => vec![(result.clone(), step.src)],
        ScalarOp::Select { .. } | ScalarOp::Match(_) => context::branch_results(&step.op)
            .into_iter()
            .map(|id| (result.clone(), id))
            .collect(),
        ScalarOp::Collection(items) => match result {
            Kind::Seq(item) => items.iter().map(|&id| ((**item).clone(), id)).collect(),
            _ => vec![],
        },
        ScalarOp::RecordUpdate(updates) => updates
            .iter()
            .filter_map(|(label, id)| Some((result.field(label)?.1.clone(), *id)))
            .collect(),
        &ScalarOp::Binary(Binary::Equal | Binary::Unequal, rhs) => slots[step.src]
            .joined(&slots[rhs])
            .map(|kind| vec![(kind.clone(), step.src), (kind, rhs)])
            .unwrap_or_default(),
        _ => vec![],
    };
    // Other differences, such as a wider error set, are not conversions.
    operands
        .into_iter()
        .filter(|(kind, id)| kind.takes(&slots[*id]))
}

struct Step {
    src: usize,
    op: ScalarOp,
    line: usize,
    origin: Option<SourceSpan>,
    call: Option<SourceSpan>,
    call_lines: Vec<usize>,
    helper_depth: usize,
}

impl Step {
    fn failure(&self, message: String) -> Exit {
        // An Int can be too large in any operation.
        let class = if integer::is_limit(&message) {
            FailureClass::ResourceLimit
        } else {
            self.op.failure_class()
        };
        let mut failure = ExecutionFailure::new(class, self.op.name(), message);
        failure.declaration = self.origin.clone().map(Box::new);
        failure.call = self.call.clone().map(Box::new);
        failure.into()
    }
}

pub(crate) struct Plan {
    inputs: Vec<Kind>,
    extent_signature: Option<symbolic::Entry>,
    pub(crate) slots: Vec<Kind>,
    steps: Vec<Step>,
    closures: BTreeMap<usize, parser::ScalarClosure>,
    /// The steps of each expanded call, inner calls first.
    regions: Vec<regions::Region>,
    outputs: Vec<(String, usize)>,
    output_kinds: Vec<Kind>,
    result_layout: crate::products::Layout<usize>,
    structured: bool,
    has_secret_data: bool,
    signature: Option<SourceSpan>,
    durable_names: BTreeMap<usize, String>,
    durable_output: Option<SourceSpan>,
    ordering: Option<order::Ordering>,
    continuations: tasks::Lowering,
    /// Steps where an array meets a sequence and is read as one.
    array_reads: BTreeSet<usize>,
    data: data_plan::DataPlan,
    strict_optimization: bool,
    folds: folding::Folds,
    /// Where ranges are made and where one must become a list.
    ranges: Vec<ranges::Note>,
    /// Appends that may grow their first part in place.
    growing: BTreeMap<usize, u64>,
    lints: Vec<String>,
    /// First step of a benchmark's measured expression.
    measured: Option<usize>,
    /// Every recursive function reached, unless this plan is one itself.
    recursive: Vec<std::sync::Arc<recursion::Function>>,
    /// The lengths that calls take as equal, by the step that checks one.
    #[cfg(debug_assertions)]
    equal_lengths: BTreeMap<usize, Vec<(lengths::Place, lengths::Witness)>>,
}

/// Why a program does not compile.
pub(crate) struct Refused {
    pub message: String,
    /// The lengths of a call may differ, which no other evaluator can say.
    pub lengths: bool,
    /// An Int could be rounded, which this evaluator says with its name.
    pub rounds: bool,
    /// Helpers to compile once and call, if expanding them made the program
    /// too large.
    pub call: Vec<String>,
}

impl From<parser::called::Error> for Refused {
    fn from(error: parser::called::Error) -> Self {
        Self {
            call: error.call,
            ..error.message.into()
        }
    }
}

impl From<String> for Refused {
    fn from(message: String) -> Self {
        Self {
            message,
            lengths: false,
            rounds: false,
            call: vec![],
        }
    }
}

impl From<&str> for Refused {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl From<Refused> for ExecutionFailure {
    fn from(refused: Refused) -> Self {
        refused.message.into()
    }
}

struct ScalarRust<'a, 'b> {
    sites: &'a super::native::Sites<'b>,
    readers: native_ssa::readers::Readers,
    structured: bool,
    #[cfg(test)]
    task_kernels: Option<&'a TaskKernels>,
}

impl ScalarRust<'_, '_> {
    fn site(
        &self,
        operation: &str,
        declaration: Option<SourceSpan>,
        call: Option<SourceSpan>,
    ) -> String {
        self.sites.site(operation, declaration, call)
    }
}

enum Input<'a> {
    /// The text, and the lengths that `--dims` names.
    Launcher(&'a str, &'a str),
    Simulation(&'a [serde_json::Value]),
    Machine(&'a [Scalar]),
}

type Evaluated = (
    String,
    Vec<String>,
    Option<Result<(), crate::simulation::ReturnedError>>,
);

#[derive(Default)]
struct EvaluationMode {
    reference: bool,
    limits: crate::ExecutionLimits,
}

struct Evaluation<'inputs, 'provider, 'grants> {
    /// Owned if the caller gave them away.
    inputs: Cow<'inputs, [Scalar]>,
    values: Vec<Scalar>,
    warnings: Vec<String>,
    output: Option<String>,
    provider: Option<&'provider mut EffectBindings<'grants>>,
    reference: bool,
    optimize: bool,
    tasks: tasks::Tasks,
    task_checkpoint: Option<usize>,
    worker: bool,
    meter: limits::Meter,
    fold_indexes: data_plan::sorted_folds::Indexes,
    /// Open calls to recursive functions.
    depth: usize,
}

impl Evaluation<'_, '_, '_> {
    fn parallel(&self) -> bool {
        self.optimize && !self.worker
    }
}

enum Exit {
    Failure(ExecutionFailure),
    Return(Scalar),
    Cancelled,
    Blocked(crate::task::Wait),
    Yielded,
    Sleeping(crate::simulation::Timer),
    /// Like `Sleeping`, but the operation is attempted again afterwards.
    Waiting(crate::simulation::Timer),
    JoiningGroup(u64),
}

impl From<ExecutionFailure> for Exit {
    fn from(failure: ExecutionFailure) -> Self {
        Self::Failure(failure)
    }
}

impl Exit {
    fn failure_class(&self) -> Option<FailureClass> {
        match self {
            Self::Failure(failure) => Some(failure.class),
            Self::Return(_)
            | Self::Cancelled
            | Self::Blocked(_)
            | Self::Yielded
            | Self::Sleeping(_)
            | Self::Waiting(_)
            | Self::JoiningGroup(_) => None,
        }
    }
}

fn host_value<T>(
    op: HostOp,
    result: Result<T, ProviderError>,
    bare: impl FnOnce(T) -> Scalar,
) -> Result<Scalar, ExecutionFailure> {
    match result {
        Ok(value) if op.returns_result() => Ok(Scalar::ok(bare(value))),
        Ok(value) => Ok(bare(value)),
        Err(ProviderError::Modeled(error)) if op.returns_result() => {
            Ok(Scalar::Result(Err(Scalar::IoError(IoFailure {
                error,
                diagnostic: None,
                report_at_entry: false,
            })
            .into())))
        }
        Err(ProviderError::Modeled(error)) => Err(ExecutionFailure::new(
            FailureClass::HostOperation,
            op.name(),
            format!("{}: {error}", op.name()),
        )),
        Err(ProviderError::Abort(failure)) => Err(failure),
    }
}

/// Whether the signature, or a record update in the body, needs this evaluator.
pub(crate) fn declared(source: &str) -> bool {
    types::signature(source).is_some_and(|(_, _, sig)| {
        signature(sig) || (interpreter_signature(sig) && source::has_record_update(source))
    })
}

pub(crate) fn signature(sig: &str) -> bool {
    sig.split_once('→').is_some_and(|(args, result)| {
        let explicit_collection = source::scan(sig).tokens.iter().any(|t| {
            matches!(
                &sig[t.span.clone()],
                "Seq" | "Map" | "Set" | "Option" | "Result"
            )
        });
        // An existing ranked program keeps its array backend. Mixed collection
        // and dense signatures use the interpreter's JSON argument convention.
        symbolic::heterogeneous_inputs(args)
            || args.trim() == "()"
            || products::split(args, '×').all(|arg| match Kind::parse(arg) {
                Some(Kind::Dense(..)) => explicit_collection || mentions_secret(result),
                Some(_) => true,
                None => false,
            })
    })
}

pub(crate) fn interpreter_signature(sig: &str) -> bool {
    sig.split_once('→').is_some_and(|(args, result)| {
        products::split(args, '×').all(known_type) && known_type(result)
    })
}

/// Whether this evaluator has the type, whose extents may have names.
pub(crate) fn known_type(ty: &str) -> bool {
    let erased = symbolic::without_names(ty);
    Kind::parse(erased.as_deref().unwrap_or(ty)).is_some()
}

pub(crate) fn has_repetition(body: &str) -> bool {
    let tokens = source::inline_interpolations(body, source::scan(body).tokens);
    tokens.iter().any(|token| {
        token.kind == source::Kind::Name && {
            let name = &body[token.span.clone()];
            matches!(name, "for" | "match") || Repetition::named(name).is_some()
        }
    })
}

// Context can choose the precision of a literal used directly. Leave shared
// slots alone so another use cannot change an earlier operation's type.
fn specialize_f32(
    id: usize,
    uses: &[usize],
    steps: &mut [Step],
    slots: &mut [Kind],
) -> Result<(), String> {
    if let Some(step) = id.checked_sub(1).and_then(|i| steps.get_mut(i))
        && let ScalarOp::Constant(_, Some(value)) = step.op
        && uses[id] == 1
    {
        if !value.is_finite() {
            return Err(format!("line {}: literal outside F32 range", step.line));
        }
        step.op = ScalarOp::Constant(Scalar::F32(value), None);
        slots[id] = Kind::F32;
    }
    Ok(())
}

/// The source text of a slot, if it is a name or a number.
fn slot_text(
    graph: &Graph,
    steps: &[Step],
    helpers: &BTreeMap<String, symbolic::Helper>,
    id: usize,
) -> Option<String> {
    // The result of a call carries the name of the function, which is not a value.
    let mut names = graph.names.iter().rev();
    let name = names.find(|(name, _, slot)| {
        *slot == id && !helpers.contains_key(name) && !name.starts_with("tesMod")
    });
    match (name, id.checked_sub(1).and_then(|step| steps.get(step))) {
        (Some((name, ..)), _) => Some(name.clone()),
        (None, Some(step)) => match &step.op {
            ScalarOp::Constant(Scalar::Int(value), _) => Some(value.to_string()),
            ScalarOp::Text(TextOp::Index, [Some(at), None]) => {
                let text = |id| slot_text(graph, steps, helpers, id);
                Some(format!("{}[{}]", text(step.src)?, text(*at)?))
            }
            _ => None,
        },
        _ => None,
    }
}

/// How to write the arithmetic of a slot with Ints, if its operands have text.
fn with_ints(steps: &[Step], id: usize, text: &impl Fn(usize) -> Option<String>) -> Option<String> {
    let step = steps.get(id.checked_sub(1)?)?;
    let literal = |id: usize| {
        let step = id.checked_sub(1).and_then(|at| steps.get(at));
        step.is_some_and(|step| matches!(step.op, ScalarOp::Constant(..)))
    };
    match step.op {
        ScalarOp::Binary(op @ (Binary::Add | Binary::Sub | Binary::Mul), rhs) => {
            let [left, right] = [step.src, rhs].map(|id| {
                let text = text(id)?;
                Some(if literal(id) { text } else { format!("toInt({text})") })
            });
            let symbol = mutate::Operator::Binary(op).symbol();
            Some(format!("{} {symbol} {}", left?, right?))
        }
        ScalarOp::Text(TextOp::Reduce(op), _) => {
            let name = if op == Binary::Mul { "product" } else { "sum" };
            Some(format!("{name}(map(toInt, {}))", text(step.src)?))
        }
        _ => None,
    }
}

/// The kinds of two arithmetic operands. `length(x)` takes F32 from the other
/// one, as a literal does and as the array evaluator types it.
fn arithmetic_kinds(op: Binary, ids: [usize; 2], steps: &[Step], slots: &[Kind]) -> [Kind; 2] {
    let counts = |id: usize| {
        let step = id.checked_sub(1).and_then(|i| steps.get(i));
        slots[id] == Kind::INT
            && step.is_some_and(|step| matches!(step.op, ScalarOp::Text(TextOp::Length, _)))
    };
    let arithmetic = matches!(op, Binary::Add | Binary::Sub | Binary::Mul | Binary::Div);
    [(ids[0], ids[1]), (ids[1], ids[0])].map(|(id, other)| {
        if arithmetic && *slots[other].cell() == Kind::F32 && counts(id) {
            Kind::F32
        } else {
            slots[id].clone()
        }
    })
}

// Comparison with a directly used integer literal can use the other
// operand's F64 type, provided the literal survives conversion exactly.
fn specialize_real_literal(id: usize, uses: &[usize], steps: &mut [Step], slots: &mut [Kind]) {
    if let Some(step) = id.checked_sub(1).and_then(|i| steps.get_mut(i))
        && let ScalarOp::Constant(Scalar::Int(value), _) = &step.op
        && let Ok(value) = value.word_or_error()
        && uses[id] == 1
        && (value as f64) as i128 == i128::from(value)
    {
        step.op = ScalarOp::Constant(Scalar::Real(value as f64), None);
        slots[id] = Kind::Real;
    }
}

/// The literal on the right of a comparison takes its type from the left, so
/// `sizes = [1, 2]` and `names = []` work when the left side is a `Seq`.
fn compared_literal(steps: &[Step], comparison: &Step) -> Option<(usize, usize)> {
    let ScalarOp::Binary(op, literal) = comparison.op else {
        return None;
    };
    let is_literal = matches!(
        steps.get(literal.checked_sub(1)?)?.op,
        ScalarOp::Collection(_)
            | ScalarOp::Product(..)
            | ScalarOp::Sum(Sum::Some | Sum::Ok | Sum::Err)
    );
    (op.is_comparison() && is_literal && comparison.src > 0 && comparison.src < literal)
        .then_some((comparison.src, literal))
}

fn collection_contexts(
    steps: &[Step],
    range: Range<usize>,
    hints: &mut [Option<Kind>],
    names: &TypeNames,
) {
    for i in range.rev() {
        let step = &steps[i];
        let hint = hints[i + 1].clone();
        let mut set = |id: usize, hint: Option<Kind>| {
            if hints[id].is_none() {
                hints[id] = hint;
            }
        };
        match &step.op {
            ScalarOp::Ascribe(ty, _) => set(step.src, Kind::parse_at(ty, names)),
            ScalarOp::Construct(ctor, args) if !ctor.parameters.is_empty() => {
                if let Some(kind @ Kind::Applied(id, _)) = &hint
                    && *id == ctor.nominal
                    && let Ok(payload) = ctor.payload_kinds(kind, names)
                {
                    for (&id, kind) in args.iter().zip(payload) {
                        set(id, Some(kind));
                    }
                }
            }
            ScalarOp::Repeat(repeat) => {
                if let Some(id) = repeat.seed {
                    let hint = match repeat.kind {
                        kind if kind.collects() => hint.as_ref().and_then(Kind::element),
                        Repetition::LoopFuel => match hint {
                            Some(Kind::Result(stop, state)) => {
                                if stop != state {
                                    let step = Kind::Transition(state.clone(), stop);
                                    set(repeat.body.result, Some(step));
                                }
                                Some(state.as_ref().clone())
                            }
                            _ => None,
                        },
                        _ => hint,
                    };
                    set(id, hint);
                }
            }
            ScalarOp::LoopInput { item: false } => set(step.src, hint),
            ScalarOp::LoopInput { item: true } => {
                if step.src > 0
                    && matches!(&steps[step.src - 1].op, ScalarOp::Collection(items) if items.is_empty())
                {
                    set(step.src, hint.map(Kind::seq));
                }
            }
            ScalarOp::Transition { stop: stops } => {
                if let Some(Kind::Transition(state, stop)) = hint {
                    let value = if *stops { stop } else { state };
                    set(step.src, Some(value.as_ref().clone()));
                }
            }
            ScalarOp::Product(layout, _) => {
                fn propagate(
                    layout: &Layout<usize>,
                    kind: &Kind,
                    set: &mut impl FnMut(usize, Option<Kind>),
                ) {
                    match (layout, kind) {
                        (Layout::Leaf(id), kind) => set(*id, Some(kind.clone())),
                        (Layout::Tuple(items), Kind::Tuple(kinds)) => {
                            for (item, kind) in items.iter().zip(kinds.iter()) {
                                propagate(item, kind, set);
                            }
                        }
                        (Layout::Record(fields), Kind::Record(kinds)) => {
                            for ((label, item), (key, kind)) in fields.iter().zip(kinds.iter()) {
                                if label == key {
                                    propagate(item, kind, set);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(hint) = hint {
                    propagate(layout, &hint, &mut set);
                }
            }
            ScalarOp::Collection(elements) if hint == Some(Kind::Bytes) => {
                for &id in elements {
                    set(id, Some(Kind::U8));
                }
            }
            ScalarOp::Collection(elements) => {
                if let Some(el) = hint.as_ref().and_then(Kind::element)
                    && el != Kind::Bottom
                {
                    for &id in elements {
                        set(id, Some(el.clone()));
                    }
                }
            }
            ScalarOp::Select { arms, .. } => {
                set(arms[0].result, hint.clone());
                set(arms[1].result, hint);
            }
            ScalarOp::Sum(Sum::Some) => {
                if let Some(Kind::Option(el)) = hint {
                    set(step.src, Some(el.as_ref().clone()));
                }
            }
            ScalarOp::Sum(op @ (Sum::Ok | Sum::Err)) => {
                if let Some(Kind::Result(ok, err)) = hint {
                    let payload = if matches!(op, Sum::Ok) { ok } else { err };
                    set(step.src, Some(payload.as_ref().clone()));
                }
            }
            ScalarOp::RecordUpdate(updates) => {
                for (label, id) in updates {
                    let field = hint.as_ref().and_then(|kind| kind.field(label));
                    set(*id, field.map(|(_, kind)| kind.clone()));
                }
            }
            ScalarOp::Boundary(block) => set(block.result, hint),
            ScalarOp::Task(TaskOp::Scope, Some(block)) => set(block.result, hint),
            ScalarOp::Task(TaskOp::Spawn, _) => set(step.src, Some(Kind::seq(Kind::String))),
            ScalarOp::TaskPair(pair) => {
                if !pair.op.serves() {
                    set(pair.blocks[0].result, hint);
                }
                set(pair.blocks[1].result, Some(Kind::Unit));
            }
            ScalarOp::TaskGroup(group) => {
                set(group.rights, Some(Kind::seq(Kind::String)));
                let hint = if group.op.timed() {
                    match hint {
                        Some(Kind::Option(value)) => Some(value.as_ref().clone()),
                        _ => None,
                    }
                } else {
                    hint
                };
                match hint {
                    Some(Kind::Seq(value)) if group.op.maps() => {
                        set(group.bodies[0].result, Some(value.as_ref().clone()));
                    }
                    Some(Kind::Tuple(values)) if !group.op.maps() => {
                        for (body, value) in group.bodies.iter().zip(values.iter()) {
                            set(body.result, Some(value.clone()));
                        }
                    }
                    _ => {}
                }
            }
            ScalarOp::WithFile { body, .. } => set(body.result, hint),
            ScalarOp::MapErr { mapper, .. } => {
                if let Some(Kind::Result(_, error)) = hint {
                    set(mapper.result, Some(error.as_ref().clone()));
                }
            }
            ScalarOp::Map { body, .. } => {
                if let Some(Kind::Seq(element) | Kind::Dense(element, _)) = hint {
                    set(body.result, Some(element.as_ref().clone()));
                }
            }
            // The items may be Int, I64 or U8.
            ScalarOp::ParSum => {
                let empty = |step: &Step| matches!(&step.op, ScalarOp::Collection(items) if items.is_empty());
                let source = step.src.checked_sub(1).map(|source| &steps[source]);
                let item = if source.is_some_and(empty) { Kind::INT } else { Kind::Bottom };
                set(step.src, Some(Kind::seq(item)));
            }
            ScalarOp::TryFold { seed, body, .. } => {
                if let Some(Kind::Result(ok, error)) = hint {
                    set(*seed, Some(ok.as_ref().clone()));
                    set(body.result, Some(Kind::Result(ok, error)));
                }
            }
            ScalarOp::Match(branch) => {
                for body in branch.blocks.iter().skip(1).step_by(2) {
                    set(body.result, hint.clone());
                }
            }
            ScalarOp::Text(TextOp::FromRunes, _) => set(step.src, Some(Kind::seq(Kind::Rune))),
            ScalarOp::Text(TextOp::ConcatSeq, _) => match hint {
                Some(Kind::Bytes) => {}
                Some(hint @ Kind::Seq(_)) => set(step.src, Some(Kind::seq(hint))),
                _ => set(step.src, Some(Kind::seq(Kind::seq(Kind::Bottom)))),
            },
            ScalarOp::Text(TextOp::Table(op), _) => set(step.src, op.input_hint(hint.as_ref())),
            ScalarOp::Text(TextOp::Stack, _) if matches!(hint, Some(Kind::Dense(..))) => {
                set(
                    step.src,
                    hint.as_ref().and_then(Kind::element).map(Kind::seq),
                );
            }
            ScalarOp::Text(TextOp::Filter, [Some(mask), _]) => {
                let value = match hint {
                    Some(Kind::Dense(el, _)) => Some(Kind::Dense(el, [None].into())),
                    Some(Kind::Seq(_)) => hint,
                    _ => None,
                };
                set(step.src, value);
                set(*mask, Some(Kind::Dense(Kind::Bool.into(), [None].into())));
            }
            ScalarOp::Text(TextOp::Slice, _) if matches!(hint, Some(Kind::Seq(_))) => {
                set(step.src, hint);
            }
            _ => {}
        }
    }
}

/// The text of an f-string. If it begins with a long text, as in a loop that
/// adds to one, that text grows in its storage.
fn interpolated(parts: &[Interpolation], values: &[Scalar]) -> Scalar {
    let write = |text: &mut String, parts: &[Interpolation]| {
        for part in parts {
            match part {
                Interpolation::Text(literal) => text.push_str(literal),
                Interpolation::Value(id) => value_ops::interpolate(text, &values[*id]),
            }
        }
    };
    let mut text = String::new();
    if let [Interpolation::Value(first), rest @ ..] = parts
        && let Scalar::String(first) = &values[*first]
        && first.is_long()
    {
        write(&mut text, rest);
        return Scalar::String(first.followed_by(&text));
    }
    write(&mut text, parts);
    Scalar::String(text.into())
}

impl Plan {
    pub(crate) fn primitive_plan(&self) -> serde_json::Value {
        crate::catalogue::slot_catalogue(
            self.steps
                .iter()
                .enumerate()
                .map(|(i, step)| (step.line, self.primitive(i))),
        )
    }

    /// Where the signature of the entry is.
    pub(crate) fn entry_span(&self) -> Option<SourceSpan> {
        self.signature.clone()
    }

    pub(crate) fn first_intrinsic(&self) -> &'static str {
        self.steps
            .iter()
            .find_map(|step| match step.op {
                ScalarOp::Host(op, _) => Some(op.name()),
                ScalarOp::Task(op, _) => Some(op.name()),
                ScalarOp::TaskGroup(ref group) => Some(group.op.name()),
                ScalarOp::TaskPair(_) => Some(step.op.name()),
                ScalarOp::Channel(op, _) => Some(op.name()),
                ScalarOp::Origin(origins::Op::Scope { intrinsic, .. }) => Some(intrinsic.name()),
                ScalarOp::WithFile { .. } | ScalarOp::ReadUpTo { .. } => Some(step.op.name()),
                ScalarOp::Stream(StreamOp::File { .. }) => Some(step.op.name()),
                _ => None,
            })
            .unwrap_or("a reachable standard-library operation")
    }

    pub(super) fn primitive(&self, index: usize) -> Option<&'static crate::catalogue::Primitive> {
        let op = &self.steps[index].op;
        match op {
            ScalarOp::Constant(..)
            | ScalarOp::Collection(_)
            | ScalarOp::Product(..)
            | ScalarOp::Argument(_) => None,
            ScalarOp::Map { .. } => crate::catalogue::find("map")
                .find(|primitive| primitive.targets.contains(&"interpreter")),
            ScalarOp::Host(op, _) => crate::catalogue::find(op.catalogue_name()).next(),
            ScalarOp::Origin(op) => op.primitive(),
            _ => crate::catalogue::find(op.name()).next(),
        }
    }

    pub(crate) fn parse_with_hosts(
        source: &str,
        hosts: Option<&BTreeMap<String, HostOp>>,
        budget: FoldBudget,
        linked: &LinkedTypes,
    ) -> Result<(Graph, Self), Refused> {
        Self::parse_mode(source, hosts, budget, linked, parser::EntryBody::Program)
    }

    pub(crate) fn parse_integration(
        source: &str,
        hosts: &BTreeMap<String, HostOp>,
        linked: &LinkedTypes,
        entry: parser::EntryBody,
    ) -> Result<Self, String> {
        // Folding a benchmark's inputs would do the measured work in advance.
        let budget = if entry == parser::EntryBody::Bench || linked.bodies.is_some() {
            FoldBudget {
                specializations: 0,
                ..Default::default()
            }
        } else {
            FoldBudget::default()
        };
        Self::parse_mode(source, Some(hosts), budget, linked, entry)
            .map(|(_, plan)| plan)
            .map_err(|refused| refused.message)
    }

    fn parse_once(
        source: &str,
        hosts: Option<&BTreeMap<String, HostOp>>,
        budget: FoldBudget,
        linked: &LinkedTypes,
        entry_body: parser::EntryBody,
        called: &parser::Called,
        function: Option<&(String, called::Version)>,
    ) -> Result<(Graph, Self, called::FirstCalls), Refused> {
        let parse = |probed: &BTreeSet<usize>| {
            let parse = |problem: Option<&_>| {
                let program = (source, hosts, linked);
                let mode = (probed, problem);
                Self::parse_typed(program, budget, entry_body, called, function, mode)
            };
            let refused = match parse(None) {
                Err(refused) if refused.call.is_empty() && !linked.local_types.is_empty() => {
                    refused
                }
                parsed => return parsed,
            };
            // A stated type can make a part of its value fail, as in
            // `xs : Seq Int ← [1.5]`. Without its help the value has a type.
            let problem = std::cell::Cell::new(None);
            let _ = parse(Some(&problem));
            Err(problem.take().map_or(refused, Refused::from))
        };
        let mut probed = BTreeSet::new();
        let (program, mut uncalled) = parse(&probed)?;
        // A probed body can have typed lambdas of its own.
        while !uncalled.is_subset(&probed) {
            probed.append(&mut uncalled);
            match parse(&probed) {
                Ok((_, more)) => uncalled = more,
                // The program itself is small enough.
                Err(refused) if !refused.call.is_empty() || parser::too_deep(&refused.message) => {
                    break;
                }
                Err(refused) => return Err(refused),
            }
        }
        Ok(program.expect("only a probe has no program"))
    }

    /// Also returns the typed lambdas that nothing calls. With some of them
    /// `probed`, there is no program: only its types are checked. With
    /// `problem`, the types stated in bodies do not help. If one of them is
    /// wrong, `problem` says so.
    #[allow(clippy::type_complete)]
    fn parse_typed(
        (source, hosts, linked): (&str, Option<&BTreeMap<String, HostOp>>, &LinkedTypes),
        budget: FoldBudget,
        entry_body: parser::EntryBody,
        called: &parser::Called,
        function: Option<&(String, called::Version)>,
        (probed, problem): (&BTreeSet<usize>, Option<&std::cell::Cell<Option<String>>>),
    ) -> Result<(Option<(Graph, Self, called::FirstCalls)>, BTreeSet<usize>), Refused> {
        let parse = |ty: &str| Kind::parse_at(ty, &linked.names);
        let (line, name, sig) = types::signature(source).ok_or("missing scalar signature")?;
        let declared = function.map(|(name, version)| {
            let signature = linked.helpers[name].signature();
            match version {
                called::Version::Declared => signature,
                called::Version::Sized => sized::with_i64(&signature),
            }
        });
        let sig = declared.as_deref().unwrap_or(sig);
        let (args, ret) = sig
            .split_once('→')
            .ok_or("expected scalar inputs → output")?;
        let named = products::split(args, '×').any(|arg| symbolic::without_names(arg).is_some());
        let extent_signature = if named || symbolic::heterogeneous_inputs(args) {
            symbolic::Entry::parse(args, ret, line, &linked.names)?
        } else {
            None
        };
        let inputs = if let Some(signature) = &extent_signature {
            signature.input_kinds(None)?
        } else if args.trim() == "()" {
            vec![]
        } else {
            products::split(args, '×')
                .map(|arg| {
                    let kind = parse(arg)
                        .ok_or_else(|| format!("expected scalar input type, got {arg}"))?;
                    Ok(kind)
                })
                .collect::<Result<Vec<_>, String>>()?
        };
        for kind in &inputs {
            kind.check_table_keys()?;
            if kind.has_stream() {
                return Err("entry arguments cannot supply a Stream".into());
            }
        }
        let body = source.split_inclusive('\n').skip(line).collect::<String>();
        let scanned = source::scan(&body);
        let entry = scanned
            .tokens
            .chunk_by(|a, b| a.line == b.line)
            .rfind(|row| {
                row[0].column == 0
                    && row[0].kind == source::Kind::Name
                    && row.iter().any(|token| &body[token.span.clone()] == "←")
            })
            .map(|row| &body[row[0].span.clone()]);
        if entry != Some(name) {
            return Err(format!(
                "line {line}: signature must name the entry function"
            )
            .into());
        }
        let parser::ScalarLowering {
            mut graph,
            ops,
            bindings,
            dropped,
            durable_names,
            destructured,
            calls,
            helper_starts,
            closures,
            regions,
            measured,
            vector_uses,
            first_calls,
            stated,
            uncalled,
            given: stand_ins,
        } = parser::lower_scalars(
            &format!("{}{body}", "\n".repeat(line)),
            inputs.len(),
            ret.trim(),
            hosts,
            linked,
            entry_body,
            called,
            function.map(|(name, _)| name.as_str()),
            probed,
        )?;
        graph.set_source_spans(source);
        let local_types = local_types::LocalTypes::new(stated, &linked.names, problem.is_some())?;
        let mut named = vec![0; graph.nodes.len() + 1];
        for (_, _, id) in &graph.names {
            named[*id] += 1;
        }
        local_types.first_names(&graph.names, &mut named);
        let mut uses = vec![0; graph.nodes.len() + 1];
        let mut consumed = vec![false; uses.len()];
        for (_, id) in &graph.outputs {
            consumed[*id] = true;
        }
        for id in graph
            .names
            .iter()
            .map(|(_, _, id)| id)
            .chain(graph.outputs.iter().map(|(_, id)| id))
        {
            uses[*id] += 1;
        }
        let mut steps = Vec::with_capacity(graph.nodes.len());
        let mut ops: Vec<_> = ops.into_iter().map(Some).collect();
        for node in &graph.nodes {
            let op = match node.op {
                Op::Stage(Stage::Array(i)) => ops[i].take().expect("one node for each operation"),
                Op::Binary(op, b) => ScalarOp::Binary(
                    match op {
                        crate::Binary::Add => Binary::Add,
                        crate::Binary::Sub => Binary::Sub,
                        crate::Binary::Mul => Binary::Mul,
                        crate::Binary::Div => Binary::Div,
                    },
                    b,
                ),
                Op::Sum => ScalarOp::Text(TextOp::Reduce(Binary::Add), [None; 2]),
                Op::Reverse => ScalarOp::Text(TextOp::Reverse, [None; 2]),
                Op::Product => ScalarOp::Text(TextOp::Reduce(Binary::Mul), [None; 2]),
                ref op if let Some(hint) = crate::modules::std_alternative(op.operation()) => {
                    return Err(format!("line {}: {hint}", node.line).into());
                }
                _ => {
                    return Err(format!(
                        "line {}: unsupported scalar operation {}",
                        node.line,
                        node.pipeline()
                    )
                    .into());
                }
            };
            let src = node.source;
            if !matches!(op, ScalarOp::LoopInput { .. }) {
                uses[src] += 1;
            }
            if !matches!(
                op,
                ScalarOp::Argument(_)
                    | ScalarOp::Constant(..)
                    | ScalarOp::Collection(_)
                    | ScalarOp::Product(..)
                    | ScalarOp::Construct(..)
                    | ScalarOp::ArrayCall(..)
                    | ScalarOp::ArrayStep(..)
                    | ScalarOp::Recurse(..)
                    | ScalarOp::Sum(Sum::None)
            ) {
                consumed[src] = true;
            }
            for rhs in op.operands() {
                uses[rhs] += 1;
                consumed[rhs] = true;
            }
            steps.push(Step {
                src,
                op,
                line: node.line,
                origin: node
                    .operation_span
                    .clone()
                    .or_else(|| graph.span(node.line)),
                call: node.call_span.clone(),
                call_lines: node.call_lines.clone(),
                helper_depth: node.helper_depth,
            });
        }
        let ret = ret.trim();
        let layout = graph.result_layout();
        let expected = if let Some(signature) = &extent_signature {
            signature
                .result_kinds(None)?
                .try_map(&mut |kind| Ok::<_, String>(Some(kind.clone())))?
        } else {
            products::parse_type_with_unit(ret, true)?
                .try_map(&mut |ty| Ok::<_, String>(parse(ty)))?
        };
        let mut hints = vec![None; steps.len() + 1];
        layout.matches_subtrees(&expected, &mut |id, ty| {
            hints[*id] = Kind::from_layout(ty, Option::clone);
            true
        });
        let given = hints.clone();
        collection_contexts(&steps, 0..steps.len(), &mut hints, &linked.names);
        local_types.complete(&steps, &mut hints, given, &linked.names);
        local_types.literals(&steps, &named, &mut uses);
        // Literals whose type follows from an earlier slot, or a field of it.
        let mut following = BTreeMap::<usize, Vec<(usize, Option<String>)>>::new();
        for step in &steps {
            if let Some((left, literal)) = compared_literal(&steps, step) {
                following.entry(left).or_default().push((literal, None));
            }
            if let ScalarOp::RecordUpdate(updates) = &step.op {
                for (label, id) in updates.iter().filter(|(_, id)| *id > step.src) {
                    let literal = (*id, Some(label.to_string()));
                    following.entry(step.src).or_default().push(literal);
                }
            }
        }
        let symbolic_results = steps
            .iter()
            .filter_map(|step| match &step.op {
                ScalarOp::Ascribe(ty, Some(boundary))
                    if step.src > 0
                        && matches!(steps[step.src - 1].op, ScalarOp::Construct(..)) =>
                {
                    Some((step.src, (ty.clone(), boundary.clone())))
                }
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        let mut slots = vec![inputs.first().cloned().unwrap_or(Kind::Unit)];
        let mut propagations = vec![];
        let mut symbolic_calls = symbolic::Calls::default();
        let readers = context::readers(&steps, &graph.outputs);
        let mut loops = context::Loops::new(&steps);
        let mut sized = (called.mentions_sized || Self::mentions_u8(source, linked))
            .then(sized::Sized::default);
        let mut again = None;
        let mut i = 0;
        while i < steps.len() {
            if let Some(start) = again.take().map_or_else(
                || loops.widen_state(i, &readers, &steps, &mut slots),
                |start| Ok(Some(start)),
            )? {
                slots.truncate(start + 1);
                propagations.truncate(propagations.partition_point(|(step, _)| *step < start));
                for (literal, _) in following.range(start..).flat_map(|(_, literals)| literals) {
                    hints[*literal] = None;
                }
                // Forget what the first check of the body inferred.
                symbolic_calls = symbolic::Calls::default();
                for (at, step) in steps[..start].iter().enumerate() {
                    if let ScalarOp::Ascribe(_, Some(boundary)) = &step.op {
                        // A refused boundary was already reported.
                        let actual = sized::seen(&slots[step.src], &slots[at + 1]);
                        let _ = symbolic_calls.check(boundary, &actual, Some(symbolic::ANY));
                    }
                }
                i = start;
                continue;
            }
            loops.report(i, &slots)?;
            macro_rules! program {
                () => {
                    sized::Program {
                        steps: &steps,
                        readers: &readers,
                        hints: &hints,
                        names: &linked.names,
                        calls: &symbolic_calls,
                    }
                };
            }
            let bounded = sized.as_ref().and_then(|_| program!().known(steps[i].src, &slots));
            let viewed = match &mut sized {
                Some(sized) => sized.prepare(i, program!(), &mut slots),
                None => vec![],
            };
            let typed = (|| {
                if let Some(kind) = stand_ins.get(&i).and_then(|ty| parse(ty)) {
                    return Ok(kind);
                }
                for (literal, field) in following.get(&i).into_iter().flatten() {
                    let kind = match field {
                        Some(label) => slots[i].field(label).map(|(_, kind)| kind),
                        None => Some(&slots[i]),
                    };
                    if let Some(kind) = kind.filter(|kind| kind.mentions_sequence())
                        && hints[*literal].is_none()
                    {
                        hints[*literal] = Some(kind.clone());
                        collection_contexts(&steps, i..*literal, &mut hints, &linked.names);
                    }
                }
                let (previous, current) = steps.split_at_mut(i);
                let Step {
                    src,
                    ref mut op,
                    line,
                    ref call_lines,
                    ..
                } = current[0];
                for site in vector_uses.iter().filter(|site| site.node == i) {
                    let value = match &slots[site.slot] {
                        Kind::Secret(value) => value.as_ref(),
                        value => value,
                    };
                    if value.linear_element().is_none() {
                        let error = crate::composite::needs_vector(value);
                        let note = parser::call_note(&site.calls, site.line);
                        return Err(format!("line {}: {error}{note}", site.line));
                    }
                }
                if let Some(keys) = destructured.get(&i) {
                    slots[src]
                        .check_parts(keys)
                        .map_err(|e| format!("line {line}: {e}"))?;
                }
                if let ScalarOp::Task(task @ (TaskOp::Spawn | TaskOp::Scope), Some(body)) = op {
                    if matches!(task, TaskOp::Spawn) {
                        let callback = &previous[body.steps.clone()];
                        if streams::captures_stream(body, callback, &slots) {
                            return Err(format!("line {line}: spawn cannot capture a Stream"));
                        }
                        if streams::captures(body, callback)
                            .any(|id| slots[id].has_net_handle(linked))
                        {
                            return Err(format!("line {line}: spawn cannot capture a NetHandle"));
                        }
                        if streams::captures(body, callback)
                            .any(|id| slots[id].contains_brand(None))
                            || slots[src].contains_brand(None)
                        {
                            return Err(format!(
                                "line {line}: spawn cannot receive a scoped origin"
                            ));
                        }
                    }
                    if slots[body.result].has_net_handle(linked) {
                        return Err(format!(
                            "line {line}: a NetHandle cannot leave its owning task scope"
                        ));
                    }
                }
                if let ScalarOp::TaskPair(pair) = op {
                    pair.check_intake(previous, &slots).map_err(|message| {
                        let calls = parser::call_note(call_lines, line);
                        format!("line {line}: {message}{calls}")
                    })?;
                }
                if let ScalarOp::TaskGroup(group) = op {
                    group
                        .check_children(src, previous, &slots, linked)
                        .map_err(|message| format!("line {line}: {message}"))?;
                }
                if let ScalarOp::Channel(ChannelOp::Channel | ChannelOp::Send, Some(item)) = op
                    && slots[*item].has_net_handle(linked)
                {
                    return Err(format!("line {line}: a channel cannot carry a NetHandle"));
                }
                if let ScalarOp::Channel(ChannelOp::Channel | ChannelOp::Send, Some(item)) = op
                    && slots[*item].contains_brand(None)
                {
                    return Err(format!(
                        "line {line}: a channel cannot carry a scoped origin"
                    ));
                }
                if let ScalarOp::Origin(origins::Op::Scope { body, .. }) = op
                    && previous[body.steps.clone()].iter().any(|step| {
                        matches!(
                            step.op,
                            ScalarOp::Task(..) | ScalarOp::TaskGroup(_) | ScalarOp::Channel(..)
                        )
                    })
                {
                    return Err(format!(
                        "line {line}: origin scope callbacks cannot schedule tasks"
                    ));
                }
                // The body contains the specialized invocation and all its
                // possible branches, but excludes already evaluated captures.
                if let ScalarOp::Map {
                    body,
                    parallel: true,
                    ..
                } = op
                {
                    let callback = &previous[body.steps.clone()];
                    if streams::captures_stream(body, callback, &slots) {
                        return Err(format!(
                            "line {line}: parMap callback cannot capture a Stream"
                        ));
                    }
                    if streams::captures(body, callback).any(|id| slots[id].has_net_handle(linked))
                    {
                        return Err(format!(
                            "line {line}: parMap callback cannot capture a NetHandle"
                        ));
                    }
                    if slots[src].has_net_handle(linked) {
                        return Err(format!(
                            "line {line}: parMap cannot send a NetHandle to a worker"
                        ));
                    }
                    if callback
                        .iter()
                        .any(|step| matches!(step.op, ScalarOp::Stream(_)))
                    {
                        return Err(format!(
                            "line {line}: parMap callback cannot operate on a Stream"
                        ));
                    }
                    if let Some(effect) = callback.iter().find_map(|step| step.op.effect()) {
                        return Err(format!(
                            "line {line}: parMap callback must be pure; it can perform {effect}"
                        ));
                    }
                }
                if let ScalarOp::Ascribe(ty, _) = op {
                    match parse(ty) {
                        Some(Kind::F32) => specialize_f32(src, &uses, previous, &mut slots)?,
                        Some(Kind::Real) => {
                            specialize_real_literal(src, &uses, previous, &mut slots)
                        }
                        _ => {}
                    }
                }
                if matches!(
                    op,
                    ScalarOp::LoopInput { item: false } | ScalarOp::Transition { .. }
                ) {
                    match &hints[src] {
                        Some(Kind::F32) => specialize_f32(src, &uses, previous, &mut slots)?,
                        Some(Kind::Real) => {
                            specialize_real_literal(src, &uses, previous, &mut slots)
                        }
                        _ => {}
                    }
                }
                if let ScalarOp::Match(branch) = op {
                    slots[src]
                        .require_public("match")
                        .map_err(|e| format!("line {line}: {e}"))?;
                    let space = patterns::Space {
                        types: linked,
                        owner: branch.owner.as_deref(),
                        delta: None,
                    };
                    if !branch.generated {
                        space.check(&slots[src], &branch.arms, line)?;
                    }
                    for body in branch.blocks.iter().skip(1).step_by(2) {
                        match hints[i + 1] {
                            Some(Kind::F32) => {
                                specialize_f32(body.result, &uses, previous, &mut slots)?
                            }
                            Some(Kind::Real) => {
                                specialize_real_literal(body.result, &uses, previous, &mut slots)
                            }
                            _ => {}
                        }
                    }
                }
                // `floatItems` divides by one, which only converts whole numbers.
                if let ScalarOp::Binary(Binary::Div, rhs) = *op
                    && let Some(ScalarOp::Constant(one, _)) =
                        rhs.checked_sub(1).map(|at| &previous[at].op)
                    && *one == Scalar::int(1)
                    && matches!(slots[src].cell(), Kind::Real | Kind::F32)
                {
                    *op = ScalarOp::Ascribe(slots[src].to_string(), None);
                }
                let pair = match op {
                    ScalarOp::Binary(op, rhs)
                        if !matches!(op, Binary::Quotient | Binary::QuotientResult) =>
                    {
                        Some((src, *rhs))
                    }
                    ScalarOp::Select { arms, .. } => Some((arms[0].result, arms[1].result)),
                    _ => None,
                };
                if let Some((a, b)) = pair {
                    if slots[a] == Kind::F32 {
                        specialize_f32(b, &uses, previous, &mut slots)?;
                    } else if slots[b] == Kind::F32 {
                        specialize_f32(a, &uses, previous, &mut slots)?;
                    } else if matches!(op, ScalarOp::Binary(op, _) if op.is_comparison()) {
                        if slots[a] == Kind::Real {
                            specialize_real_literal(b, &uses, previous, &mut slots);
                        } else if slots[b] == Kind::Real {
                            specialize_real_literal(a, &uses, previous, &mut slots);
                        }
                    }
                }
                if let ScalarOp::Collection(elements) = op {
                    for &id in elements.iter() {
                        if hints[id] == Some(Kind::F32) {
                            specialize_f32(id, &uses, previous, &mut slots)?;
                        }
                        if hints[id] == Some(Kind::Real) {
                            specialize_real_literal(id, &uses, previous, &mut slots);
                        }
                    }
                }
                if matches!(op, ScalarOp::Sum(Sum::Some | Sum::Ok | Sum::Err)) {
                    match &hints[src] {
                        Some(Kind::F32) => specialize_f32(src, &uses, previous, &mut slots)?,
                        Some(Kind::Real) => {
                            specialize_real_literal(src, &uses, previous, &mut slots)
                        }
                        _ => {}
                    }
                }
                let contextual =
                    |e| format!("line {line}: {e}{}", parser::call_note(call_lines, line));
                streams::check_operands(op, src, previous, &slots).map_err(contextual)?;
                context::match_siblings(op, src, &readers, previous, &mut slots);
                let mut counted = None;
                if let ScalarOp::Binary(arithmetic, rhs) = *op {
                    let [a, b] = arithmetic_kinds(arithmetic, [src, rhs], previous, &slots);
                    let items =
                        collections::elementwise_kind(arithmetic, &a, &b).map_err(contextual)?;
                    if items.is_some() {
                        *op = ScalarOp::Elementwise(arithmetic, rhs);
                    }
                    if a != slots[src] || b != slots[rhs] {
                        counted = Some(items.map_or_else(|| arithmetic.kind(&a, &b), Ok));
                    }
                }
                // Beside a number, `sqrt` is an operation of scalars.
                if matches!(op, ScalarOp::Unary(Unary::Sqrt)) && matches!(slots[src], Kind::Dense(..))
                {
                    *op = ScalarOp::ArrayStep(super::arrays::ArrayOp::Unary("sqrt"), vec![src]);
                }
                let mut kind = match op {
                    _ if counted.is_some() => counted.expect("checked above"),
                    ScalarOp::Ascribe(_, Some(boundary)) => {
                        symbolic_calls.check(boundary, &slots[src], bounded)
                    }
                    ScalarOp::Construct(ctor, args) if !ctor.parameters.is_empty() => {
                        let context = symbolic_results.get(&(i + 1)).and_then(|(ty, boundary)| {
                            symbolic_calls.result_context(boundary, ty, &linked.names)
                        });
                        ctor.specialize(
                            args.iter().map(|&id| slots[id].clone()),
                            context.as_ref().or(hints[i + 1].as_ref()),
                            &linked.names,
                        )
                    }
                    _ => match context::byte_literal(op, i, &uses, previous, hints[i + 1].as_ref()) {
                        Some(kind) => Ok(kind),
                        None => op.kind(src, &slots, &inputs, hints[i + 1].as_ref(), &linked.names),
                    },
                }
                .map_err(contextual)?;
                if !matches!(kind, Kind::Stream(..)) && kind.has_stream()
                    || matches!(&kind, Kind::Stream(item, error) if item.has_stream() || error.has_stream())
                {
                    return Err(contextual(
                        "a Stream cannot be stored inside another value".into(),
                    ));
                }
                match op {
                    ScalarOp::Sum(Sum::Propagate) => {
                        let Kind::Result(_, error) = &slots[src] else {
                            unreachable!("checked propagation operand")
                        };
                        propagations.push((i, error.as_ref().clone()));
                    }
                    ScalarOp::Boundary(block) => {
                        let start =
                            propagations.partition_point(|(step, _)| *step < block.steps.start);
                        // In a loop, the error of a value can wait. Then its `?`
                        // has no type yet, and the error is told at the end.
                        if propagations.len() == start {
                            return Err(format!("line {}: ? does not accept Never", steps[i].line));
                        }
                        kind = sums::boundary_kind(
                            &kind,
                            &propagations[start..],
                            hints[i + 1].as_ref(),
                            |i| previous[i].line,
                        )?;
                        propagations.truncate(start);
                    }
                    _ => {}
                }
                Ok::<_, String>(kind)
            })();
            for (id, kind) in viewed {
                slots[id] = kind;
            }
            let kind = match typed {
                Ok(kind) => match &sized {
                    Some(sized) => sized.state(i, kind),
                    None => kind,
                },
                Err(mut error) => {
                    if let Some(sized) = &mut sized {
                        error = sized::explain(error, i, program!(), &slots, &|id| slot_text(&graph, &steps, &linked.helpers, id), |slots| {
                            steps[i].op.kind(steps[i].src, slots, &inputs, hints[i + 1].as_ref(), &linked.names).is_ok()
                        });
                        again = sized.retype(i, program!(), &slots, &mut error);
                        if let Some(start) = again {
                            loops.restart(start);
                            continue;
                        }
                    }
                    again = loops.loosen_state(i, &readers, &steps, &mut slots, &mut error);
                    if again.is_some() {
                        continue;
                    }
                    match loops.defer(i, &steps[i].op, &slots, error) {
                        Ok(kind) => kind,
                        // A wrong type inside the body can be the cause.
                        Err(error) => {
                            let wrong = local_types.mismatch(&steps, &slots);
                            if let (Some(problem), Some(wrong)) = (problem, &wrong) {
                                problem.set(Some(wrong.clone()));
                            }
                            return Err(wrong.unwrap_or(error).into());
                        }
                    }
                }
            };
            // An item of Bytes needs no name.
            if sized.is_none() && *kind.cell() == Kind::U8 {
                sized = Some(sized::Sized::default());
            }
            slots.push(kind);
            local_types.settle(i + 1, &named, &uses, &mut steps, &mut slots)?;
            if sized.is_some() {
                local_types.settle_sized(i + 1, &named, program!(), &mut slots);
            }
            i += 1;
            if i == steps.len()
                && let Some(sized) = &mut sized
            {
                again = sized.retype_results(graph.outputs.iter().map(|(_, id)| *id), program!(), &slots);
                if let Some(start) = again {
                    loops.restart(start);
                    i -= 1;
                }
            }
        }
        if let Some(wrong) = local_types.mismatch(&steps, &slots) {
            if let Some(problem) = problem {
                problem.set(Some(wrong.clone()));
            }
            return Err(wrong.into());
        }
        if !probed.is_empty() {
            return Ok((None, uncalled));
        }
        if !propagations.is_empty() {
            let returned = Kind::from_layout(&expected, Option::clone)
                .ok_or_else(|| format!("line {line}: expected scalar output type, got {ret}"))?;
            sums::boundary_kind(&returned, &propagations, Some(&returned), |i| steps[i].line)?;
        }
        // Where the entry declares a Vec, read a Seq as one. `known_lengths`
        // checks that its length is the declared one.
        let mut measured_reads = Vec::new();
        let mut reads = Vec::new();
        layout.matches_subtrees(&expected, &mut |&id, ty| {
            let declared = Kind::from_layout(ty, Option::clone);
            let read = declared.filter(|kind| id > 0 && kind.needs_length(&slots[id]));
            reads.push((id, read));
            true
        });
        if reads.iter().any(|(_, declared)| declared.is_some()) {
            let names = (extent_signature.as_ref())
                .map_or_else(Vec::new, |signature| signature.result_names(&layout));
            let mut moved = BTreeMap::new();
            for (at, (id, declared)) in reads.into_iter().enumerate() {
                let Some(declared) = declared else {
                    continue;
                };
                let name = names.get(at).and_then(|names| names.first());
                let (step, node) = (&steps[id - 1], &graph.nodes[id - 1]);
                let node = crate::Node {
                    computation: node.computation.clone(),
                    line: node.line,
                    operation_span: node.operation_span.clone(),
                    call_span: node.call_span.clone(),
                    call_lines: node.call_lines.clone(),
                    helper_depth: node.helper_depth,
                };
                let read = Step {
                    src: id,
                    op: ScalarOp::Text(TextOp::Stack, [None; 2]),
                    line: step.line,
                    origin: step.origin.clone(),
                    call: step.call.clone(),
                    call_lines: step.call_lines.clone(),
                    helper_depth: step.helper_depth,
                };
                graph.nodes.push(node);
                steps.push(read);
                slots.push(declared);
                hints.push(None);
                consumed.push(true);
                measured_reads.push((steps.len() - 1, vec![], name.map(|name| name.name.clone())));
                moved.insert(id, steps.len());
            }
            graph.move_outputs(&moved);
        }
        let layout = graph.result_layout();
        let mut error = None;
        let mut leaves = graph.outputs.iter();
        let mut output_kinds = Vec::new();
        if !layout.matches_subtrees(&expected, &mut |id, ty| {
            let field = leaves.next();
            let Some(expected) = Kind::from_layout(ty, Option::clone) else {
                error = Some(format!(
                    "line {line}: expected scalar output type, got {ret}"
                ));
                return false;
            };
            if let Err(e) = expected.check_table_keys() {
                error = Some(e);
                return false;
            }
            if expected == Kind::F32
                && slots[*id] != Kind::F32
                && let Err(e) = specialize_f32(*id, &uses, &mut steps, &mut slots)
            {
                error = Some(e);
                return false;
            }
            if sized.is_some() {
                let program = sized::Program {
                    steps: &steps,
                    readers: &readers,
                    hints: &hints,
                    names: &linked.names,
                    calls: &symbolic_calls,
                };
                program.returned(*id, &expected, &mut slots);
            }
            let actual = &slots[*id];
            if expected.has_stream() || actual.has_stream() {
                error = Some(format!(
                    "line {line}: a Stream cannot escape as an entry result"
                ));
                return false;
            }
            if !expected.accepts(actual) {
                if actual.is_secret() && !expected.is_secret() {
                    error = Some(format!("line {line}: result cannot disclose Secret data"));
                    return false;
                }
                if graph.output_layout.is_none()
                    && let Some((key, _)) = field
                {
                    error = Some(format!(
                        "line {line}: expected {key}: {expected}, inferred {key}: {actual}"
                    ));
                }
                let text = |id| slot_text(&graph, &steps, &linked.helpers, id);
                let ints = (expected == Kind::INT && actual.sized())
                    .then(|| with_ints(&steps, *id, &text))
                    .flatten()
                    .map(|ints| format!("; write {ints}"));
                if let Some(note) = ints.or_else(|| sized::conversion(&expected, actual, text(*id).as_deref().unwrap_or("…"))) {
                    let error = error.get_or_insert_with(|| format!("line {line}: expected {expected}, inferred {actual}"));
                    error.push_str(&note);
                }
                return false;
            }
            output_kinds.push(expected);
            true
        }) {
            let error = error.unwrap_or_else(|| {
                let inferred = layout.label(&|id| slots[*id].to_string());
                format!("line {line}: expected {ret}, inferred {inferred}")
            });
            return Err(error.into());
        }
        polymorphism::check(calls, &slots)?;
        let is_range = |name: &str| linked.helpers.get(name).is_some_and(symbolic::Helper::range);
        exact::check(
            exact::Facts {
                program: sized::Program {
                    steps: &steps,
                    readers: &readers,
                    hints: &hints,
                    names: &linked.names,
                    calls: &symbolic_calls,
                },
                slots: &slots,
                ranges: &exact::ranges(&regions, &steps, is_range),
            },
            &|id| slot_text(&graph, &steps, &linked.helpers, id),
        )
        .map_err(|message| Refused {
            rounds: true,
            ..message.into()
        })?;
        for part in dropped {
            if !matches!(slots[part.slot], Kind::Unit | Kind::Bottom) {
                return Err(crate::parser::unused_value(part.line).into());
            }
        }
        // Reading an array as a Seq, below, forgets the signature.
        let length_checks: Vec<_> = (steps.iter().enumerate())
            .filter(|_| symbolic_calls.unknown_lengths)
            .filter_map(|(i, step)| match &step.op {
                ScalarOp::Ascribe(_, Some(boundary)) => Some((i, boundary.clone())),
                _ => None,
            })
            .collect();
        let first_calls = called::choose(&mut steps, &slots, called, first_calls);
        let mut array_reads = BTreeSet::new();
        let mut array_steps = BTreeMap::new();
        for (i, step) in steps.iter_mut().enumerate() {
            if let ScalarOp::ArrayStep(op, args) = &mut step.op {
                let kinds: Vec<_> = args.iter().map(|&id| &slots[id]).collect();
                let at_line = |why| format!("line {}: {why}", step.line);
                let source = op.step_source(&kinds).map_err(at_line)?;
                let call = match array_steps.get(&source) {
                    Some(call) => std::sync::Arc::clone(call),
                    None => {
                        let call = super::arrays::ArrayCall::step(op, source.clone());
                        let call = std::sync::Arc::new(call.map_err(at_line)?);
                        array_steps.insert(source, call.clone());
                        call
                    }
                };
                step.op = ScalarOp::ArrayCall(call, std::mem::take(args));
            }
            if matches!(step.op, ScalarOp::Ascribe(..)) && !slots[i + 1].accepts(&slots[step.src]) {
                let measured = slots[i + 1].needed_lengths(&slots[step.src]);
                let whole = measured.first().is_some_and(Vec::is_empty);
                measured_reads.extend(measured.into_iter().map(|path| (i, path, None)));
                step.op = if whole {
                    ScalarOp::Text(TextOp::Stack, [None; 2])
                } else {
                    ScalarOp::ToSeq
                };
            }
            if joined_operands(step, i, &slots).any(|(kind, id)| !kind.accepts(&slots[id])) {
                array_reads.insert(i);
            }
        }
        let mut lints = Vec::new();
        for binding in bindings.into_iter().rev() {
            if matches!(slots[binding.slot], Kind::Result(..))
                && (binding.name == "_" || !consumed[binding.slot])
            {
                lints.push(format!(
                    "line {}: unused Result in '{}'; handle it or call discard",
                    binding.line, binding.name
                ));
                consumed[binding.slot] = true;
            }
        }
        lints.reverse();
        let folds = folding::Folds::plan(&steps, &slots, budget);
        let mut plan = Self {
            continuations: Default::default(),
            inputs,
            extent_signature,
            slots,
            steps,
            closures,
            regions,
            outputs: graph.outputs.clone(),
            output_kinds,
            result_layout: layout,
            structured: graph.output_layout.is_some(),
            has_secret_data: false,
            signature: graph.span(line),
            durable_names,
            durable_output: source
                .lines()
                .enumerate()
                .filter(|(_, line)| !line.trim().is_empty())
                .last()
                .and_then(|(line, _)| graph.span(line + 1)),
            ordering: None,
            array_reads,
            data: data_plan::DataPlan::default(),
            strict_optimization: false,
            folds,
            ranges: vec![],
            growing: BTreeMap::new(),
            lints,
            measured,
            recursive: linked.owned.clone(),
            #[cfg(debug_assertions)]
            equal_lengths: BTreeMap::new(),
        };
        if !measured_reads.is_empty() {
            known_lengths::check(&plan, &measured_reads)?;
        }
        if !length_checks.is_empty() {
            call_lengths::check(&mut plan, &length_checks, &helper_starts, linked)?;
        }
        affine::check(&plan, linked)?;
        let ordered = hosts.is_some() || plan.steps.iter().any(|step| step.op.repeats_region());
        let made = plan.library_ranges(linked);
        plan.growing = plan.growing(linked);
        plan.derive(ordered, made);
        Ok((Some((graph, plan, first_calls)), uncalled))
    }

    /// What follows from the steps and their types. A stored plan leaves it out.
    /// `ordered` says whether the order of all steps matters, and `made` is what
    /// [`Self::library_ranges`] found.
    fn derive(&mut self, ordered: bool, made: Option<Vec<(usize, (usize, usize))>>) {
        self.has_secret_data = (self.inputs.iter())
            .chain(&self.slots)
            .chain(&self.output_kinds)
            .any(Kind::is_secret);
        self.continuations = tasks::Lowering::new(&self.steps);
        if ordered {
            self.ordering = Some(order::Ordering::new(&self.steps));
        }
        let mut continuations = std::mem::take(&mut self.continuations);
        continuations.find_unread(self);
        self.continuations = continuations;
        self.data = data_plan::DataPlan::plan(self);
        self.ranges = self.range_notes(made);
    }

    pub(crate) fn match_impacts(
        &self,
        types: &LinkedTypes,
        delta: &patterns::CaseDelta<'_>,
        mut report: impl FnMut(&SourceSpan, &'static str),
    ) {
        for step in &self.steps {
            let (ScalarOp::Match(branch), Some(site)) = (&step.op, &step.origin) else {
                continue;
            };
            if branch.generated {
                continue;
            }
            let space = patterns::Space {
                types,
                owner: branch.owner.as_deref(),
                delta: Some(delta),
            };
            space.impacts(&self.slots[step.src], branch, site, &mut report);
        }
    }

    pub(super) fn labels(&self) -> Vec<String> {
        self.slots.iter().map(ToString::to_string).collect()
    }

    pub(crate) fn lints(&self) -> &[String] {
        &self.lints
    }

    pub(crate) fn inferred_signature(&self) -> String {
        let inputs = if self.inputs.is_empty() {
            "()".into()
        } else {
            self.inputs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" × ")
        };
        let outputs = self.result_layout.label(&|id| self.slots[*id].to_string());
        format!("{inputs} → {outputs}")
    }

    pub(crate) fn describe(&self) -> String {
        let mut text = self.inferred_signature();
        let refusal = self.optimization_refusal(None, Default::default(), false);
        let optimize = refusal.is_none();
        for (i, kind) in self
            .slots
            .iter()
            .enumerate()
            .skip(usize::from(self.inputs.is_empty()))
        {
            write!(text, "\n  %{i} : {kind}").unwrap();
            if let Some(step) = i.checked_sub(1).and_then(|index| self.steps.get(index)) {
                match &step.op {
                    ScalarOp::Select { arms } => {
                        let [yes, no] = arms.each_ref().map(|arm| arm.result);
                        write!(
                            text,
                            " = {} %{condition}, %{yes}, %{no} (lazy)",
                            step.op.name(),
                            condition = step.src
                        )
                        .unwrap();
                    }
                    ScalarOp::Logical { rhs, .. } => {
                        write!(
                            text,
                            " = {} %{}, %{} (short-circuit)",
                            step.op.name(),
                            step.src,
                            rhs.result
                        )
                        .unwrap();
                    }
                    ScalarOp::Chain(_) => text.push_str(" = comparison chain (short-circuit)"),
                    ScalarOp::Task(op, body) => {
                        write!(text, " = {} [task.schedule]", op.name()).unwrap();
                        if let Some(body) = body {
                            write!(text, " (callback result %{})", body.result).unwrap();
                        }
                    }
                    ScalarOp::TaskPair(pair) => {
                        let [first, second] = pair.blocks.each_ref().map(|block| block.result);
                        if pair.op.serves() {
                            write!(text, " = serve %{first}, work %{second} (until the program should stop)")
                        } else {
                            write!(text, " = bracket %{first}, release %{second} (on return, failure or cancellation)")
                        }
                        .unwrap()
                    }
                    ScalarOp::PairInput(op) => {
                        let what = if op.serves() { "item" } else { "outcome" };
                        write!(text, " = {what} of %{}", step.src).unwrap()
                    }
                    ScalarOp::TaskGroup(group) => {
                        write!(text, " = {} [task.schedule]", group.op.name()).unwrap();
                        for body in &group.bodies {
                            write!(text, " (callback result %{})", body.result).unwrap();
                        }
                    }
                    ScalarOp::Channel(op, arg) => {
                        write!(text, " = {} %{}", op.name(), step.src).unwrap();
                        if let Some(arg) = arg {
                            write!(text, ", %{arg}").unwrap();
                        }
                        text.push_str(" [task.schedule]");
                    }
                    ScalarOp::Match(branch) => {
                        write!(
                            text,
                            " = match %{} ({} lazy arms)",
                            step.src,
                            branch.arms.len()
                        )
                        .unwrap();
                    }
                    ScalarOp::Repeat(repeat) => {
                        write!(text, " = {} %{}", repeat.kind.name(), step.src).unwrap();
                        if let Some(seed) = repeat.seed {
                            write!(text, ", seed %{seed}").unwrap();
                        }
                        if let Some(offsets) = repeat.offsets {
                            write!(text, ", offsets %{offsets} (reset seed per segment)").unwrap();
                        }
                        write!(text, " (repeat region 0 → %{})", repeat.body.result).unwrap();
                        if matches!(repeat.kind, Repetition::Scan | Repetition::SegmentScan) {
                            text.push_str(" (retains each prefix)");
                        } else if optimize && self.recycles_map(repeat) {
                            text.push_str(" (can reuse exclusive previous map buffer)");
                        }
                        if optimize
                            && self.data.enabled
                            && self.data.sorted_folds.contains_key(&(i - 1))
                        {
                            text.push_str(
                                " [sorted prefix sums if no step can overflow; else ordered loop]",
                            );
                        }
                        if repeat.kind.segmented() {
                            let cardinality = if repeat.kind == Repetition::SegmentScan {
                                "flat value count"
                            } else {
                                "offset count - 1, including empty segments"
                            };
                            write!(text, " [rows = {cardinality}; materialized output]").unwrap();
                            if optimize
                                && self.data.enabled
                                && let Some((site, op)) = self.data.segments.get(&(i - 1))
                            {
                                write!(
                                    text,
                                    " [fused checked Int {} at %{}; one accumulator; ordered]",
                                    op.name(),
                                    site + 1
                                )
                                .unwrap();
                            } else {
                                text.push_str(" [ordered callback; no arithmetic fusion]");
                            }
                        }
                    }
                    ScalarOp::LoopInput { .. } | ScalarOp::Transition { .. } => {
                        write!(text, " = {} %{}", step.op.name(), step.src).unwrap();
                    }
                    ScalarOp::Unary(op) if self.ordering.is_some() => {
                        write!(text, " = {} %{}", op.name(), step.src).unwrap();
                    }
                    ScalarOp::Binary(op, rhs) if op.is_comparison() || self.ordering.is_some() => {
                        write!(text, " = {} %{}, %{rhs}", op.name(), step.src).unwrap();
                    }
                    ScalarOp::Collection(elements) => {
                        text.push_str(" = literal");
                        for id in elements {
                            write!(text, " %{id}").unwrap();
                        }
                    }
                    ScalarOp::Text(op, args) => {
                        write!(text, " = {} %{}", op.name(), step.src).unwrap();
                        if optimize
                            && self.data.enabled
                            && self.data.owned_tables.contains_key(&(i - 1))
                        {
                            text.push_str(" [in place unless the old table is still held]");
                        }
                        if optimize && self.data.enabled && self.data.selected.contains(&(i - 1)) {
                            text.push_str(" [marker filter; no mask buffer]");
                        }
                        if optimize
                            && self.data.enabled
                            && self.data.marker_counts.contains(&(i - 1))
                        {
                            text.push_str(" [direct marker count; no selected rows]");
                        }
                        if optimize
                            && self.data.enabled
                            && self.data.direct_strings.contains(&(i - 1))
                        {
                            text.push_str(" [direct UTF-8 output; no rune sequence]");
                        }
                        if optimize
                            && self.data.enabled
                            && self.data.field_counts.contains_key(&(i - 1))
                        {
                            text.push_str(" [fused split/trim/filter count; borrowed fields]");
                        }
                        for arg in args.iter().flatten() {
                            write!(text, ", %{arg}").unwrap();
                        }
                        if matches!(op, TextOp::Table(tables::TableOp::GroupEntries)) {
                            text.push_str(" [groups ≤ input; materialized, first-key order]");
                        }
                    }
                    ScalarOp::Interpolate(_) => {
                        text.push_str(" = interpolation");
                        for id in step.op.operands() {
                            write!(text, " %{id}").unwrap();
                        }
                    }
                    ScalarOp::Host(op, args) => {
                        write!(text, " = {}", op.name()).unwrap();
                        if op.arity() != 0 {
                            write!(text, " %{}", step.src).unwrap();
                            for arg in args.iter().flatten() {
                                write!(text, ", %{arg}").unwrap();
                            }
                        }
                        for effect in op.effects() {
                            write!(text, " [{effect}]").unwrap();
                        }
                    }
                    ScalarOp::WithFile { scope, body } => write!(
                        text,
                        " = withFile %{} (ReadOnly, scope {scope}, body %{}) [fs.read]",
                        step.src, body.result
                    )
                    .unwrap(),
                    ScalarOp::ReadUpTo { scope } => {
                        write!(text, " = readUpTo %{} (scope {scope}) [fs.read]", step.src).unwrap()
                    }
                    ScalarOp::Origin(op) => {
                        write!(text, " = {} %{}", op.name(), step.src).unwrap();
                        if let Some(operand) = op.operand() {
                            write!(text, ", %{operand}").unwrap();
                        }
                        if let Some(effect) = op.capability() {
                            write!(text, " [{}]", effect.name()).unwrap();
                        }
                        if let origins::Op::Join(kind, right) = op {
                            let cardinality = match kind {
                                origins::JoinKind::Inner => "L × R",
                                origins::JoinKind::Left => "L × max(1, R)",
                            };
                            write!(text, " [rows ≤ {cardinality}; materialized, no row budget]")
                                .unwrap();
                            if optimize
                                && self.data.enabled
                                && let Some((min, width)) =
                                    origins::dense_domain(&self.slots[*right])
                            {
                                write!(text, " [prefer dense Int index: minimum {min}, width {width}; width ≤ max(64, 4 × R), {}-byte auxiliary budget, right hash fallback]", origins::DENSE_INDEX_BYTES).unwrap();
                            } else {
                                text.push_str(" [right hash index]");
                            }
                        }
                        if matches!(op, origins::Op::Select(_)) {
                            text.push_str(" [rows ≤ input]");
                            if optimize
                                && self.data.enabled
                                && self.data.selected.contains(&(i - 1))
                            {
                                text.push_str(" [selection pushed into ordered predicate scan; no mask buffer]");
                            } else {
                                text.push_str(" [materialized mask]");
                            }
                        }
                    }
                    ScalarOp::ArrayCall(call, args) => {
                        match call.operation() {
                            Some(operation) => write!(text, " = {operation}"),
                            None => write!(text, " = array call {}", call.name()),
                        }
                        .unwrap();
                        for arg in args {
                            write!(text, " %{arg}").unwrap();
                        }
                    }
                    ScalarOp::Recurse(callee, args) => {
                        write!(text, " = recursive call {}", callee.name).unwrap();
                        for arg in args {
                            write!(text, " %{arg}").unwrap();
                        }
                    }
                    ScalarOp::Sum(op) => {
                        write!(text, " = {} %{src}", op.name(), src = step.src).unwrap()
                    }
                    ScalarOp::Stream(op) => {
                        write!(text, " = {} %{}", op.name(), step.src).unwrap();
                        if let Some(region) = op.region() {
                            write!(
                                text,
                                ", %{} (latent, one invocation per pull)",
                                region.body.result
                            )
                            .unwrap();
                        }
                        if let StreamOp::Take(bound) = op {
                            write!(text, ", %{bound} (bounded pull)").unwrap();
                        }
                        if let StreamOp::WordFrequencies(limits) = op {
                            write!(text, ", %{limits} (incremental UTF-8 and word limits)")
                                .unwrap();
                        }
                        if let StreamOp::File { count } = op {
                            write!(text, ", %{count} (open on pull) [latent fs.read]").unwrap();
                        }
                    }
                    ScalarOp::Boundary(block) => {
                        write!(text, " = result boundary %{}", block.result).unwrap()
                    }
                    ScalarOp::Contract { predicate, result } => {
                        write!(text, " = {} %{}", step.op.name(), predicate.result).unwrap();
                        if let Some(result) = result {
                            write!(text, " (returned %{result})").unwrap();
                        }
                    }
                    ScalarOp::MapErr { mapper, .. } => {
                        write!(text, " = mapErr %{}, %{} (on Err)", step.src, mapper.result)
                            .unwrap()
                    }
                    ScalarOp::Map { body, parallel, .. } => {
                        let scheduling = if *parallel && optimize {
                            "CPU workers, ordered outcomes"
                        } else {
                            "ordered"
                        };
                        write!(
                            text,
                            " = {} %{}, %{} ({scheduling})",
                            step.op.name(),
                            step.src,
                            body.result
                        )
                        .unwrap();
                        if optimize && self.data.enabled && self.data.gathers.contains_key(&(i - 1))
                        {
                            text.push_str(" [UTF-8 scalar cursor; lazy checkpoints]");
                        }
                        if optimize
                            && self.data.enabled
                            && let Some(markers) = self.data.markers.get(&(i - 1))
                        {
                            text.push_str(markers.explanation());
                            if self.data.borrowed_records.contains_key(&(i - 1)) {
                                text.push_str(" [borrowed records]");
                            }
                        }
                    }
                    ScalarOp::ParSum => {
                        let scheduling = if optimize {
                            "checked prefixes"
                        } else {
                            "ordered"
                        };
                        write!(text, " = parSum %{} ({scheduling})", step.src).unwrap()
                    }
                    ScalarOp::TryFold { seed, body, .. } => write!(
                        text,
                        " = tryFold %{}, %{seed}, %{} (ordered)",
                        step.src, body.result
                    )
                    .unwrap(),
                    _ => {}
                }
                if let Some(order) = &self.ordering {
                    write!(text, "; {}", order.after(i - 1)).unwrap();
                }
            }
        }
        if let Some(reason) = refusal {
            write!(
                text,
                "\nScalar optimization refused: {reason}.\n  Ordered execution; no speculative folding, buffer reuse, data fusion, dense index selection, ranked-call fast path, or CPU worker dispatch."
            )
            .unwrap();
        } else {
            self.folds.explain(&self.steps, &mut text);
        }
        for lint in &self.lints {
            write!(text, "\n{lint}").unwrap();
        }
        text
    }

    // Each control node follows its nested steps. Walk backwards to collect
    // just the statements belonging to this block, in source order.
    fn block_steps(&self, range: Range<usize>) -> impl Iterator<Item = usize> {
        let mut statements = vec![];
        let mut end = range.end;
        while end > range.start {
            let i = end - 1;
            statements.push(i);
            end = self.steps[i].op.first_nested_step().unwrap_or(i);
        }
        statements.into_iter().rev()
    }

    /// Steps that test or bind a pattern. Reports about the source skip them.
    fn generated_steps(&self) -> Vec<bool> {
        let mut generated = vec![false; self.steps.len()];
        for step in &self.steps {
            if let ScalarOp::Match(branch) = &step.op {
                for steps in branch.arms.iter().flat_map(|arm| &arm.generated) {
                    generated[steps.clone()].fill(true);
                }
            }
        }
        generated
    }

    pub(crate) fn coverage_steps(&self) -> impl Iterator<Item = StepShape> + '_ {
        let generated = self.generated_steps();
        self.steps.iter().enumerate().map(move |(i, step)| {
            if generated[i] {
                return StepShape::default();
            }
            let expression =
                (!matches!(step.op, ScalarOp::Argument(_) | ScalarOp::MatchProject(_)))
                    .then(|| (step.op.name(), self.slots[i + 1] == Kind::Bool));
            let branch = match &step.op {
                ScalarOp::Select { .. } => Some((BranchKind::If, 1)),
                ScalarOp::Logical { and, .. } => Some((
                    if *and {
                        BranchKind::And
                    } else {
                        BranchKind::Or
                    },
                    1,
                )),
                ScalarOp::Chain(links) => Some((BranchKind::ComparisonLink, links.len())),
                ScalarOp::Match(branch) => Some((BranchKind::MatchArm, branch.arms.len() - 1)),
                _ => None,
            };
            // Only a Result has the variants that this evidence counts.
            let result_clause = matches!(
                step.op,
                ScalarOp::Contract {
                    result: Some(result),
                    ..
                } if matches!(self.slots[result], Kind::Result(..))
            );
            StepShape {
                expression,
                branch,
                result_clause,
            }
        })
    }

    fn evaluate_steps<const RECORD: bool>(
        &self,
        range: Range<usize>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<(), Exit> {
        let order = self
            .ordering
            .as_ref()
            .filter(|order| !run.reference && order.contains(&range));
        let allow_folding = run.optimize;
        let reference = order.is_none().then(|| self.block_steps(range.clone()));
        let planned = order
            .into_iter()
            .flat_map(|order| order.steps(range.clone()));
        // The steps before this one belong to a range that has its value.
        let mut next = 0;
        for i in planned.chain(reference.into_iter().flatten()) {
            if i < next {
                continue;
            }
            run.tasks.check_cancelled()?;
            if self.noted(i)
                && let Some(end) = self.enter_noted::<RECORD>(i, run, record)?
            {
                next = end;
                continue;
            }
            // Observers and the fuel meter visit the selected block that a
            // folded control would otherwise elide.
            if allow_folding && let Some(value) = self.folds.value(i + 1) {
                run.values[i + 1] = value.into();
                continue;
            }
            if RECORD {
                record(ScalarEvent::Expression(i, Progress::Enter(None)));
            }
            let previous = run.task_checkpoint.take();
            let result = self.evaluate_step::<RECORD>(i, run, record);
            run.task_checkpoint = previous;
            self.finish_step::<RECORD>(i, result, run, record)?;
        }
        Ok(())
    }

    fn evaluate_step<const RECORD: bool>(
        &self,
        i: usize,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        self.begin_step(i, run)?;
        self.evaluate_step_body::<RECORD>(i, run, record)
    }

    fn begin_step(&self, i: usize, run: &mut Evaluation<'_, '_, '_>) -> Result<(), Exit> {
        let step = &self.steps[i];
        run.meter.step(step, self.slots.len(), &run.values)?;
        if run.worker
            && let Some(effect) = step.op.effect()
        {
            return Err(ExecutionFailure::new(
                FailureClass::Diagnostic,
                "parMap",
                format!("parMap worker cannot perform {effect}"),
            )
            .into());
        }
        if let Some(provider) = run.provider.as_deref_mut() {
            resources::before_provider_step(step, provider)?;
        }
        Ok(())
    }

    fn finish_step<const RECORD: bool>(
        &self,
        i: usize,
        result: Result<Scalar, Exit>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<(), Exit> {
        if RECORD {
            record(ScalarEvent::Expression(
                i,
                Progress::Finished(result.as_ref().err().and_then(Exit::failure_class)),
            ));
        }
        if matches!(result, Err(Exit::Cancelled)) {
            run.tasks.cancelled_at.get_or_insert(i);
        }
        let mut scalar = result?;
        if self.array_reads.contains(&i) {
            scalar = collections::to_seq(&scalar, &self.slots[i + 1]);
        }
        if RECORD && let Scalar::Bool(value) = scalar {
            record(ScalarEvent::Boolean(i, value));
        }
        if let Some(output) = &mut run.output {
            writeln!(output, "%{} : {} = {scalar:#}", i + 1, self.slots[i + 1]).unwrap();
        }
        run.values[i + 1] = scalar;
        Ok(())
    }

    fn evaluate_step_body<const RECORD: bool>(
        &self,
        i: usize,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[i];
        let values = &run.values;
        match &step.op {
            ScalarOp::Argument(index) => Ok(match &mut run.inputs {
                // Each argument has only one step.
                Cow::Owned(args) => std::mem::replace(&mut args[*index], Scalar::Unit),
                Cow::Borrowed(args) => args[*index].clone(),
            }),
            ScalarOp::LoopInput { .. } => Ok(values[i + 1].clone()),
            ScalarOp::Transition { stop } => Ok(Scalar::Transition {
                stop: *stop,
                state: values[step.src].clone().into(),
            }),
            ScalarOp::Repeat(repeat) => {
                return self.evaluate_repeat::<RECORD>(i, repeat, run, record);
            }
            ScalarOp::Constant(x, _) => Ok(x.clone()),
            #[cfg(debug_assertions)]
            ScalarOp::Ascribe(..) | ScalarOp::ToSeq
                if let Err(failure) = self.compare_lengths(i, values, &run.inputs) =>
            {
                return Err(failure.into());
            }
            ScalarOp::Ascribe(..) => {
                check_from(&self.slots[step.src], &values[step.src], &self.slots[i + 1])
                    .map(|()| values[step.src].clone())
            }
            ScalarOp::ToSeq => {
                let value = collections::to_seq(&values[step.src], &self.slots[i + 1]);
                collections::check_value(&value, &self.slots[i + 1]).map(|()| value)
            }
            ScalarOp::Construct(ctor, args) => args
                .iter()
                .zip(&ctor.checked_payload)
                .try_for_each(|(&id, expected)| check_from(&self.slots[id], &values[id], expected))
                .map(|()| {
                    Scalar::Variant(
                        ctor.nominal.clone(),
                        ctor.case.as_str().into(),
                        args.iter().map(|&id| values[id].clone()).collect(),
                    )
                }),
            ScalarOp::ArrayStep(..) => unreachable!("an ArrayCall after type inference"),
            ScalarOp::ArrayCall(call, args) => {
                return call
                    .run(args.iter().map(|&id| &values[id]), run.optimize)
                    .map_err(|failure| {
                        call.at_call(failure, step.line, step.origin.clone(), step.call.clone())
                            .into()
                    });
            }
            ScalarOp::Recurse(callee, args) => {
                let args = args.iter().map(|&id| values[id].clone()).collect();
                self.release(i, run);
                return callee.call(args, run, step);
            }
            ScalarOp::Collection(elements) => collections::literal(
                elements.iter().map(|&id| values[id].clone()).collect(),
                &self.slots[i + 1],
            ),
            ScalarOp::Product(layout, _) => Ok(product_value(
                layout,
                &|&id| Some(values[id].clone()),
                |items| Scalar::Tuple(items.into()),
                |fields| Scalar::record(fields),
            )
            .unwrap()),
            ScalarOp::Field(key) => {
                let (index, _) = self.slots[step.src]
                    .field(key)
                    .expect("checked product field");
                Ok(values[step.src].field(index).clone())
            }
            ScalarOp::RecordUpdate(updates) => collections::update_record(
                &values[step.src],
                updates.iter().map(|(label, id)| {
                    let (index, kind) = self.slots[step.src]
                        .field(label)
                        .expect("checked update field");
                    (index, &values[*id], kind)
                }),
            ),
            ScalarOp::Unary(Unary::Assert) => match (&values[step.src], step.src.checked_sub(1)) {
                (Scalar::Bool(false), Some(condition)) => {
                    Err(self.false_assertion(&self.steps[condition], values))
                }
                (value, _) => Unary::Assert.apply(value.clone()),
            },
            ScalarOp::Unary(op) => op.apply_as(values[step.src].clone(), &self.slots[i + 1]),
            ScalarOp::Binary(op, rhs)
                if op.is_order() && matches!(self.slots[i + 1], Kind::Dense(..)) =>
            {
                collections::mask(&values[step.src], &values[*rhs], |a, b| {
                    op.test_order(a.order(b))
                })
            }
            ScalarOp::Binary(op, rhs) if self.array_reads.contains(&i) => {
                let kind = self.slots[step.src]
                    .joined(&self.slots[*rhs])
                    .expect("checked comparison");
                let [left, right] =
                    [step.src, *rhs].map(|id| collections::to_seq(&values[id], &kind));
                Ok(Scalar::Bool((left == right) == matches!(op, Binary::Equal)))
            }
            ScalarOp::Binary(op, rhs)
                if let (Scalar::Int(left), Scalar::Int(right)) =
                    (&values[step.src], &values[*rhs])
                    && let (Ok(left), Ok(right)) = (left.word_or_error(), right.word_or_error())
                    && let Some(value) = op.words(left, right, &self.slots[i + 1]) =>
            {
                Ok(value)
            }
            ScalarOp::Binary(op, rhs) => op.apply(
                self.arithmetic_value(values, step.src, i),
                self.arithmetic_value(values, *rhs, i),
                self.slots[i + 1].clone(),
            ),
            ScalarOp::Elementwise(op, rhs) => value_ops::elementwise(
                *op,
                &self.arithmetic_value(values, step.src, i),
                &self.arithmetic_value(values, *rhs, i),
                self.slots[i + 1].cell(),
                super::arrays::checked_volume,
            ),
            ScalarOp::Text(TextOp::Filter, [Some(mask), None])
                if self.data_optimizations(run)
                    && self.data.selected.contains(&i)
                    && matches!(values[*mask], Scalar::Unit) =>
            {
                if self.data.marker_counts.contains(&(i + 1)) {
                    Ok(Scalar::Unit)
                } else {
                    Ok(std::mem::replace(&mut run.values[i + 1], Scalar::Unit))
                }
            }
            ScalarOp::Text(TextOp::Length, _)
                if self.data_optimizations(run)
                    && self.data.marker_counts.contains(&i)
                    && matches!(values[step.src], Scalar::Unit) =>
            {
                Ok(std::mem::replace(&mut run.values[i + 1], Scalar::Unit))
            }
            ScalarOp::Text(TextOp::FromRunes, _)
                if self.data_optimizations(run)
                    && self.data.direct_strings.contains(&i)
                    && matches!(values[step.src], Scalar::Unit) =>
            {
                // A fused gather has already written this destination. A
                // folded producer instead leaves an ordinary sequence.
                Ok(std::mem::replace(&mut run.values[i + 1], Scalar::Unit))
            }
            ScalarOp::Text(TextOp::SplitLiteral, _)
                if self.data_optimizations(run) && self.data.deferred_splits.contains(&i) =>
            {
                // Keep the original Result and propagation steps. The
                // fused consumer reads the original text instead of this list.
                Ok(Scalar::Seq([].into()))
            }
            ScalarOp::Text(TextOp::Length, _)
                if self.data_optimizations(run) && self.data.field_counts.contains_key(&i) =>
            {
                let (text, sep) = self.data.field_counts[&i];
                let (Scalar::String(s), Scalar::String(delim)) = (&values[text], &values[sep])
                else {
                    unreachable!("typed split")
                };
                Ok(data_plan::fields::count(s, delim))
            }
            ScalarOp::Text(TextOp::Table(_), _)
                if self.data_optimizations(run)
                    && let Some(release) = self.data.owned_tables.get(&i) =>
            {
                return self.update_table(i, release, run);
            }
            ScalarOp::Text(TextOp::ConcatSeq, _)
                if self.slots[i + 1] != Kind::Bytes =>
            {
                if let Scalar::Seq(parts) = &values[step.src] {
                    ranges::check_join(step, parts)?;
                }
                return Ok(self.append(i, run));
            }
            ScalarOp::Text(op, args) => op.apply(
                &values[step.src],
                args.iter().flatten().map(|&i| values[i].clone()),
                &self.slots[i + 1],
            ),
            ScalarOp::Interpolate(parts) => Ok(interpolated(parts, values)),
            ScalarOp::Host(op, args) => {
                if let Some(provider) = run.provider.as_deref_mut() {
                    provider.replay_site(i);
                }
                let path = |id: usize| match &values[id] {
                    Scalar::String(text) => OsStr::new(text.as_ref()),
                    Scalar::Path(path) => path.as_ref(),
                    _ => unreachable!("checked filesystem path"),
                };
                let text = |id: usize| match &values[id] {
                    Scalar::String(text) => text.as_ref(),
                    _ => unreachable!("checked provider argument"),
                };
                let value = match op {
                    HostOp::Time(time) => {
                        if matches!(
                            time,
                            crate::modules::TimeOp::Sleep | crate::modules::TimeOp::SleepUntil
                        ) && run.tasks.in_task_scope()
                            && (run.tasks.can_wait(run.task_checkpoint)
                                || run
                                    .provider
                                    .as_ref()
                                    .is_some_and(|provider| provider.schedules_tasks()))
                        {
                            let request = match &values[step.src] {
                                Scalar::Duration(duration) => {
                                    crate::simulation::SleepRequest::For(*duration)
                                }
                                Scalar::Instant(deadline) => {
                                    crate::simulation::SleepRequest::Until(deadline.clone())
                                }
                                _ => unreachable!("checked sleep operand"),
                            };
                            return self.task_sleep::<RECORD>(request, step, run, record);
                        }
                        if op.interruptible() {
                            run.tasks.begin_wait(run.provider.as_deref_mut(), false)?;
                        }
                        let [second, third] = args.map(|id| &values[id.unwrap_or(0)]);
                        host_value(
                            *op,
                            time.apply(
                                [&values[step.src], second, third],
                                run.provider.as_deref_mut(),
                            ),
                            |value| value,
                        )
                    }
                    // Native builds refuse a program with these.
                    #[cfg(feature = "evaluator")]
                    HostOp::Crypto(_) => return Err(without(step, "signatures")),
                    #[cfg(not(feature = "evaluator"))]
                    HostOp::Crypto(crypto) => {
                        let [second, third] = args.map(|id| id.map(|i| &values[i]));
                        crypto.apply(&values[step.src], second, third, run.provider.as_deref())
                    }
                    HostOp::Process(process) => host_value(
                        *op,
                        process.apply(
                            [&values[step.src], &values[args[0].unwrap_or(0)]],
                            run.provider.as_deref_mut(),
                        ),
                        |value| value,
                    ),
                    // Only the launchers for programs with sockets have it.
                    #[cfg(all(feature = "evaluator", not(feature = "network")))]
                    HostOp::Network(_) => return Err(without(step, "the network")),
                    #[cfg(any(not(feature = "evaluator"), feature = "network"))]
                    HostOp::Network(network) => {
                        let (network, args) = (*network, *args);
                        let result =
                            self.network_operation::<RECORD>(network, args, step, run, record)?;
                        host_value(*op, result, |value| value)
                    }
                    op => {
                        if op.interruptible() {
                            run.tasks.begin_wait(run.provider.as_deref_mut(), false)?;
                        }
                        let provider = run.provider.as_deref_mut().expect("explicit provider");
                        match op {
                            HostOp::SystemSeed => {
                                provider.system_seed().map(|outcome| match outcome {
                                    Ok(key) => Scalar::ok(Scalar::RandomKey(key.into())),
                                    Err(error) => {
                                        Scalar::Result(Err(Scalar::RandomSeedError(error).into()))
                                    }
                                })
                            }
                            HostOp::ReadText | HostOp::TryReadText if args[0].is_none() => {
                                host_value(*op, provider.read_text(path(step.src)), |text| {
                                    Scalar::String(text.into())
                                })
                            }
                            HostOp::ReadText
                            | HostOp::TryReadText
                            | HostOp::ReadBytes
                            | HostOp::TryReadBytes
                            | HostOp::ReadStdinText
                            | HostOp::ReadStdinBytes => {
                                let (path, limit) = if op.capability() == Some(Capability::Stdin) {
                                    (None, step.src)
                                } else {
                                    (Some(path(step.src)), args[0].expect("explicit byte limit"))
                                };
                                let Scalar::Int(limit) = &values[limit] else {
                                    unreachable!("checked Int limit")
                                };
                                let limit = limit.word_or_error()?;
                                host_value(
                                    *op,
                                    provider.read_bounded(path, limit, op.read_is_text().unwrap()),
                                    |value| match value {
                                        crate::modules::ReadOutput::Bytes(bytes) => {
                                            Scalar::Bytes(bytes.into())
                                        }
                                        crate::modules::ReadOutput::Text(text) => {
                                            Scalar::String(text.into())
                                        }
                                    },
                                )
                            }
                            HostOp::Print | HostOp::TryPrint | HostOp::PrintOrFail => {
                                host_value(*op, provider.print(text(step.src)), |()| Scalar::Unit)
                            }
                            HostOp::PrintError => {
                                host_value(*op, provider.print_error(text(step.src)), |()| {
                                    Scalar::Unit
                                })
                            }
                            HostOp::WriteText | HostOp::TryWriteText => host_value(
                                *op,
                                provider.write_text(path(step.src), text(args[0].unwrap())),
                                |()| Scalar::Unit,
                            ),
                            HostOp::Rename | HostOp::TryRename => host_value(
                                *op,
                                provider.rename(path(step.src), path(args[0].unwrap())),
                                |()| Scalar::Unit,
                            ),
                            HostOp::ReplaceFileAtomic => {
                                let Scalar::Bytes(bytes) = &values[args[0].unwrap()] else {
                                    unreachable!("checked provider argument")
                                };
                                host_value(
                                    *op,
                                    provider.replace_file_atomic(path(step.src), bytes),
                                    |()| Scalar::Unit,
                                )
                            }
                            HostOp::Time(_)
                            | HostOp::Crypto(_)
                            | HostOp::Task(_)
                            | HostOp::Channel(_)
                            | HostOp::Process(_)
                            | HostOp::Network(_) => {
                                unreachable!("specialized intrinsics dispatched above")
                            }
                            HostOp::WithFile
                            | HostOp::ReadUpTo
                            | HostOp::StreamFile
                            | HostOp::Origin(_) => {
                                unreachable!("lowered scoped operation")
                            }
                        }
                    }
                };
                if op.interruptible() {
                    // An interrupted wait returns nothing, or an error.
                    let complete = !matches!(
                        value,
                        Err(_) | Ok(Scalar::Unit | Scalar::Result(Err(_)))
                    );
                    run.tasks.end_wait(run.provider.as_deref_mut(), complete)?;
                }
                let mut scalar = value.map_err(|mut failure| {
                    failure.operation.get_or_insert_with(|| op.name().into());
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                    failure
                })?;
                resources::locate_modeled(&mut scalar, step, op.name(), run.tasks.in_file_scope());
                Ok(scalar)
            }
            ScalarOp::Task(op, body) => {
                return self.eval_task::<RECORD>(i, *op, body.as_ref(), run, record);
            }
            ScalarOp::TaskPair(pair) => {
                return self.eval_pair::<RECORD>(pair, step, run, record);
            }
            ScalarOp::TaskGroup(group) => {
                return self.eval_group::<RECORD>(group, step, run, record);
            }
            ScalarOp::Channel(op, arg) => {
                return self.eval_channel::<RECORD>(i, *op, *arg, run, record);
            }
            ScalarOp::Origin(op) => {
                if self.data.elided_masks.contains(&i) && self.data_optimizations(run) {
                    return Ok(Scalar::Unit);
                }
                if self.data.selected.contains(&i) && self.data_optimizations(run) {
                    return Ok(std::mem::replace(&mut run.values[i + 1], Scalar::Unit));
                }
                return self.eval_origin::<RECORD>(op, step, run, record);
            }
            ScalarOp::WithFile { scope, body } => {
                return self.eval_file_scope::<RECORD>(step, *scope, body, run, record);
            }
            ScalarOp::ReadUpTo { scope } => return resources::eval_read(step, *scope, run),
            ScalarOp::Sum(op) => return op.eval(&values[step.src], values),
            ScalarOp::Stream(_) => return self.eval_stream::<RECORD>(i, run, record),
            ScalarOp::Boundary(block) => return self.eval_boundary::<RECORD>(block, run, record),
            ScalarOp::Near {
                expected,
                absolute,
                relative,
            } => expectations::near(&values[step.src], &values[*expected], *absolute, *relative),
            ScalarOp::ExpectFailure {
                class,
                origin,
                body,
            } => {
                let outcome = self.evaluate_steps::<RECORD>(body.steps.clone(), run, record);
                expectations::expected_failure(*class, origin.as_ref(), outcome)?
            }
            ScalarOp::Contract { predicate, result } => {
                if RECORD
                    && let Some(result) = result
                    && let Scalar::Result(returned) = &run.values[*result]
                {
                    record(ScalarEvent::ResultClause(i, returned.is_ok()));
                }
                let failure = |class, message| {
                    let mut failure = ExecutionFailure::new(class, step.op.name(), message);
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                    failure
                };
                match self.evaluate_steps::<RECORD>(predicate.steps.clone(), run, record) {
                    Ok(()) if run.values[predicate.result].boolean() => return Ok(Scalar::Unit),
                    Ok(()) => {
                        let (class, message) = if result.is_some() {
                            (FailureClass::Postcondition, "postcondition was false")
                        } else {
                            (FailureClass::Precondition, "precondition was false")
                        };
                        return Err(failure(class, message.to_owned()).into());
                    }
                    Err(Exit::Failure(mut error))
                        if !matches!(
                            error.class,
                            FailureClass::HostAbort | FailureClass::ResourceLimit
                        ) =>
                    {
                        error.class = FailureClass::PredicateEvaluation;
                        if let Some(clause) = &step.origin {
                            let mut related = error.related.into_vec();
                            related.push(clause.clone());
                            error.related = related.into_boxed_slice();
                        }
                        return Err(error.into());
                    }
                    Err(exit) => return Err(exit),
                }
            }
            ScalarOp::MapErrInput
            | ScalarOp::PairInput(_)
            | ScalarOp::MapItem
            | ScalarOp::FoldState
            | ScalarOp::FoldItem => Ok(values[i + 1].clone()),
            ScalarOp::MapErr { input, mapper } => {
                return self.eval_map_err::<RECORD>(step.src, *input, mapper, run, record);
            }
            ScalarOp::Map {
                item,
                body,
                parallel,
            } => {
                let filter = self.data.filters.get(&i);
                if filter.is_none() || !self.data_optimizations(run) {
                    ranges::check_output(step, &values[step.src])?;
                }
                if let Some(markers) = self.data.markers.get(&i)
                    && self.data_optimizations(run)
                {
                    let (destination, output) = markers.evaluate(self, i, run)?;
                    if let Some(slot) = destination {
                        run.values[slot] = output;
                        return Ok(Scalar::Unit);
                    }
                    return Ok(output);
                }
                if let Some(&source) = self.data.gathers.get(&i)
                    && self.data_optimizations(run)
                {
                    let output = self.gather(i, source, body.result - 1, run)?;
                    if self.data.direct_strings.contains(&(i + 1)) {
                        // The only consumer is the immediately following
                        // fromRunes. Keep failures at the index site.
                        run.values[i + 2] = output;
                        return Ok(Scalar::Unit);
                    }
                    return Ok(output);
                }
                if let Some(&select) = self.data.filters.get(&i)
                    && self.data_optimizations(run)
                {
                    let items = sums::snapshot(&values[step.src]);
                    let mut selected = Vec::new();
                    for row in items.values() {
                        run.values[*item] = row.clone();
                        if self.eval_boundary::<RECORD>(body, run, record)?.boolean() {
                            if selected.len() == items::LONGEST {
                                ranges::check_output(step, &run.values[step.src])?;
                            }
                            selected.push(row);
                        }
                    }
                    run.values[select + 1] = Scalar::Seq(selected.into());
                    return Ok(Scalar::Unit);
                }
                if *parallel && run.parallel() {
                    let items = sums::snapshot(&values[step.src]);
                    if items.len() > 1 {
                        return self.eval_par_map(i, &items, *item, body, run);
                    }
                }
                return self.eval_map::<RECORD>(i, *item, body, run, record);
            }
            ScalarOp::ParSum if self.slots[i + 1] == Kind::U8 => {
                value_ops::reduce(Binary::Add, &values[step.src], &Kind::U8)
            }
            ScalarOp::ParSum if let Some(mut numbers) = value_ops::range_numbers(&values[step.src]) => {
                let add = |(at, sum): (usize, i64), n| sum.checked_add(n).map(|sum| (at + 1, sum)).ok_or(at);
                numbers
                    .try_fold((0, 0), add)
                    .map(|(_, sum)| Scalar::int(sum))
                    .or_else(|index| self.beyond_words(i, &values[step.src], index))
            }
            ScalarOp::ParSum => {
                let workers = if run.parallel() {
                    crate::parallel::Workers::available()
                } else {
                    crate::parallel::Workers::serial()
                };
                workers
                    .checked_sum(sums::linear_items(&values[step.src]), |value| {
                        let Scalar::Int(integer) = value else {
                            unreachable!("checked parSum element");
                        };
                        integer.word_or_error().ok()
                    })
                    .map(Scalar::int)
                    .or_else(|index| self.beyond_words(i, &values[step.src], index))
            }
            ScalarOp::TryFold { .. } => {
                return self.eval_try_fold::<RECORD>(i, run, record);
            }
            ScalarOp::Select { arms } => {
                let selected = usize::from(!values[step.src].boolean());
                let arm = &arms[selected];
                if RECORD {
                    record(ScalarEvent::Arm {
                        step: i,
                        decision: 0,
                        selected,
                    });
                }
                self.evaluate_steps::<RECORD>(arm.steps.clone(), run, record)?;
                Ok(run.values[arm.result].clone())
            }
            ScalarOp::Logical { rhs, and } => {
                let evaluate = values[step.src].boolean() == *and;
                if RECORD {
                    record(ScalarEvent::Arm {
                        step: i,
                        decision: 0,
                        selected: usize::from(!evaluate),
                    });
                }
                if evaluate {
                    self.evaluate_steps::<RECORD>(rhs.steps.clone(), run, record)?;
                    Ok(run.values[rhs.result].clone())
                } else {
                    Ok(values[step.src].clone())
                }
            }
            ScalarOp::Chain(links) => {
                let mut result = values[step.src].boolean();
                for (decision, link) in links.iter().enumerate() {
                    if RECORD {
                        record(ScalarEvent::Arm {
                            step: i,
                            decision,
                            selected: usize::from(!result),
                        });
                    }
                    if !result {
                        break;
                    }
                    self.evaluate_steps::<RECORD>(link.steps.clone(), run, record)?;
                    result = run.values[link.result].boolean();
                }
                Ok(Scalar::Bool(result))
            }
            ScalarOp::MatchProject(field) => Ok(field
                .value(&values[step.src], &self.slots[step.src])
                .clone()),
            ScalarOp::Match(branch) => {
                for (decision, (arm, regions)) in branch
                    .arms
                    .iter()
                    .zip(branch.blocks.as_chunks::<2>().0)
                    .enumerate()
                {
                    let mut selected = arm.pattern.matches(&run.values[step.src]);
                    if selected {
                        self.evaluate_steps::<RECORD>(regions[0].steps.clone(), run, record)?;
                        selected = !arm.guarded || run.values[regions[0].result].boolean();
                    }
                    if RECORD && decision + 1 < branch.arms.len() {
                        record(ScalarEvent::Arm {
                            step: i,
                            decision,
                            selected: usize::from(!selected),
                        });
                    }
                    if selected {
                        if RECORD {
                            record(ScalarEvent::MatchSelected(i, decision));
                        }
                        self.evaluate_steps::<RECORD>(regions[1].steps.clone(), run, record)?;
                        return Ok(run.values[regions[1].result].clone());
                    }
                }
                unreachable!("match exhaustiveness checked before evaluation")
            }
        }
        .map_err(|e| step.failure(e))
    }
}

/// The operation that fails when a drawn input misses a property's `requires`.
pub(crate) const REQUIRE: &str = "requires";

/// Longest value shown in a test report.
const SHOWN_CHARS: usize = 400;

/// Text for a value in a test report.
pub(crate) fn shown(value: &Scalar) -> String {
    if ranges::long_in(value).is_some() {
        return format!("{value:#}");
    }
    let text = value.to_string();
    match text.char_indices().nth(SHOWN_CHARS) {
        Some((end, _)) => format!("{}… ({} characters)", &text[..end], text.chars().count()),
        None => text,
    }
}

impl ScalarOp {
    fn failure_class(&self) -> FailureClass {
        match self {
            ScalarOp::Unary(Unary::Assert | Unary::Require)
            | ScalarOp::Near { .. }
            | ScalarOp::ExpectFailure { .. } => FailureClass::Diagnostic,
            ScalarOp::Text(op, _) if op.bounds() => FailureClass::Bounds,
            ScalarOp::Text(TextOp::ErrorOffset | TextOp::Random(_), _) => {
                FailureClass::Precondition
            }
            ScalarOp::Collection(_)
            | ScalarOp::Construct(..)
            | ScalarOp::RecordUpdate(_)
            | ScalarOp::Ascribe(..)
            | ScalarOp::ToSeq
            | ScalarOp::Text(
                TextOp::Stack
                | TextOp::Filter
                | TextOp::EqualEach
                | TextOp::SortBy
                | TextOp::RegexSpans
                | TextOp::Table(
                    tables::TableOp::MapGet
                    | tables::TableOp::MapInsert
                    | tables::TableOp::StoreOptionalEntry,
                ),
                _,
            ) => FailureClass::Precondition,
            ScalarOp::Binary(op, _) if op.is_order() => FailureClass::Precondition,
            _ => FailureClass::Arithmetic,
        }
    }
}

impl Plan {
    /// `parSum` where the words of a worker do not fit: an Int is added up
    /// again exactly, and an I64 stops at the item.
    #[cold]
    fn beyond_words(&self, i: usize, items: &Scalar, index: usize) -> Result<Scalar, String> {
        match &self.slots[i + 1] {
            Kind::Int(_) => value_ops::reduce(Binary::Add, items, &Kind::INT),
            _ => Err(format!("integer overflow at index {index}")),
        }
    }

    /// Show both sides when the condition compares two values.
    fn false_assertion(&self, condition: &Step, values: &[Scalar]) -> String {
        let ScalarOp::Binary(op, rhs) = condition.op else {
            return "assertion was false".into();
        };
        if !op.is_comparison() {
            return "assertion was false".into();
        }
        format!(
            "assertion was false: left {}, right {}",
            shown(&values[condition.src]),
            shown(&values[rhs])
        )
    }

    pub(crate) fn require_verified_optimizations(&mut self) {
        self.strict_optimization = true;
    }

    pub(crate) fn disable_data_optimizations(&mut self) {
        self.data.enabled = false;
    }

    pub(crate) fn materialize_gathered_runes(&mut self) {
        self.data.direct_strings.clear();
    }

    pub(super) fn run(
        &self,
        raw: &str,
        inspect: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.run_ordered(raw, inspect, None, false, false)
    }

    fn required_capabilities(step: &Step) -> impl Iterator<Item = Capability> {
        let (host, extra) = match step.op {
            ScalarOp::Host(op, _) => (Some(op), None),
            ScalarOp::Channel(op, _) => (Some(HostOp::Channel(op)), None),
            ScalarOp::TaskGroup(ref group) => (Some(HostOp::Task(group.op)), None),
            ScalarOp::Origin(ref op) => (None, op.capability()),
            ScalarOp::WithFile { .. }
            | ScalarOp::ReadUpTo { .. }
            | ScalarOp::Stream(StreamOp::File { .. }) => (None, Some(Capability::ReadFile)),
            _ => (None, None),
        };
        host.into_iter().flat_map(HostOp::capabilities).chain(extra)
    }

    pub(crate) fn has_task_scheduling(&self) -> bool {
        self.steps.iter().any(|step| {
            matches!(
                step.op,
                ScalarOp::Task(..) | ScalarOp::TaskGroup(_) | ScalarOp::Channel(..)
            )
        })
    }

    pub(crate) fn uses(&self, capability: Capability) -> bool {
        self.steps
            .iter()
            .any(|step| Self::required_capabilities(step).any(|used| used == capability))
    }

    pub(crate) fn preflight(
        &self,
        bindings: &EffectBindings<'_>,
        package_grants: &[EffectGrants],
    ) -> Result<(), ExecutionFailure> {
        for step in &self.steps {
            for capability in Self::required_capabilities(step) {
                let signature = if capability == Capability::ReadText
                    && matches!(
                        step.op,
                        ScalarOp::Host(HostOp::ReadText | HostOp::TryReadText, [Some(_), _])
                            | ScalarOp::Host(HostOp::ReadBytes | HostOp::TryReadBytes, _)
                    ) {
                    ProviderSignature::BoundedReadV1
                } else {
                    ProviderSignature::V1(capability)
                };
                bindings
                    .preflight_signature(signature)
                    .and_then(|()| {
                        if bindings.requires_preflight_grants() {
                            bindings.preflight_grant(
                                capability,
                                package_grants,
                                self.grant_keys(step),
                            )?;
                        }
                        Ok(())
                    })
                    .map_err(|mut failure| {
                        if let ScalarOp::Channel(op, _) = step.op
                            && op.timed()
                            && capability == Capability::MonotonicClock
                        {
                            return resources::at(step, op.name(), failure);
                        }
                        failure.declaration = step.origin.clone().map(Box::new);
                        failure.call = step.call.clone().map(Box::new);
                        failure
                    })?;
            }
        }
        if bindings.requires_preflight_grants() {
            self.preflight_tasks()?;
        }
        Ok(())
    }

    fn literal(&self, slot: usize) -> Option<&Scalar> {
        match &self.steps.get(slot.checked_sub(1)?)?.op {
            ScalarOp::Constant(value, _) => Some(value),
            _ => None,
        }
    }

    fn grant_keys(&self, step: &Step) -> [Option<&OsStr>; 2] {
        let key = |slot| match self.literal(slot) {
            Some(Scalar::Path(value)) => Some(value.as_ref()),
            Some(Scalar::String(value)) => Some(OsStr::new(&**value)),
            _ => None,
        };
        match step.op {
            ScalarOp::Host(HostOp::Rename | HostOp::TryRename, [Some(to), _]) => {
                [key(step.src), key(to)]
            }
            ScalarOp::Host(
                HostOp::ReadText
                | HostOp::TryReadText
                | HostOp::ReadBytes
                | HostOp::TryReadBytes
                | HostOp::WriteText
                | HostOp::TryWriteText
                | HostOp::ReplaceFileAtomic
                | HostOp::Process(crate::modules::ProcessOp::EnvGet),
                _,
            )
            | ScalarOp::Channel(ChannelOp::OpenFile, _)
            | ScalarOp::Origin(_)
            | ScalarOp::WithFile { .. }
            | ScalarOp::Stream(StreamOp::File { .. }) => [key(step.src), None],
            _ => [None, None],
        }
    }

    fn preflight_tasks(&self) -> Result<(), ExecutionFailure> {
        // A spawn follows its deferred body in the graph. Walking backwards
        // visits each enclosing delegation before reaching a provider step.
        let mut tasks: Vec<(Range<usize>, Vec<Capability>)> = Vec::new();
        for (index, step) in self.steps.iter().enumerate().rev() {
            while tasks.last().is_some_and(|(range, _)| index < range.start) {
                tasks.pop();
            }
            for capability in Self::required_capabilities(step) {
                if tasks
                    .iter()
                    .any(|(range, rights)| range.contains(&index) && !rights.contains(&capability))
                {
                    let mut failure = provider_grant_denied(capability);
                    failure.message = format!(
                        "provider grant mismatch: task delegation does not statically grant {}",
                        capability.name()
                    );
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                    return Err(failure);
                }
            }
            let delegation = match &step.op {
                ScalarOp::Task(TaskOp::Spawn, Some(body)) => {
                    Some((step.src, body.steps.start..body.steps.end))
                }
                ScalarOp::TaskGroup(group) => Some((
                    group.rights,
                    group.bodies[0].steps.start..group.bodies.last().unwrap().steps.end,
                )),
                _ => None,
            };
            if let Some((rights, range)) = delegation {
                let rights = match rights.checked_sub(1).map(|slot| &self.steps[slot].op) {
                    Some(ScalarOp::Collection(items)) => items
                        .iter()
                        .filter_map(|item| match self.literal(*item) {
                            Some(Scalar::String(name)) => Capability::named(name),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                tasks.push((range, rights));
            }
        }
        Ok(())
    }

    pub(crate) fn replay_capabilities(&self) -> impl Iterator<Item = Capability> + '_ {
        self.steps.iter().flat_map(Self::required_capabilities)
    }

    pub(crate) fn run_ordered(
        &self,
        raw: &str,
        inspect: bool,
        provider: Option<&mut EffectBindings<'_>>,
        reference: bool,
        entry: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.run_limited(raw, inspect, provider, reference, entry, Default::default())
    }

    pub(crate) fn run_limited(
        &self,
        raw: &str,
        inspect: bool,
        provider: Option<&mut EffectBindings<'_>>,
        reference: bool,
        entry: bool,
        limits: crate::ExecutionLimits,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.run_evaluation::<false, _>(
            Input::Launcher(raw, ""),
            inspect,
            provider,
            EvaluationMode { reference, limits },
            |_| {},
            |run| self.render(run, entry, false),
        )
        .map(|(output, warnings, _)| (output, warnings))
    }

    /// As `run`, for an entry that takes `--dims`.
    pub(crate) fn run_dims(
        &self,
        raw: &str,
        dims: &str,
        inspect: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        if !self.takes_dims() {
            return Err("--dims requires an array signature".into());
        }
        self.run_evaluation::<false, _>(
            Input::Launcher(raw, dims),
            inspect,
            None,
            Default::default(),
            |_| {},
            |run| self.render(run, !inspect, false),
        )
        .map(|(output, warnings, _)| (output, warnings))
    }

    pub(crate) fn run_simulation(
        &self,
        args: &[serde_json::Value],
        provider: &mut EffectBindings<'_>,
    ) -> Result<crate::simulation::ApplicationResult, ExecutionFailure> {
        self.run_evaluation::<false, _>(
            Input::Simulation(args),
            false,
            Some(provider),
            Default::default(),
            |_| {},
            |run| self.render(run, false, true),
        )
        .map(|(output, _, result)| crate::simulation::ApplicationResult { output, result })
    }

    /// Whether a run would take these arguments.
    pub(crate) fn accepts_json(&self, args: &[serde_json::Value]) -> Result<(), ExecutionFailure> {
        self.read_json_inputs(args, &Default::default()).map(|_| ())
    }

    pub(crate) fn returns_bool(&self) -> bool {
        matches!(self.result_layout, Layout::Leaf(_)) && self.output_kinds == [Kind::Bool]
    }

    /// Evaluate an already typed, pure machine call. A returned Result::Err
    /// is a model decision, so it is not treated as a launcher failure.
    pub(crate) fn run_machine<const TRACE: bool>(
        &self,
        inputs: &[Scalar],
        mut arm_site: impl FnMut(&SourceSpan),
    ) -> Result<Scalar, ExecutionFailure> {
        let Layout::Leaf(id) = self.result_layout else {
            return Err("machine call must return a single value".into());
        };
        self.run_evaluation::<TRACE, _>(
            Input::Machine(inputs),
            false,
            None,
            Default::default(),
            |event| {
                if let ScalarEvent::MatchSelected(step, arm) = event
                    && let ScalarOp::Match(branch) = &self.steps[step].op
                    && !branch.generated
                {
                    arm_site(&branch.arms[arm].site);
                }
            },
            |run| Ok(run.values[id].clone()),
        )
    }

    pub(crate) fn run_recording(
        &self,
        raw: &str,
        inspect: bool,
        provider: Option<&mut EffectBindings<'_>>,
        reference: bool,
        record: impl FnMut(ScalarEvent),
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.run_evaluation::<true, _>(
            Input::Launcher(raw, ""),
            inspect,
            provider,
            EvaluationMode {
                reference,
                ..Default::default()
            },
            record,
            |run| self.render(run, false, false),
        )
        .map(|(output, warnings, _)| (output, warnings))
    }

    pub(crate) fn run_json_entry(
        &self,
        raw: &str,
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Result<(serde_json::Value, Vec<String>), ExecutionFailure> {
        self.check_disclosure(false)?;
        let Layout::Leaf(id) = self.result_layout else {
            return Err("expected a scalar entry returning one Result".into());
        };
        let [Kind::Result(value, _)] = self.output_kinds.as_slice() else {
            return Err("expected a scalar entry returning one Result".into());
        };
        if !tables::json_compatible(value) {
            return Err("entry success type has no JSON representation".into());
        }
        self.run_evaluation::<false, _>(
            Input::Launcher(raw, ""),
            false,
            provider,
            Default::default(),
            |_| {},
            |run| {
                self.check_entry_result(&run.values)?;
                let Scalar::Result(Ok(value)) = &run.values[id] else {
                    unreachable!("checked successful Result output");
                };
                Ok((tables::sorted_json(value), run.warnings))
            },
        )
    }

    pub(crate) fn has_secret_data(&self) -> bool {
        self.has_secret_data
    }

    pub(crate) fn check_disclosure(&self, inspect: bool) -> Result<(), ExecutionFailure> {
        if !self.has_secret_data() {
            return Ok(());
        }
        let (class, operation, message) = if inspect {
            (
                FailureClass::Diagnostic,
                "inspect",
                "inspection cannot disclose Secret data",
            )
        } else if self.output_kinds.iter().any(Kind::is_secret) {
            (
                FailureClass::Diagnostic,
                "result",
                "result formatting cannot disclose Secret data",
            )
        } else if self.inputs.iter().any(Kind::is_secret) {
            (
                FailureClass::Precondition,
                "input",
                "JSON arguments cannot supply Secret data; a trusted provider is required",
            )
        } else {
            return Ok(());
        };
        let mut failure = ExecutionFailure::new(class, operation, message);
        failure.declaration = self.signature.clone().map(Box::new);
        Err(failure)
    }

    // The unobserved specialization does not construct events or call a sink.
    fn run_evaluation<const RECORD: bool, T>(
        &self,
        input: Input<'_>,
        inspect: bool,
        provider: Option<&mut EffectBindings<'_>>,
        mode: EvaluationMode,
        mut record: impl FnMut(ScalarEvent),
        finish: impl FnOnce(Evaluation<'_, '_, '_>) -> Result<T, ExecutionFailure>,
    ) -> Result<T, ExecutionFailure> {
        if RECORD && self.has_secret_data() {
            return Err("recording cannot disclose Secret data".into());
        }
        self.check_disclosure(inspect)?;
        let mut provider = provider;
        if let Some(bindings) = provider.as_deref_mut() {
            self.check_flow(bindings, inspect || RECORD)?;
        }
        if inspect && self.constructs_opaque() {
            return Err(
                "inspection is unavailable when execution can construct opaque values".into(),
            );
        }
        if RECORD {
            record(ScalarEvent::Admission(Progress::Enter(None)));
        }
        let inputs = match input {
            Input::Launcher(raw, dims) => self.read_inputs(raw, dims),
            Input::Simulation(args) => self.read_json_inputs(args, &Default::default()),
            Input::Machine(_) if self.extent_signature.is_some() => {
                Err(self.input_failure("machine queries require concrete input extents".into()))
            }
            Input::Machine(args) => {
                Ok((args.to_vec(), Cow::Borrowed(self.output_kinds.as_slice())))
            }
        };
        if RECORD {
            record(ScalarEvent::Admission(Progress::Finished(
                inputs.as_ref().err().map(|error| error.class),
            )));
        }
        let (inputs, output_kinds) = inputs?;
        let optimize = !mode.reference
            && self
                .optimization_refusal(provider.as_deref(), mode.limits, inspect || RECORD)
                .is_none();
        let mut meter = limits::Meter::new(mode.limits);
        meter.admit(self.slots.len(), &inputs, self.signature.as_ref())?;
        // Fused maps still reserve every source slot. Construct empty
        // slots directly instead of cloning a general Scalar per slot.
        let mut values = Vec::with_capacity(self.slots.len());
        values.resize_with(self.slots.len(), || Scalar::Unit);
        values[0] = inputs.first().cloned().unwrap_or(Scalar::Unit);
        let mut run = Evaluation {
            inputs: Cow::Borrowed(&inputs),
            values,
            warnings: self.lints.clone(),
            output: inspect.then(String::new),
            provider,
            reference: mode.reference || mode.limits.enabled(),
            optimize,
            tasks: tasks::Tasks::default(),
            task_checkpoint: None,
            worker: false,
            meter,
            fold_indexes: Default::default(),
            depth: 0,
        };
        if RECORD {
            record(ScalarEvent::Entry(Progress::Enter(None)));
        }
        let record = &mut observer(&mut record);
        let body = self.evaluate_steps::<RECORD>(0..self.steps.len(), &mut run, record);
        if RECORD {
            record(ScalarEvent::Entry(Progress::Finished(
                body.as_ref().err().and_then(Exit::failure_class),
            )));
        }
        match body {
            Ok(()) => {}
            Err(Exit::Failure(failure)) => return Err(failure),
            Err(Exit::Cancelled) => {
                assert!(run.tasks.stopped, "root execution cannot be cancelled");
                return Err(ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    crate::modules::STOPPED,
                    "the program was asked to stop",
                ));
            }
            Err(
                Exit::Blocked(_)
                | Exit::Yielded
                | Exit::Sleeping(_)
                | Exit::Waiting(_)
                | Exit::JoiningGroup(_),
            ) => {
                unreachable!("root execution is not resumable")
            }
            Err(Exit::Return(value)) => {
                let Layout::Leaf(id) = self.result_layout else {
                    unreachable!("checked Result return");
                };
                run.values[id] = value;
            }
        }
        if RECORD {
            record(ScalarEvent::ResultValidation(Progress::Enter(None)));
        }
        let checked = self.check_outputs(&run.values, &output_kinds);
        if RECORD {
            record(ScalarEvent::ResultValidation(Progress::Finished(
                checked.as_ref().err().map(|error| error.class),
            )));
        }
        checked?;
        finish(run)
    }

    fn check_entry_result(&self, values: &[Scalar]) -> Result<(), ExecutionFailure> {
        if let Layout::Leaf(id) = self.result_layout
            && let Scalar::Result(Err(error)) = &values[id]
        {
            if let Scalar::IoError(IoFailure {
                diagnostic: Some(failure),
                report_at_entry: true,
                ..
            }) = error.as_ref()
            {
                return Err(failure.as_ref().clone());
            }
            let class = if matches!(
                error.as_ref(),
                Scalar::IoError(_) | Scalar::RandomSeedError(_) | Scalar::EntropyError(_)
            ) {
                FailureClass::HostOperation
            } else {
                FailureClass::ReturnedError
            };
            let mut failure =
                ExecutionFailure::new(class, "result", format!("entry returned Err({error})"));
            failure.declaration = self.signature.clone().map(Box::new);
            if matches!(self.output_kinds.as_slice(), [Kind::Result(_, err)] if matches!(err.as_ref(), Kind::ErrorSet(_)))
                && let Some(origin) = error_sets::io_origin(error)
            {
                failure.related = origin
                    .declaration
                    .iter()
                    .chain(&origin.call)
                    .map(|span| span.as_ref().clone())
                    .chain(origin.related.iter().cloned())
                    .collect();
                failure.cleanup = origin.cleanup.clone();
            }
            return Err(failure);
        }
        Ok(())
    }

    fn render(
        &self,
        run: Evaluation<'_, '_, '_>,
        entry: bool,
        simulation: bool,
    ) -> Result<Evaluated, ExecutionFailure> {
        if entry {
            self.check_entry_result(&run.values)?;
        }
        let mut output = run.output.unwrap_or_default();
        output.push_str(&crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |id| run.values[*id].to_string(),
        ));
        let result = match (simulation, &self.result_layout) {
            (true, Layout::Leaf(id)) => match &run.values[*id] {
                Scalar::Result(result) => Some(result.as_ref().map(|_| ()).map_err(|error| {
                    crate::simulation::ReturnedError {
                        display: error.to_string(),
                        io: match error.as_ref() {
                            Scalar::IoError(failure) => Some(failure.error),
                            _ => None,
                        },
                    }
                })),
                _ => None,
            },
            _ => None,
        };
        Ok((output, run.warnings, result))
    }

    fn input_failure(&self, message: String) -> ExecutionFailure {
        let mut failure = ExecutionFailure::new(FailureClass::Precondition, "input", message);
        failure.declaration = self.signature.clone().map(Box::new);
        failure
    }

    /// The axes of every argument, and whether it holds integers, if the entry
    /// has an array and all arguments are numbers or arrays of numbers.
    fn number_axes(&self) -> Option<(Vec<Vec<String>>, Vec<bool>)> {
        if !self
            .inputs
            .iter()
            .any(|kind| matches!(kind, Kind::Dense(..)))
        {
            return None;
        }
        let names = self
            .extent_signature
            .as_ref()
            .map(symbolic::Entry::input_names);
        let mut axes = Vec::new();
        let mut whole = Vec::new();
        for (at, kind) in self.inputs.iter().enumerate() {
            let (element, mut shape) = match kind {
                Kind::Dense(element, shape) => (
                    element.as_ref(),
                    shape
                        .iter()
                        .map(|axis| axis.map_or_else(|| "_".into(), |n| n.to_string()))
                        .collect(),
                ),
                kind => (kind, Vec::new()),
            };
            if !element.numeric() {
                return None;
            }
            for extent in names.iter().flat_map(|names| &names[at]) {
                shape[extent.axis] = extent.name.clone();
            }
            axes.push(shape);
            whole.push(element.whole());
        }
        Some((axes, whole))
    }

    /// Whether the entry reads plain numbers into arrays, and `--dims`.
    pub(crate) fn takes_dims(&self) -> bool {
        self.number_axes().is_some()
    }

    fn read_inputs(
        &self,
        raw: &str,
        dims: &str,
    ) -> Result<(Vec<Scalar>, Cow<'_, [Kind]>), ExecutionFailure> {
        use crate::vector_input;
        let precondition = |message| self.input_failure(message);
        if self.inputs.iter().any(Kind::needs_interpreter) {
            let (listed, lengths) = match self.number_axes() {
                Some((axes, whole)) => {
                    let axes: Vec<Vec<_>> = axes
                        .iter()
                        .map(|axes| axes.iter().map(String::as_str).collect())
                        .collect();
                    let axes: Vec<_> = axes.iter().map(Vec::as_slice).collect();
                    vector_input::plain_list(raw, &axes, &whole, dims).map_err(precondition)?
                }
                None => Default::default(),
            };
            let raw = listed.as_deref().unwrap_or(raw);
            let json = serde_json::from_str::<Vec<serde_json::Value>>(raw).map_err(|error| {
                precondition(format!("expected a JSON argument array: {error}"))
            })?;
            self.read_json_inputs(&json, &lengths)
        } else {
            let words = match vector_input::list_words(raw) {
                Some(words) => words.map_err(precondition)?,
                None => raw.split_whitespace().collect(),
            };
            Self::parse_inputs(&self.inputs, &words, |kind, word| {
                runtime::input(kind.clone(), word)
            })
            .map(|inputs| (inputs, Cow::Borrowed(self.output_kinds.as_slice())))
            .map_err(precondition)
        }
    }

    fn read_json_inputs(
        &self,
        args: &[serde_json::Value],
        lengths: &crate::vector_input::Lengths,
    ) -> Result<(Vec<Scalar>, Cow<'_, [Kind]>), ExecutionFailure> {
        let resolve = || {
            if let Some(signature) = &self.extent_signature
                && args.len() == self.inputs.len()
            {
                let dimensions = signature.bind(args, lengths)?;
                let input_kinds = signature.input_kinds(Some(&dimensions))?;
                let values = Self::parse_inputs(&input_kinds, args, text::input)?;
                let result = signature.result_kinds(Some(&dimensions))?;
                let mut output_kinds = Vec::new();
                let matches = self
                    .result_layout
                    .matches_subtrees(&result, &mut |_, subtree| {
                        output_kinds
                            .push(Kind::from_layout(subtree, |kind| Some(kind.clone())).unwrap());
                        true
                    });
                debug_assert!(matches, "result layout checked during lowering");
                return Ok((values, Cow::Owned(output_kinds)));
            }
            let values = Self::parse_inputs(&self.inputs, args, text::input)?;
            Ok((values, Cow::Borrowed(self.output_kinds.as_slice())))
        };
        resolve().map_err(|message| self.input_failure(message))
    }

    fn check_outputs(&self, values: &[Scalar], kinds: &[Kind]) -> Result<(), ExecutionFailure> {
        for ((name, id), kind) in self.outputs.iter().zip(kinds) {
            if !self.ranges.is_empty()
                && let Some(range) = ranges::long_in(&values[*id])
            {
                let mut failure = ranges::too_long("result", range);
                failure.declaration = self.signature.clone().map(Box::new);
                return Err(failure);
            }
            collections::check_value(&values[*id], kind).map_err(|error| {
                let mut failure = ExecutionFailure::new(
                    FailureClass::Postcondition,
                    "result",
                    format!("{name}: {error}"),
                );
                failure.declaration = self.signature.clone().map(Box::new);
                failure
            })?;
        }
        Ok(())
    }

    fn parse_inputs<T>(
        inputs: &[Kind],
        args: &[T],
        parse: impl Fn(&Kind, &T) -> Result<Scalar, String>,
    ) -> Result<Vec<Scalar>, String> {
        if args.len() != inputs.len() {
            return Err(format!(
                "expected {} scalar arguments, got {}",
                inputs.len(),
                args.len()
            ));
        }
        inputs
            .iter()
            .zip(args)
            .enumerate()
            .map(|(i, (kind, arg))| {
                parse(kind, arg).map_err(|e| format!("argument {}: {e}", i + 1))
            })
            .collect()
    }

    /// Whether generated code binds this step to a reference. Values never
    /// change, so a part or another name of one needs no copy. Numbers are
    /// bound to storage that is never dropped. Tasks may outlive the block
    /// that starts them, so programs with tasks own every value.
    fn rust_borrows(&self, step: usize, structured: bool) -> bool {
        let op = &self.steps[step].op;
        !structured
            && !matches!(op, ScalarOp::WithFile { .. })
            && (self.slots[step + 1].is_copy()
                || (self.folds.value(step + 1).is_none()
                    && match op {
                        ScalarOp::Argument(_)
                        | ScalarOp::Field(_)
                        | ScalarOp::MatchProject(_)
                        | ScalarOp::Ascribe(..)
                        | ScalarOp::Constant(Scalar::String(_), _)
                        | ScalarOp::Sum(Sum::Propagate) => true,
                        ScalarOp::Construct(_, args) => args.is_empty(),
                        _ => false,
                    }))
    }

    fn number_literal(&self, id: usize) -> Option<String> {
        // Inputs of a measured expression must not become constants in it.
        if self.measured.is_some_and(|start| id <= start) {
            return None;
        }
        match &self.steps[id.checked_sub(1)?].op {
            ScalarOp::Constant(value @ (Scalar::Int(_) | Scalar::Real(_)), _) => {
                Some(format!("Scalar::{value:?}"))
            }
            _ => None,
        }
    }

    /// Generated code for a binary operation, and whether it returns a
    /// `Result`. Operands of one number type skip the general routine.
    fn rust_binary(
        &self,
        op: Binary,
        src: usize,
        rhs: usize,
        kind: &Kind,
    ) -> (String, bool) {
        let number = match (&self.slots[src], &self.slots[rhs]) {
            (a, b) if a.whole() && b.whole() => Some("int"),
            (Kind::Real, Kind::Real) => Some("real"),
            _ => None,
        };
        let symbol = match op {
            Binary::Add => "+",
            Binary::Sub => "-",
            Binary::Mul => "*",
            Binary::Equal => "==",
            Binary::Unequal => "!=",
            Binary::Less => "<",
            Binary::LessEqual => "<=",
            Binary::Greater => ">",
            Binary::GreaterEqual => ">=",
            Binary::Div | Binary::Quotient | Binary::QuotientResult => "",
        };
        let equality = matches!(op, Binary::Equal | Binary::Unequal);
        let length = |id| self.rust_length(id, kind);
        match number {
            Some(ty) if equality || op.is_order() => (
                format!("Scalar::Bool(v{src}.as_{ty}() {symbol} v{rhs}.as_{ty}())"),
                false,
            ),
            None if equality && self.slots[src].common(&self.slots[rhs]).is_none() => {
                let kind = self.slots[src]
                    .joined(&self.slots[rhs])
                    .expect("checked comparison")
                    .rust_ref();
                (
                    format!(
                        "Scalar::Bool(to_seq(&v{src}, {kind}) {symbol} to_seq(&v{rhs}, {kind}))"
                    ),
                    false,
                )
            }
            None if equality => (
                format!("Scalar::Bool(*(&v{src} as &Scalar) {symbol} *(&v{rhs} as &Scalar))"),
                false,
            ),
            None if op.is_order() => (
                format!("Scalar::Bool(Binary::{op:?}.test_order(v{src}.order(&v{rhs})))"),
                false,
            ),
            Some("int") if kind.integer() && kind.unbounded() && (!symbol.is_empty() || op == Binary::Quotient) => {
                (
                    format!(
                        "integer::arithmetic(Binary::{op:?}, &v{src}.as_int(), &v{rhs}.as_int()).map(Scalar::Int)"
                    ),
                    true,
                )
            }
            Some("int") if kind.unbounded() && (!symbol.is_empty() || op == Binary::Quotient) => {
                (
                    format!(
                        "Binary::{op:?}.checked_int(v{src}.as_int(), v{rhs}.as_int()).map(Scalar::Int)"
                    ),
                    true,
                )
            }
            Some("real") if *kind == Kind::Real && !symbol.is_empty() => (
                format!("finite_real(v{src}.as_real() {symbol} v{rhs}.as_real())"),
                true,
            ),
            _ => (
                format!(
                    "Binary::{op:?}.apply({}, {}, {})",
                    length(src).unwrap_or_else(|| self.rust_value(src)),
                    length(rhs).unwrap_or_else(|| self.rust_value(rhs)),
                    kind.rust()
                ),
                true,
            ),
        }
    }

    /// Whether arithmetic with this result reads slot `id`, a length, as F32.
    fn length_as_f32(&self, id: usize, result: &Kind) -> bool {
        *result.cell() == Kind::F32 && self.slots[id] == Kind::INT
    }

    /// Generated code for a length beside an F32, or None for another operand.
    fn rust_length(&self, id: usize, result: &Kind) -> Option<String> {
        self.length_as_f32(id, result)
            .then(|| format!("Scalar::F32(v{id}.as_int() as f32)"))
    }

    fn arithmetic_value(&self, values: &[Scalar], id: usize, step: usize) -> Scalar {
        match &values[id] {
            Scalar::Int(x)
                if self.length_as_f32(id, &self.slots[step + 1])
                    && let Ok(x) = x.word_or_error() =>
            {
                Scalar::F32(x as f32)
            }
            value => value.clone(),
        }
    }

    /// Generated code for an owned copy of a value.
    fn rust_value(&self, id: usize) -> String {
        rust_copy(format!("v{id}"), false, &self.slots[id])
    }

    /// Generated code that takes a block's result out of the block, without
    /// copying it when the block made it.
    fn rust_result(&self, block: &Block, structured: bool) -> String {
        let id = block.result;
        let made_here = id.checked_sub(1).is_some_and(|step| {
            block.steps.contains(&step)
                && !matches!(
                    self.steps[step].op,
                    ScalarOp::MapErrInput
                        | ScalarOp::MapItem
                        | ScalarOp::FoldItem
                        | ScalarOp::FoldState
                        | ScalarOp::PairInput(_)
                        | ScalarOp::LoopInput { .. }
                )
                && !self.rust_borrows(step, structured)
        });
        if made_here && !structured {
            format!("v{id}")
        } else {
            self.rust_value(id)
        }
    }

    fn rust_steps(
        &self,
        range: Range<usize>,
        code: &mut String,
        functions: &mut String,
        sites: &ScalarRust<'_, '_>,
        boundary: Option<usize>,
    ) {
        let structured = sites.structured;
        let mut checked = false;
        for i in self.block_steps(range) {
            let step = &self.steps[i];
            if matches!(
                step.op,
                ScalarOp::MapErrInput
                    | ScalarOp::MapItem
                    | ScalarOp::FoldItem
                    | ScalarOp::FoldState
                    | ScalarOp::PairInput(_)
                    | ScalarOp::LoopInput { .. }
            ) {
                continue; // Bound by the generated callback's caller.
            }
            if native_ssa::parts::Parts::of(self, &sites.readers, i).is_some() {
                continue; // `concatSeq` takes the parts from their own slots.
            }
            let src = step.src;
            let line = step.line;
            let kind = &self.slots[i + 1];
            let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
            let class = step.op.failure_class();
            // Only the scheduler and host operations can cancel a task, so the
            // last answer still holds after steps that only make a value.
            // Every check is a way out that drops all live values, which is
            // what `rustc` spends its time on in a long function.
            if structured && !checked {
                code.push_str("host.check()?;\n");
            }
            checked = step.op.only_makes_value();
            let borrowed = self.rust_borrows(i, structured);
            if borrowed {
                write!(code, "let v{}: &Scalar = ", i + 1).unwrap();
                if kind.is_copy() {
                    // Dropping a number does nothing, but the compiler cannot
                    // see that from the type.
                    code.push_str("&std::mem::ManuallyDrop::new(");
                }
            } else {
                write!(code, "let v{} = ", i + 1).unwrap();
            }
            if let Some(value) = self.folds.value(i + 1) {
                let close = if borrowed { ")" } else { "" };
                writeln!(code, "Scalar::{value:?}{close};").unwrap();
                continue;
            }
            #[cfg(test)]
            if let Some(kernels) = sites.task_kernels
                && kernels.emit_call(i, code, &site, step)
            {
                continue;
            }
            match &step.op {
                ScalarOp::Argument(index) if borrowed => write!(code, "&arg{index}").unwrap(),
                ScalarOp::Argument(index) => write!(code, "arg{index}.clone()").unwrap(),
                ScalarOp::Constant(Scalar::F32(x), _) => write!(code, "Scalar::F32({x:?}f32)").unwrap(),
                ScalarOp::Constant(Scalar::String(x), _) => {
                    let value = rust_once("Scalar", &format!("Scalar::String({x:?}.into())"));
                    code.push_str(&value);
                    if !borrowed {
                        code.push_str(".clone()");
                    }
                }
                ScalarOp::Constant(Scalar::Bytes(x), _) => {
                    write!(code, "Scalar::Bytes({:?}.as_slice().into())", &x[..]).unwrap()
                }
                ScalarOp::Constant(x, _) => write!(code, "Scalar::{x:?}").unwrap(),
                // An I64 stops as an I64. `apply` takes any number for an Int.
                ScalarOp::Unary(Unary::Neg) if *kind == Kind::I64 => write!(
                    code, "Binary::Sub.apply(Scalar::int(0), {}, {}).map_err(|e| {site}.fail(FailureClass::{class:?}, e).with_display_line({line}))?", self.rust_value(src), kind.rust()
                ).unwrap(),
                ScalarOp::Unary(op) => write!(
                    code, "Unary::{op:?}.apply({}).map_err(|e| {site}.fail(FailureClass::{class:?}, e).with_display_line({line}))?", self.rust_value(src)
                ).unwrap(),
                ScalarOp::Binary(op, rhs) if op.is_order() && matches!(kind, Kind::Dense(..)) =>
                    write!(code, "value_ops::mask(&v{src}, &v{rhs}, |a, b| Binary::{op:?}.test_order(a.order(b)), dense_volume).map_err(|e| {site}.fail(FailureClass::{class:?}, e))?").unwrap(),
                ScalarOp::Binary(op, rhs) => {
                    let (expr, fallible) = self.rust_binary(*op, src, *rhs, kind);
                    code.push_str(&expr);
                    if fallible {
                        write!(code, ".map_err(|e| {site}.fail(FailureClass::{class:?}, e).with_display_line({line}))?").unwrap();
                    }
                }
                ScalarOp::Elementwise(op, rhs) => {
                    let [a, b] = [src, *rhs]
                        .map(|id| self.rust_length(id, kind).unwrap_or_else(|| format!("v{id}")));
                    write!(
                        code, "value_ops::elementwise(Binary::{op:?}, &{a}, &{b}, &{}, dense_volume).map_err(|e| {site}.fail(FailureClass::{class:?}, e).with_display_line({line}))?", kind.cell().rust()
                    ).unwrap();
                }
                ScalarOp::Product(layout, _) => {
                    let label = |key: &str| {
                        rust_once("Arc<str>", &format!("{key:?}.into()")) + ".clone()"
                    };
                    code.push_str(&rust_product(layout, "Scalar", label, |&id| self.rust_value(id)));
                }
                ScalarOp::Collection(ids) => {
                    let cells = rust_cells(&ids.iter().map(|&id| self.rust_value(id)).collect::<Vec<_>>());
                    let literal = ids.iter().map(|&id| self.number_literal(id)).collect::<Option<Vec<_>>>();
                    match (kind, literal) {
                        // Literal numbers give the same array every time.
                        (Kind::Dense(_, shape), Some(literal)) if shape.len() == 1 => {
                            let value = format!("pack(&{}, &{shape:?}, false, dense_volume).expect(\"checked literal\")", rust_cells(&literal));
                            write!(code, "{}.clone()", rust_once("Scalar", &value)).unwrap();
                        }
                        (Kind::Dense(_, shape), _) => write!(code, "pack(&{cells}, &{shape:?}, false, dense_volume).map_err(|e| {site}.fail(FailureClass::{class:?},e))?").unwrap(),
                        (Kind::Seq(_), _) => write!(code, "{{let value = Scalar::Seq({cells}.into()); {}value}}", rust_check("&value", kind, &format!("{site}.fail(FailureClass::{class:?}, e)"))).unwrap(),
                        _ => unreachable!("checked collection type"),
                    }
                }
                ScalarOp::Text(TextOp::Length, _) => write!(code, "v{src}.length()").unwrap(),
                ScalarOp::Text(TextOp::ConcatSeq, _)
                    if let Some(parts) = src.checked_sub(1).and_then(|step| native_ssa::parts::Parts::of(self, &sites.readers, step)) =>
                {
                    let parts = parts.slots.iter().map(|id| format!("&v{id}")).collect::<Vec<_>>().join(", ");
                    write!(code, "value_ops::concat_seq::<&Scalar>(&[{parts}], {:?})", self.growing.get(&i)).unwrap();
                }
                ScalarOp::Text(TextOp::ConcatSeq, _) if *kind != Kind::Bytes => {
                    write!(code, "{{ let Scalar::Seq(parts) = &v{src} else {{ unreachable!() }}; value_ops::concat_seq(parts, {:?}) }}", self.growing.get(&i)).unwrap();
                }
                ScalarOp::Text(TextOp::Words, _) => write!(code, "v{src}.words(word_whitespace)").unwrap(),
                ScalarOp::Text(TextOp::Stack, _) => {
                    let Kind::Dense(_, shape) = kind else { unreachable!("checked stack type") };
                    write!(code, "{{let Scalar::Seq(items) = &v{src} else {{ unreachable!() }}; pack(items, &{shape:?}, true, dense_volume).map_err(|e| {site}.fail(FailureClass::{class:?},e))?}}").unwrap();
                }
                ScalarOp::Text(..) if native_effects::word_report(step, &self.slots[src]) => {
                    write!(code, "ordered::serialize_word_counts(&v{src})").unwrap();
                }
                ScalarOp::Text(op, args) => {
                    native_values::emit_text(code, *op, src, *args, kind, &site, class);
                }
                ScalarOp::ArrayStep(..) => unreachable!("an ArrayCall after type inference"),
                ScalarOp::ArrayCall(_, args) => {
                    let args = args.iter().map(|id| format!("&v{id}")).collect::<Vec<_>>().join(", ");
                    write!(code, "super::array_call_{i}::run(&[{args}]).map_err(|e| e.at_array_call({site}))?").unwrap();
                }
                ScalarOp::Field(key) => {
                    let index = self.slots[src].field(key).unwrap().0;
                    code.push_str(&rust_copy(format!("v{src}.field({index})"), borrowed, kind));
                }
                ScalarOp::RecordUpdate(updates) => {
                    let fields = updates.iter().map(|(label, id)| {
                        let (index, expected) = self.slots[src].field(label).expect("checked update field");
                        format!("({index}, &v{id} as &Scalar, {})", expected.rust_ref())
                    }).collect::<Vec<_>>().join(", ");
                    write!(code, "update_record(&v{src}, [{fields}]).map_err(|e| {site}.fail(FailureClass::{class:?},e))?").unwrap();
                }
                ScalarOp::Construct(ctor, args) => {
                    let cells = rust_cells(&args.iter().map(|&id| self.rust_value(id)).collect::<Vec<_>>());
                    code.push('{');
                    for (id, expected) in args.iter().zip(&ctor.checked_payload) {
                        code.push_str(&rust_check_from(&self.slots[*id], &format!("&v{id}"), expected, &format!("{site}.fail(FailureClass::{class:?}, e)")));
                    }
                    if args.is_empty() {
                        let value = format!("Scalar::Variant({}.clone(), {:?}.into(), [].into())", ctor.nominal.rust_ref(), ctor.case);
                        let clone = if borrowed { "" } else { ".clone()" };
                        write!(code, "{}{clone}}}", rust_once("Scalar", &value)).unwrap();
                    } else {
                        let case = rust_once("Arc<str>", &format!("{:?}.into()", ctor.case));
                        write!(code, "Scalar::Variant({}.clone(), {case}.clone(), {cells}.into())}}", ctor.nominal.rust_ref()).unwrap();
                    }
                }
                ScalarOp::Ascribe(..) => write!(code, "{{{}{}}}", rust_check_from(&self.slots[src], &format!("&v{src}"), kind, &format!("{site}.fail(FailureClass::{class:?}, e)")), rust_copy(format!("(&v{src})"), borrowed, kind)).unwrap(),
                ScalarOp::ToSeq => write!(code, "{{let value = to_seq(&v{src}, {}); {}value}}", kind.rust_ref(), rust_check("&value", kind, &format!("{site}.fail(FailureClass::{class:?}, e)"))).unwrap(),
                ScalarOp::MatchProject(field) => {
                    let index = field.native_index(&self.slots[src]);
                    code.push_str(&rust_copy(format!("v{src}.field({index})"), borrowed, kind));
                }
                ScalarOp::Match(_) => {
                    self.rust_match(i, code, functions, sites, boundary);
                }
                ScalarOp::Near { .. } | ScalarOp::ExpectFailure { .. } => unreachable!("tests are not compiled"),
                ScalarOp::Sum(_) | ScalarOp::Boundary(_) | ScalarOp::Contract { .. } | ScalarOp::MapErr { .. }
                | ScalarOp::Map { .. } | ScalarOp::TryFold { .. } | ScalarOp::Repeat(_)
                | ScalarOp::Transition { .. } | ScalarOp::Interpolate(_) | ScalarOp::Origin(_)
                | ScalarOp::WithFile { .. } =>
                    self.rust_control(i, code, functions, sites, boundary),
                _ if native_tasks::supports(&step.op) => self.rust_task_step(i, code, functions, sites, &site),
                ScalarOp::Host(..) | ScalarOp::Stream(_) => {
                    if structured {
                        code.push_str("host.with_binding(|host| -> Result<Scalar, NativeFailure> { Ok(");
                    }
                    native_effects::emit_step(code, step, &site);
                    if structured {
                        code.push_str(") })?");
                    }
                }
                ScalarOp::ReadUpTo { .. } =>
                    native_effects::emit_step(code, step, &site),
                ScalarOp::Task(..) | ScalarOp::TaskGroup(_) | ScalarOp::Channel(..)
                | ScalarOp::TaskPair(_) | ScalarOp::PairInput(_)
                | ScalarOp::MapErrInput
                | ScalarOp::MapItem | ScalarOp::FoldItem | ScalarOp::FoldState | ScalarOp::ParSum
                | ScalarOp::Recurse(..)
                | ScalarOp::LoopInput { .. } => unreachable!("interpreter-only operation"),
                ScalarOp::Select { arms: [yes, no] } => {
                    writeln!(code, "if v{src}.boolean() {{").unwrap();
                    self.rust_steps(yes.steps.clone(), code, functions, sites, boundary);
                    writeln!(code, "{}\n}} else {{", self.rust_result(yes, structured)).unwrap();
                    self.rust_steps(no.steps.clone(), code, functions, sites, boundary);
                    write!(code, "{}\n}}", self.rust_result(no, structured)).unwrap();
                }
                ScalarOp::Logical { rhs, and } => {
                    writeln!(code, "if v{src}.boolean() == {and} {{").unwrap();
                    self.rust_steps(rhs.steps.clone(), code, functions, sites, boundary);
                    write!(code, "{}\n}} else {{ {} }}", self.rust_result(rhs, structured), self.rust_value(src)).unwrap();
                }
                ScalarOp::Chain(links) => {
                    writeln!(code, "'chain{i}: {{").unwrap();
                    let mut previous = src;
                    for link in links {
                        writeln!(code, "if !v{previous}.boolean() {{ break 'chain{i} Scalar::Bool(false); }}").unwrap();
                        self.rust_steps(link.steps.clone(), code, functions, sites, boundary);
                        previous = link.result;
                    }
                    write!(code, "{}\n}}", self.rust_value(previous)).unwrap();
                }
            }
            code.push_str(if borrowed && kind.is_copy() {
                ");\n"
            } else {
                ";\n"
            });
            if self.array_reads.contains(&i) && *kind != Kind::Bool {
                let v = i + 1;
                writeln!(code, "let v{v} = to_seq(&v{v}, {});", kind.rust_ref()).unwrap();
            }
            if matches!(
                step.op,
                ScalarOp::Host(..)
                    | ScalarOp::Stream(_)
                    | ScalarOp::WithFile { .. }
                    | ScalarOp::ReadUpTo { .. }
            ) && !native_tasks::supports(&step.op)
            {
                let check = if structured {
                    "host.with_binding(|host| host.provider.check_simulation())?"
                } else {
                    "host.provider.check_simulation()?"
                };
                writeln!(code, "#[cfg(tessera_simulation)] {check};").unwrap();
            }
        }
    }

    pub(crate) fn linked_rust(
        &self,
        linked: &crate::modules::Linked,
    ) -> Result<super::native::CpuArtifact, String> {
        self.rust(&super::native::Sites(Some(linked)))
    }

    /// Time the steps from `start`. Each call gets its own copy of the values
    /// bound before it, made outside the timed part and hidden from the
    /// optimizer. Freeing the result is timed.
    fn rust_measure(
        &self,
        start: usize,
        code: &mut String,
        functions: &mut String,
        emitter: &ScalarRust<'_, '_>,
    ) {
        let measure = self.steps.len() - 1;
        let mut measured = String::new();
        self.rust_steps(start..measure, &mut measured, functions, emitter, None);
        let result = self.steps[measure].src;
        let used: std::collections::BTreeSet<&str> = measured
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .collect();
        let inputs: Vec<usize> = self
            .block_steps(0..start)
            .map(|step| step + 1)
            .filter(|&id| id == result || used.contains(format!("v{id}").as_str()))
            .collect();
        let borrowed = |id: usize| self.rust_borrows(id - 1, emitter.structured);
        let copies = inputs.iter().map(|&id| {
            let value = if borrowed(id) { "(*v" } else { "(v" };
            format!("{value}{id}).clone(), ")
        });
        let names = inputs.iter().map(|id| format!("v{id}, "));
        writeln!(
            code,
            "let output = super::bench::samples(|calls| {{
let copies: Vec<_> = (0..calls).map(|_| ({})).collect();
let copies = std::hint::black_box(copies);
let started = std::time::Instant::now();
for ({}) in copies {{
let mut warnings: Vec<String> = Vec::new();",
            copies.collect::<String>(),
            names.collect::<String>()
        )
        .unwrap();
        for &id in inputs.iter().filter(|&&id| borrowed(id)) {
            writeln!(code, "let v{id}: &Scalar = &v{id};").unwrap();
        }
        writeln!(
            code,
            "{measured}std::hint::black_box(&v{result});
}}
Ok(started.elapsed().as_nanos() as u64)
}})?;"
        )
        .unwrap();
    }

    pub(super) fn rust(
        &self,
        sites: &super::native::Sites<'_>,
    ) -> Result<super::native::CpuArtifact, String> {
        self.rust_mode(
            sites,
            None,
            None,
            None,
            #[cfg(test)]
            None,
        )
    }

    fn rust_mode(
        &self,
        sites: &super::native::Sites<'_>,
        packages: Option<&[EffectGrants]>,
        replay_only: Option<bool>,
        durable: Option<&crate::durable::Plan>,
        #[cfg(test)] task_kernels: Option<&TaskKernels>,
    ) -> Result<super::native::CpuArtifact, String> {
        let ordered = packages.is_some();
        let host_types = ordered || durable.is_some();
        let structured = ordered && self.native_tasks();
        if let Some((name, recursive)) = self.first_call() {
            let why = if recursive {
                "calls itself"
            } else {
                "is compiled once and called, because the program is too large with every call expanded"
            };
            return Err(format!(
                "'{name}' {why}, and native builds do not support that yet; use tessera run"
            ));
        }
        if let Some(step) = self.steps.iter().find(|step| {
            matches!(
                step.op,
                ScalarOp::Map { parallel: true, .. } | ScalarOp::ParSum
            )
        }) {
            return Err(format!(
                "{} requires the CPU interpreter; native kernels are unavailable",
                step.op.name()
            ));
        }
        if self.has_secret_data() {
            return Err(
                "Secret data requires the CPU scalar interpreter; native kernels are unavailable"
                    .into(),
            );
        }
        if let Some(step) = self
            .steps
            .iter()
            .rev()
            .find(|step| matches!(&step.op, ScalarOp::Origin(op) if !op.native_supported()))
        {
            return Err(format!(
                "{} requires the CPU interpreter; native kernels are unavailable",
                step.op.name()
            ));
        }
        let json_inputs = self.inputs.iter().any(Kind::needs_interpreter);
        if self.inputs.iter().any(|kind| !kind.native_value(false, true))
            || self
                .inputs
                .iter()
                .chain(&self.output_kinds)
                .any(|kind| kind.contains_brand(None))
            || self
                .slots
                .iter()
                .chain(&self.output_kinds)
                .any(|kind| !kind.native_value(host_types, true))
            || self.steps.iter().any(|step| {
                (matches!(
                    step.op,
                    ScalarOp::Host(..)
                        | ScalarOp::Task(..)
                        | ScalarOp::TaskGroup(_)
                        | ScalarOp::TaskPair(_)
                        | ScalarOp::Channel(..)
                        | ScalarOp::WithFile { .. }
                        | ScalarOp::ReadUpTo { .. }
                        | ScalarOp::Stream(_)
                ) && !(ordered && native_effects::supports(&step.op)
                    || durable.is_some() && matches!(step.op, ScalarOp::Host(HostOp::Time(_), _))))
                    || matches!(&step.op, ScalarOp::Repeat(repeat)
                    if !matches!(repeat.kind, Repetition::Fold | Repetition::FoldWhile
                        | Repetition::For | Repetition::Scan | Repetition::Iterate | Repetition::LoopFuel
                        | Repetition::SegmentScan | Repetition::SegmentReduce))
                    || matches!(&step.op, ScalarOp::Construct(ctor, _)
                    if ctor.checked_payload.iter().any(|kind| !kind.native_value(host_types, true)))
            })
        {
            return Err(
                "this entry uses inputs or operations that require the CPU interpreter; native kernels are unavailable".into(),
            );
        }
        if let Some(op) = self.steps.iter().find_map(|step| match step.op {
            ScalarOp::Text(op, _)
                if !native_values::supports_text(op)
                    && !(ordered && native_effects::word_report(step, &self.slots[step.src])) =>
            {
                Some(op)
            }
            _ => None,
        }) {
            return Err(format!(
                "{} is not available in standalone scalar CPU builds",
                op.name()
            ));
        }
        if let Some(name) = self.steps.iter().find_map(|step| match &step.op {
            ScalarOp::ArrayCall(call, _) => call.operation(),
            _ => None,
        }) {
            return Err(format!(
                "builds with Rust do not support the operation '{name}' in a function that has more than arrays; build with --backend cranelift, or give the operation a function of its own"
            ));
        }
        let mut artifact = super::native::CpuArtifact::default();
        artifact
            .rust
            .push_str("#![allow(dead_code, unused_imports, unused_labels, unused_mut, unused_parens, unused_variables)]\n");
        artifact.checked_stdio();
        artifact.array_view();
        artifact.include_shared(structured);
        if self.measured.is_some() {
            artifact.include(
                "bench",
                &["mod bench {\n", include_str!("../bench_runtime.rs"), "}\n"],
            );
        }
        for (index, step) in self.steps.iter().enumerate() {
            if let ScalarOp::ArrayCall(call, _) = &step.op {
                call.rust(&mut artifact, index);
            }
        }
        if ordered {
            native_effects::include_host(&mut artifact, self, replay_only.is_some());
        } else {
            artifact.rust.push_str(
                "type IoDiagnostic = std::convert::Infallible;\n\
                 mod streams { pub type Stream = std::convert::Infallible; }\n",
            );
        }
        let code = &mut artifact.rust;
        code.push_str(
            "mod crypto {\n\
                 pub type EntropyError = std::convert::Infallible;\n\
                 pub type SecretBytes = std::convert::Infallible;\n\
                 pub type SigningKey = std::convert::Infallible;\n\
             }\n",
        );
        let random = self
            .inputs
            .iter()
            .any(|kind| !kind.native_value(false, false))
            || self
                .slots
                .iter()
                .chain(&self.output_kinds)
                .any(|kind| !kind.native_value(host_types, false));
        native_values::include_random(&mut artifact, random, json_inputs);
        if self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Text(TextOp::Sha256Hex, _)))
        {
            native_values::include_sha256(&mut artifact);
        }
        let json_primitives = self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Text(TextOp::Json(_), _)));
        let byte_chunks = self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Text(TextOp::ByteStorage(_), _)));
        let schema = self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Text(TextOp::Schema(_), _)));
        native_values::include_json(
            &mut artifact,
            json_primitives,
            byte_chunks,
            json_inputs,
            self.extent_signature.is_some(),
            schema,
        );
        if schema {
            artifact.include(
                "scalar_ordered_json_schema",
                &[
                    "\nmod schema {\n",
                    include_str!("scalars/schema/codec.rs"),
                    include_str!("scalars/schema/runtime.rs"),
                    "\n}\n",
                ],
            );
        }
        if structured {
            native_tasks::include_scheduler(&mut artifact);
        } else if host_types {
            artifact
                .rust
                .push_str("\ntype ExecutionFailure = NativeFailure;\n");
        }
        if host_types && !ordered {
            artifact.rust.push_str(concat!(
                "mod modules {\npub(crate) mod stop_request {\n",
                include_str!("../modules/stop_request.rs"),
                "\n}\npub(crate) mod stop {\n",
                include_str!("../modules/no_stop.rs"),
                "\n}\n}\n",
            ));
        }
        let code = &mut artifact.rust;
        let site = sites.site("input", self.signature.clone(), None);
        writeln!(
            code,
            "const INPUT_SITE: Site = {site};\nmod integer {{\n{}}}",
            include_str!("scalars/integer_word.rs")
        )
        .unwrap();
        artifact.ratio();
        artifact.include(
            "scalar_values",
            &[
                "mod table_storage {\n",
                include_str!("scalars/table_storage.rs"),
                "\n}\nmod items {\n",
                include_str!("scalars/items.rs"),
                "\n}\nmod texts {\n",
                include_str!("scalars/texts.rs"),
                "\n}\nmod time_values {\n",
                include_str!("../modules/time_values.rs"),
                if host_types { "\nmod wall_clock {\n" } else { "" },
                if host_types { include_str!("../modules/wall_clock.rs") } else { "" },
                if host_types { "\n}\nmod monotonic_clock {\n" } else { "" },
                if host_types { include_str!("../modules/monotonic_clock.rs") } else { "" },
                if host_types { "\n}\nmod timestamp_text {\n" } else { "" },
                if host_types { include_str!("../modules/timestamp_text.rs") } else { "" },
                if host_types { "\n}\nmod clock {\n" } else { "" },
                if host_types { include_str!("../modules/time.rs") } else { "" },
                if host_types {
                    "\n}\npub(crate) use clock::{SystemClock, VirtualClock};\n\
                    pub(crate) fn sleep_duration(d: Duration) -> Result<std::time::Duration, crate::NativeFailure> { d.for_sleep() }\n"
                } else { "" },
                "\n}\nmod scalar {\n",
                include_str!("scalars/runtime.rs"),
                "\nuse super::{FailureClass, INPUT_SITE, NativeFailure, Site};\n",
                "\nuse super::{items, scalar as runtime, table_storage, texts, json};\nmod value_ops {\n",
                include_str!("scalars/value_ops.rs"),
                "\n}\nmod equality {\n",
                include_str!("scalars/equality.rs"),
                "\n}\n",
                include_str!("scalars/dense_runtime.rs"),
                r#"
macro_rules! copies {
    ($($name:ident $get:ident $case:ident $ty:ty),*) => {
        impl Scalar {
            $(#[inline(always)]
            fn $name(&self) -> Self {
                let Self::$case(value) = self else { unreachable!("checked number") };
                Self::$case(*value)
            }
            #[inline(always)]
            fn $get(&self) -> $ty {
                let Self::$case(value) = self else { unreachable!("checked number") };
                *value
            })*
        }
    };
}
copies!(copy_int as_int Int i64, copy_real as_real Real f64, copy_f32 as_f32 F32 f32, copy_bool as_bool Bool bool);
pub(super) fn dense_volume(shape: &[usize]) -> Result<usize, String> {
    use super::array_view::{ViewError, element_count};
    element_count(shape).map_err(|error| match error {
        ViewError::Overflow => "array element count overflow".into(),
        error => error.to_string(),
    })
}
"#,
            ],
        );
        if self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Text(TextOp::Table(_), _)))
        {
            native_values::include_tables(&mut artifact);
        }
        if self.steps.iter().any(|step| {
            matches!(
                step.op,
                ScalarOp::Text(TextOp::Lower, _) | ScalarOp::Stream(StreamOp::WordFrequencies(_))
            )
        }) {
            native_values::include_lowercase(&mut artifact);
        }
        if ordered {
            native_effects::include_scalars(&mut artifact, self);
        }
        if self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Origin(_)))
        {
            artifact.include(
                "scalar_row_origins",
                &[
                    "\nmod origin_runtime {\n",
                    include_str!("scalars/origin_runtime.rs"),
                    "\n}\n",
                ],
            );
        }
        if structured {
            artifact.rust.push_str("\nmod native_tasks {\n");
            artifact
                .rust
                .push_str(include_str!("scalars/native_task_runtime.rs"));
            artifact.rust.push_str("\nmod groups {\n");
            artifact
                .rust
                .push_str(include_str!("scalars/native_group_runtime.rs"));
            artifact.rust.push_str("\n}\n");
            artifact.rust.push_str("\nmod brackets {\n");
            artifact
                .rust
                .push_str(include_str!("scalars/native_bracket_runtime.rs"));
            artifact.rust.push_str("\n}\n");
            artifact.rust.push_str("\nmod serve {\n");
            artifact
                .rust
                .push_str(include_str!("scalars/native_serve_runtime.rs"));
            artifact.rust.push_str("\n}\n");
            if self.native_network() {
                artifact.rust.push_str("\nmod sockets {\n");
                artifact
                    .rust
                    .push_str(include_str!("scalars/native_socket_runtime.rs"));
                artifact.rust.push_str("\n}\n");
            }
            artifact.rust.push_str("\n}\n");
        }
        let code = &mut artifact.rust;
        let whitespace =
            icu_properties::CodePointSetData::new::<icu_properties::props::WhiteSpace>()
                .iter_ranges()
                .map(|range| format!("{}..={}", range.start(), range.end()))
                .collect::<Vec<_>>()
                .join(" | ");
        writeln!(
            code,
            "fn word_whitespace(ch: char) -> bool {{ matches!(ch as u32, {whitespace}) }}"
        )
        .unwrap();
        if let Some(durable) = durable {
            self.rust_durable_frames(&mut artifact, sites, durable)?;
            return Ok(artifact);
        }
        #[cfg(test)]
        if let Some(kernels) = task_kernels {
            kernels.declare_calls(code);
        }
        let host = if ordered {
            ", mut host: &mut crate::modules::Bindings<'_>"
        } else {
            ""
        };
        writeln!(
            code,
            "\npub fn run(raw: &str{host}) -> Result<(String, Vec<String>), NativeFailure> {{"
        )
        .unwrap();
        code.push_str(if ordered {
            "let dims = \"\";\n"
        } else {
            "run_dims(raw, \"\")\n}\n\n\
             pub fn run_dims(raw: &str, dims: &str) -> Result<(String, Vec<String>), NativeFailure> {\n"
        });
        let output_kinds = self.extent_signature.as_ref().map_or_else(
            || self.output_kinds.iter().map(Kind::rust).collect(),
            |entry| entry.native_outputs(&self.result_layout),
        );
        self.rust_input(code, &output_kinds);
        self.rust_warnings(code);
        if structured {
            let pairs = self.handles_stop();
            writeln!(
                code,
                "native_tasks::run(host, warnings, {pairs}, |host| async move {{"
            )
            .unwrap();
        }
        let entry_result = self.rust_entry_result();
        // The outer evaluator catches propagation even if the entry's
        // result boundary was not explicitly represented in its graph.
        let entry_label = self.steps.len();
        if let Some(id) = entry_result {
            writeln!(code, "let v{id} = 'result{entry_label}: {{").unwrap();
        }
        let mut functions = String::new();
        let emitter = ScalarRust {
            sites,
            readers: native_ssa::readers::Readers::new(self),
            structured,
            #[cfg(test)]
            task_kernels,
        };
        self.rust_steps(
            0..self.measured.unwrap_or(self.steps.len()),
            code,
            &mut functions,
            &emitter,
            entry_result.map(|_| entry_label),
        );
        if let Some(start) = self.measured {
            self.rust_measure(start, code, &mut functions, &emitter);
        }
        if let Some(id) = entry_result {
            writeln!(code, "v{id}.clone()\n}};").unwrap();
        }
        if self.measured.is_none() {
            self.rust_output(code, sites, &output_kinds, ordered);
        }
        if structured {
            writeln!(code, "Ok(output)\n}})\n}}\n{functions}").unwrap();
        } else {
            writeln!(code, "Ok((output, warnings))\n}}\n{functions}").unwrap();
        }
        let constants = share_constants(code, structured);
        code.push_str(&constants);
        if let Some(packages) = packages {
            native_effects::driver(&mut artifact, self, sites, packages, replay_only);
            return Ok(artifact);
        }
        artifact.rust.push_str("}\n");
        writeln!(
            artifact.rust,
            "const TAKES_INPUT: bool = {};\nconst TAKES_DIMS: bool = {};",
            self.takes_input(),
            self.takes_dims()
        )
        .unwrap();
        artifact.include("scalar_driver", &[
            r#"
pub fn kernel_with_warnings(raw: &str) -> Result<(String, Vec<String>), String> {
    scalar::run(raw).map_err(|e| e.to_string())
}
pub fn kernel(raw: &str) -> Option<String> {
    kernel_with_warnings(raw).ok().map(|(output, _)| output)
}
fn main() -> std::process::ExitCode {
    native_main(|args| {
        let dims = match args {
            [] => "",
            [flag, dims] if TAKES_DIMS && flag == "--dims" => dims,
            _ => return Err(INPUT_SITE.fail(FailureClass::Diagnostic, "scalar kernels take arguments from stdin")),
        };
        // Reject piped input that the program does not take, but do not wait
        // for a terminal to send some.
        let read = if TAKES_INPUT || !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            std::io::read_to_string(std::io::stdin())
        } else {
            Ok(String::new())
        };
        let raw = read.map_err(|error| {
            NativeFailure::new(FailureClass::Diagnostic, "", error.to_string())
                .with_json_message(format!("input -: {error}"))
        })?;
        let (output, warnings) = scalar::run_dims(&raw, dims)?;
        for warning in warnings {
            eprintln!("warning: {warning}");
        }
        Ok(output)
    })
}
"#,
        ]);
        Ok(artifact)
    }

    pub(crate) fn takes_input(&self) -> bool {
        !self.inputs.is_empty()
    }

    fn rust_input(&self, code: &mut String, output_kinds: &[String]) {
        let n = self.inputs.len();
        if self.inputs.iter().any(Kind::needs_interpreter) {
            if let Some((axes, whole)) = self.number_axes() {
                let axes = axes
                    .iter()
                    .map(|axes| format!("&{axes:?}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    code,
                    "let (listed, given) = crate::vector_input::plain_list(raw, &[{axes}], &{whole:?}, dims)\n\
                         .map_err(|why| INPUT_SITE.fail(FailureClass::Precondition, why))?;\n\
                     let raw = listed.as_deref().unwrap_or(raw);"
                )
                .unwrap();
            }
            code.push_str(
                r#"
let argument_failure = |error: json::ArgumentError| {
    let failure = INPUT_SITE.fail(FailureClass::Precondition, error.message);
    match error.detail {
        Some(detail) => failure.with_json_message(detail),
        None => failure,
    }
};
"#,
            );
            if let Some(entry) = &self.extent_signature {
                code.push_str(
                    "let admission = |e: String| INPUT_SITE.fail(FailureClass::Precondition, e);\n",
                );
                code.push_str(&entry.native_input(self.takes_dims()));
                for (i, kind) in output_kinds.iter().enumerate() {
                    writeln!(code, "let output_kind_{i} = {kind};").unwrap();
                }
            } else {
                let kinds = self
                    .inputs
                    .iter()
                    .map(Kind::rust)
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    code,
                    "let values = json::arguments(raw, &[{kinds}]).map_err(argument_failure)?;"
                )
                .unwrap();
            }
            writeln!(
                code,
                "let [{}]: [Scalar; {n}] = values.try_into().expect(\"checked argument count\");",
                (0..n)
                    .map(|i| format!("arg{i}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .unwrap();
        } else {
            code.push_str(
                "let words = match crate::vector_input::list_words(raw) {\n\
                     Some(words) => words.map_err(|why| INPUT_SITE.fail(FailureClass::Precondition, why))?,\n\
                     None => raw.split_whitespace().collect::<Vec<_>>(),\n\
                 };\n",
            );
            writeln!(code, "if words.len() != {n} {{ return Err(INPUT_SITE.fail(FailureClass::Precondition, format!(\"expected {n} scalar arguments, got {{}}\", words.len()))); }}").unwrap();
            for (i, kind) in self.inputs.iter().enumerate() {
                writeln!(code, "let arg{i} = input({}, words[{i}]).map_err(|e| INPUT_SITE.fail(FailureClass::Precondition, format!(\"argument {}: {{e}}\")))?;", kind.rust(), i + 1).unwrap();
            }
        }
        if self.inputs.is_empty() {
            code.push_str("let v0 = Scalar::Unit;\n");
        } else {
            code.push_str("let v0 = arg0.clone();\n");
        }
    }

    fn rust_warnings(&self, code: &mut String) {
        writeln!(
            code,
            "let mut warnings: Vec<String> = vec![{}];",
            self.lints
                .iter()
                .map(|lint| format!("{lint:?}.into()"))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }

    fn rust_entry_result(&self) -> Option<usize> {
        match self.result_layout {
            Layout::Leaf(id) if matches!(self.slots[id], Kind::Result(..)) => Some(id),
            _ => None,
        }
    }

    fn rust_output(
        &self,
        code: &mut String,
        sites: &super::native::Sites<'_>,
        output_kinds: &[String],
        ordered: bool,
    ) {
        let site = sites.site("result", self.signature.clone(), None);
        for (i, ((name, id), kind)) in self.outputs.iter().zip(output_kinds).enumerate() {
            let prefix = format!("{name}: ");
            let kind = if self.extent_signature.is_some() {
                format!("output_kind_{i}")
            } else {
                kind.clone()
            };
            writeln!(code, "check_value(&v{id}, &{kind}).map_err(|e| {site}.fail(FailureClass::Postcondition, format!(\"{{}}{{e}}\", {prefix:?})))?;").unwrap();
        }
        if let Some(id) = self.rust_entry_result() {
            let failure = if ordered {
                let error_set = matches!(self.output_kinds.as_slice(),
                    [Kind::Result(_, err)] if matches!(err.as_ref(), Kind::ErrorSet(_)));
                format!("ordered::entry_error(error, {site}, {error_set})")
            } else {
                format!(
                    "{site}.fail(FailureClass::ReturnedError, format!(\"entry returned Err({{error}})\"))"
                )
            };
            writeln!(
                code,
                "if let Scalar::Result(Err(error)) = &v{id} {{ return Err({failure}); }}"
            )
            .unwrap();
        }
        let fields = crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |id| format!("{{v{id}}}"),
        );
        writeln!(code, "let output = format!({fields:?});").unwrap();
    }
}

/// Each type of observer makes a copy of the whole evaluation. Every place that makes
/// an observer passes it through here, so that a native program has one copy, which is
/// 0.3 MB smaller.
#[cfg(not(feature = "evaluator"))]
#[inline(always)]
fn observer(record: &mut impl FnMut(ScalarEvent)) -> &mut impl FnMut(ScalarEvent) {
    record
}
#[cfg(feature = "evaluator")]
fn observer(record: &mut dyn FnMut(ScalarEvent)) -> &mut dyn FnMut(ScalarEvent) {
    record
}

/// What the evaluator says instead of an operation that its program cannot have.
#[cfg(feature = "evaluator")]
fn without(step: &Step, what: &str) -> Exit {
    ExecutionFailure::new(
        FailureClass::ResourceLimit,
        step.op.name(),
        format!("this program was built without {what}"),
    )
    .into()
}
