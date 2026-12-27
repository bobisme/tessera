//! Typed pattern usefulness. Specialize one column at a time, partitioning
//! integer domains at pattern boundaries rather than enumerating values.
use super::{Block, Constructor, Kind, LinkedTypes, Nominal, Scalar, TypeNames};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pattern {
    Any,
    Bool(bool),
    Int(i64, i64),
    Unit,
    Tuple(Vec<Self>),
    Record(Vec<(String, Self)>),
    Case(Constructor, Vec<Self>),
    Sum(SumCase, Vec<Self>),
    // The parser turns the rest into steps of the arm's guard. They
    // appear only in `Arm::complete`.
    Text(String),
    Rune(char, char),
    /// The first items, and whether more may follow.
    List(Vec<Self>, bool),
    Or(Vec<Self>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SumCase {
    None,
    Some,
    Ok,
    Err,
}

impl SumCase {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "None" => Self::None,
            "Some" => Self::Some,
            "Ok" => Self::Ok,
            "Err" => Self::Err,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Some => "Some",
            Self::Ok => "Ok",
            Self::Err => "Err",
        }
    }

    pub(crate) fn arity(self) -> usize {
        usize::from(self != Self::None)
    }

    fn payload(self, ty: &Kind) -> Option<Option<&Kind>> {
        Some(match (self, ty) {
            (Self::None, Kind::Option(_)) => None,
            (Self::Some, Kind::Option(kind))
            | (Self::Ok, Kind::Result(kind, _))
            | (Self::Err, Kind::Result(_, kind)) => Some(kind),
            _ => return None,
        })
    }

    fn value(self, scalar: &Scalar) -> Option<Option<&Scalar>> {
        Some(match (self, scalar) {
            (Self::None, Scalar::Option(None)) => None,
            (Self::Some, Scalar::Option(Some(value)))
            | (Self::Ok, Scalar::Result(Ok(value)))
            | (Self::Err, Scalar::Result(Err(value))) => Some(value),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Projection {
    Field(String),
    Payload(Constructor, usize),
    SumPayload(SumCase),
}

impl Projection {
    pub(super) fn native_index(&self, subject: &Kind) -> usize {
        match self {
            Self::Field(key) => subject.field(key).unwrap().0,
            Self::Payload(_, index) => *index,
            Self::SumPayload(_) => 0,
        }
    }

    pub(super) fn kind(&self, subject: &Kind, names: &TypeNames) -> Result<Kind, String> {
        match self {
            Self::Field(key) => subject
                .field(key)
                .map(|(_, ty)| ty.clone())
                .ok_or_else(|| format!("pattern field {key} does not exist on {subject}")),
            Self::Payload(ctor, index) => {
                let member = super::error_sets::member_for(subject, &ctor.nominal)
                    .ok_or_else(|| format!("pattern {} cannot match {subject}", ctor.case))?;
                Ok(ctor.payload_kinds(&member, names)?[*index].clone())
            }
            Self::SumPayload(case) => case
                .payload(subject)
                .flatten()
                .cloned()
                .ok_or_else(|| format!("pattern {} cannot match {subject}", case.name())),
        }
    }

    pub(super) fn value<'a>(&self, subject: &'a Scalar, ty: &Kind) -> &'a Scalar {
        match (self, subject) {
            (Self::SumPayload(case), subject) => case
                .value(subject)
                .flatten()
                .expect("sum payload is projected only after its pattern matches"),
            _ => subject.field(self.native_index(ty)),
        }
    }
}

impl Pattern {
    /// Whether some part needs a step of the guard to test it.
    pub(crate) fn tested_by_guard(&self) -> bool {
        match self {
            Self::Text(_) | Self::Rune(..) | Self::List(..) | Self::Or(_) => true,
            Self::Tuple(items) | Self::Case(_, items) | Self::Sum(_, items) => {
                items.iter().any(Self::tested_by_guard)
            }
            Self::Record(fields) => fields.iter().any(|(_, p)| p.tested_by_guard()),
            Self::Any | Self::Bool(_) | Self::Int(..) | Self::Unit => false,
        }
    }

    /// Intersect two patterns on the same checked subject.
    pub(super) fn intersect(&self, other: &Self) -> Option<Self> {
        fn items(left: &[Pattern], right: &[Pattern]) -> Option<Vec<Pattern>> {
            left.iter()
                .zip(right)
                .map(|(a, b)| a.intersect(b))
                .collect()
        }
        Some(match (self, other) {
            (Self::Any, p) | (p, Self::Any) => p.clone(),
            (Self::Or(items), p) | (p, Self::Or(items)) => {
                let shared: Vec<_> = items.iter().filter_map(|item| item.intersect(p)).collect();
                if shared.is_empty() {
                    return None;
                }
                Self::Or(shared)
            }
            (Self::Unit, Self::Unit) => Self::Unit,
            (Self::Bool(a), Self::Bool(b)) if a == b => Self::Bool(*a),
            (Self::Int(a, b), Self::Int(c, d)) if a <= d && c <= b => {
                Self::Int(*a.max(c), *b.min(d))
            }
            (Self::Tuple(a), Self::Tuple(b)) => Self::Tuple(items(a, b)?),
            (Self::Record(a), Self::Record(b)) => Self::Record(
                a.iter()
                    .zip(b)
                    .map(|((key, a), (_, b))| Some((key.clone(), a.intersect(b)?)))
                    .collect::<Option<_>>()?,
            ),
            (Self::Case(a, x), Self::Case(b, y)) if a.nominal == b.nominal && a.case == b.case => {
                Self::Case(a.clone(), items(x, y)?)
            }
            (Self::Sum(a, x), Self::Sum(b, y)) if a == b => Self::Sum(*a, items(x, y)?),
            (Self::Text(a), Self::Text(b)) if a == b => Self::Text(a.clone()),
            (Self::Rune(a, b), Self::Rune(c, d)) if a <= d && c <= b => {
                Self::Rune(*a.max(c), *b.min(d))
            }
            (Self::List(a, more), Self::List(b, extra)) => {
                let ((short, open), (long, rest)) = if a.len() <= b.len() {
                    ((a, *more), (b, *extra))
                } else {
                    ((b, *extra), (a, *more))
                };
                if short.len() < long.len() && !open {
                    return None;
                }
                let mut shared = items(short, long)?;
                shared.extend_from_slice(&long[short.len()..]);
                Self::List(shared, rest && open)
            }
            _ => return None,
        })
    }

    pub(super) fn rust_test(&self, value: &str) -> String {
        let test_fields = |base: &str, fields: &[Self]| {
            fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    format!(
                        " && ({})",
                        field.rust_test(&format!("{base}.field({index})"))
                    )
                })
                .collect::<String>()
        };
        match self {
            Self::Any | Self::Unit => "true".into(),
            Self::Bool(value_expected) => format!("{value}.boolean() == {value_expected}"),
            Self::Int(lo, hi) => format!(
                "matches!({value}, Scalar::Int(number) if ({lo}i64..={hi}i64).contains(number))"
            ),
            Self::Tuple(fields) => format!("true{}", test_fields(value, fields)),
            Self::Record(fields) => {
                let mut test = String::from("true");
                for (index, (_, field)) in fields.iter().enumerate() {
                    use std::fmt::Write;
                    write!(
                        test,
                        " && ({})",
                        field.rust_test(&format!("{value}.field({index})"))
                    )
                    .unwrap();
                }
                test
            }
            Self::Case(ctor, fields) => format!(
                "matches!({value}, Scalar::Variant(id, case, _) if id == {} && case.as_ref() == {:?}){}",
                ctor.nominal.rust_ref(),
                ctor.case,
                test_fields(value, fields),
            ),
            Self::Sum(case, fields) => {
                let pattern = match case {
                    SumCase::None => "Scalar::Option(None)",
                    SumCase::Some => "Scalar::Option(Some(_))",
                    SumCase::Ok => "Scalar::Result(Ok(_))",
                    SumCase::Err => "Scalar::Result(Err(_))",
                };
                format!("matches!({value}, {pattern}){}", test_fields(value, fields))
            }
            Self::Text(_) | Self::Rune(..) | Self::List(..) | Self::Or(_) => {
                unreachable!("the arm's guard tests this pattern")
            }
        }
    }

    fn uses_removed_case(&self, delta: &CaseDelta<'_>) -> bool {
        match self {
            Self::Case(ctor, items) => {
                (&ctor.nominal == delta.variant && delta.removed.contains(&ctor.case))
                    || items.iter().any(|p| p.uses_removed_case(delta))
            }
            Self::Tuple(items) => items.iter().any(|p| p.uses_removed_case(delta)),
            Self::Sum(_, items) | Self::List(items, _) | Self::Or(items) => {
                items.iter().any(|p| p.uses_removed_case(delta))
            }
            Self::Record(fields) => fields.iter().any(|(_, p)| p.uses_removed_case(delta)),
            _ => false,
        }
    }

    fn validate(&self, ty: &Kind, types: &LinkedTypes) -> Result<(), String> {
        let (patterns, kinds) = match (self, ty) {
            (Self::Any, _)
            | (Self::Unit, Kind::Unit)
            | (Self::Bool(_), Kind::Bool)
            | (Self::Int(..), Kind::Int(_) | Kind::I64 | Kind::U8)
            | (Self::Text(_), Kind::String)
            | (Self::Rune(..), Kind::Rune) => return Ok(()),
            (Self::Or(items), ty) => return items.iter().try_for_each(|p| p.validate(ty, types)),
            (Self::List(items, _), ty) if ty.linear_element().is_some() => {
                let item = ty.linear_element().expect("a list type");
                return items.iter().try_for_each(|p| p.validate(item, types));
            }
            (Self::Tuple(items), Kind::Tuple(kinds)) => {
                (items.iter().collect::<Vec<_>>(), kinds.to_vec())
            }
            (Self::Record(fields), Kind::Record(kinds))
                if fields
                    .iter()
                    .map(|(key, _)| key)
                    .eq(kinds.iter().map(|(key, _)| key)) =>
            {
                (
                    fields.iter().map(|(_, p)| p).collect(),
                    kinds.iter().map(|(_, k)| k.clone()).collect(),
                )
            }
            (Self::Case(ctor, items), ty) => {
                let member = super::error_sets::member_for(ty, &ctor.nominal)
                    .ok_or_else(|| format!("pattern {} cannot match {ty}", ctor.case))?;
                (
                    items.iter().collect(),
                    ctor.payload_kinds(&member, &types.names)?,
                )
            }
            (Self::Sum(case, items), ty) => {
                let kind = case
                    .payload(ty)
                    .ok_or_else(|| format!("pattern {} cannot match {ty}", case.name()))?;
                (items.iter().collect(), kind.into_iter().cloned().collect())
            }
            // The parser refuses fields that the record does not have.
            (Self::Record(fields), Kind::Record(kinds)) => {
                let missing: Vec<_> = kinds
                    .iter()
                    .map(|(key, _)| key.as_str())
                    .filter(|key| !fields.iter().any(|(name, _)| name == key))
                    .collect();
                return Err(match missing.first() {
                    Some(first) => format!(
                        "a record pattern names every field; '{}' is missing, which `{first}: _` would ignore",
                        missing.join("', '")
                    ),
                    None => format!("a record pattern names the fields in the order of {ty}"),
                });
            }
            _ => return Err(format!("pattern does not match subject type {ty}")),
        };
        if patterns.len() != kinds.len() {
            return Err(format!("pattern has the wrong arity for {ty}"));
        }
        patterns
            .into_iter()
            .zip(&kinds)
            .try_for_each(|(p, k)| p.validate(k, types))
    }

    fn children(&self) -> Vec<&Self> {
        match self {
            Self::Tuple(items)
            | Self::Case(_, items)
            | Self::Sum(_, items)
            | Self::List(items, _) => items.iter().collect(),
            Self::Record(fields) => fields.iter().map(|(_, p)| p).collect(),
            _ => vec![],
        }
    }

    fn with_child(&self, index: usize, child: Self) -> Self {
        let mut whole = self.clone();
        match &mut whole {
            Self::Tuple(items)
            | Self::Case(_, items)
            | Self::Sum(_, items)
            | Self::List(items, _) => items[index] = child,
            Self::Record(fields) => fields[index].1 = child,
            _ => unreachable!("only patterns with parts have children"),
        }
        whole
    }

    /// This pattern narrowed to each alternative inside it, with the same
    /// pattern narrowed to the alternatives written before that one.
    fn alternatives(&self) -> Vec<(Self, Option<Self>)> {
        if let Self::Or(items) = self {
            return items
                .iter()
                .enumerate()
                .flat_map(|(i, item)| {
                    let before = (i > 0).then(|| Self::Or(items[..i].to_vec()));
                    std::iter::once((item.clone(), before)).chain(item.alternatives())
                })
                .collect();
        }
        let mut all = vec![];
        for (i, child) in self.children().into_iter().enumerate() {
            for (narrow, before) in child.alternatives() {
                let before = before.map(|before| self.with_child(i, before));
                all.push((self.with_child(i, narrow), before));
            }
        }
        all
    }

    pub(super) fn matches(&self, value: &Scalar) -> bool {
        fn all<'a>(patterns: impl Iterator<Item = &'a Pattern>, values: &[Scalar]) -> bool {
            patterns.zip(values).all(|(p, v)| p.matches(v))
        }
        match (self, value) {
            (Self::Any, _) | (Self::Unit, Scalar::Unit) => true,
            (Self::Bool(a), Scalar::Bool(b)) => a == b,
            (Self::Int(lo, hi), Scalar::Int(x)) => {
                x.word_or_error().is_ok_and(|x| (*lo..=*hi).contains(&x))
            }
            (Self::Case(ctor, patterns), Scalar::Variant(id, case, items)) => {
                &ctor.nominal == id
                    && ctor.case.as_str() == case.as_ref()
                    && all(patterns.iter(), items)
            }
            (Self::Sum(case, patterns), value) => case.value(value).is_some_and(|payload| {
                patterns
                    .iter()
                    .zip(payload)
                    .all(|(pattern, value)| pattern.matches(value))
            }),
            (Self::Tuple(patterns), Scalar::Tuple(items)) => all(patterns.iter(), items),
            (Self::Record(patterns), Scalar::Record(items)) => patterns
                .iter()
                .zip(items.iter())
                .all(|((_, p), (_, value))| p.matches(value)),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Arm {
    /// What to test before running the guard's steps.
    pub pattern: Pattern,
    /// The pattern as written, if steps of the guard test part of it.
    pub complete: Option<Pattern>,
    pub site: crate::SourceSpan,
    /// Whether the guard's result decides if the arm is taken.
    pub guarded: bool,
    /// Whether the source has an `if`.
    pub given_guard: bool,
    /// Steps that test and bind the pattern, which the source does not show.
    pub generated: Vec<std::ops::Range<usize>>,
}

impl Arm {
    pub(super) fn written(&self) -> &Pattern {
        self.complete.as_ref().unwrap_or(&self.pattern)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Match {
    pub arms: Vec<Arm>,
    // Each arm has a binding/guard region followed by its body region.
    pub blocks: Vec<Block>,
    /// Whether this match tests part of another match's pattern.
    pub generated: bool,
    pub owner: Option<PathBuf>,
}

impl Match {
    pub(super) fn kind(&self, slots: &[Kind]) -> Result<Kind, String> {
        let mut result: Option<Kind> = None;
        for (arm, blocks) in self.arms.iter().zip(self.blocks.as_chunks::<2>().0) {
            if arm.guarded && slots[blocks[0].result] != Kind::Bool {
                return Err(format!(
                    "match guard needs a Bool, got {}",
                    slots[blocks[0].result]
                ));
            }
            let ty = &slots[blocks[1].result];
            result = Some(match result {
                Some(expected) => expected.joined(ty).ok_or_else(|| {
                    format!("match needs a common arm type, got {expected} and {ty}")
                })?,
                None => ty.clone(),
            });
        }
        Ok(result.expect("parser requires at least one arm"))
    }
}

/// Stands for `Head::Beyond` in a witness. Texts and runes are shown escaped, so
/// they cannot contain it.
const BEYOND: &str = "\u{1}";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Head {
    Other,
    Bool(bool),
    Int(i64),
    Unit,
    Tuple,
    Record(Vec<String>),
    Case(Nominal, String),
    Sum(SumCase),
    Text(String),
    Rune(char),
    /// An Int outside every number that an arm names.
    Beyond,
    /// Lists of one length, or of at least that length.
    List(usize, bool),
}

impl Head {
    fn specialize<'a>(&self, p: &'a Pattern, arity: usize) -> Option<Vec<&'a Pattern>> {
        Some(match (self, p) {
            (_, Pattern::Any) => vec![&Pattern::Any; arity],
            (Self::Bool(a), Pattern::Bool(b)) if a == b => vec![],
            (Self::Int(x), Pattern::Int(lo, hi)) if (lo..=hi).contains(&x) => vec![],
            (Self::Unit, Pattern::Unit) => vec![],
            (Self::Tuple, Pattern::Tuple(items)) => items.iter().collect(),
            (Self::Record(_), Pattern::Record(fields)) => fields.iter().map(|(_, p)| p).collect(),
            (Self::Case(id, name), Pattern::Case(ctor, items))
                if id == &ctor.nominal && name == &ctor.case =>
            {
                items.iter().collect()
            }
            (Self::Sum(a), Pattern::Sum(b, items)) if a == b => items.iter().collect(),
            (Self::Text(a), Pattern::Text(b)) if a == b => vec![],
            (Self::Rune(x), Pattern::Rune(lo, hi)) if (lo..=hi).contains(&x) => vec![],
            (Self::List(length, open), Pattern::List(items, more))
                if *more && items.len() <= *length || !open && items.len() == *length =>
            {
                let mut items: Vec<_> = items.iter().collect();
                items.resize(arity, &Pattern::Any);
                items
            }
            _ => return None,
        })
    }

    fn witness(&self, fields: &[String], qualify_case: bool) -> String {
        match self {
            Self::Other => "_".into(),
            Self::Beyond => BEYOND.into(),
            Self::Bool(x) => x.to_string(),
            Self::Int(x) => x.to_string(),
            Self::Unit => "()".into(),
            Self::Tuple => format!("({})", fields.join(", ")),
            Self::Record(keys) => format!(
                "⟨{}⟩",
                keys.iter()
                    .zip(fields)
                    .map(|(key, value)| format!("{key}: {value}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Case(id, name) => {
                let case = if fields.is_empty() {
                    name.clone()
                } else {
                    format!("{name}({})", fields.join(", "))
                };
                if qualify_case {
                    format!("{case} from {id}")
                } else {
                    case
                }
            }
            Self::Text(text) => format!("{text:?}"),
            // Runes that no arm names start at one that cannot be shown.
            Self::Rune(c) if c.is_control() => "_".into(),
            Self::Rune(c) => format!("{c:?}"),
            Self::List(_, false) => format!("[{}]", fields.join(", ")),
            Self::List(_, true) => format!("[{}, ..]", fields.join(", ")),
            Self::Sum(case) if fields.is_empty() => case.name().into(),
            Self::Sum(case) => format!("{}({})", case.name(), fields.join(", ")),
        }
    }
}

pub(super) struct Space<'a> {
    pub types: &'a LinkedTypes,
    pub owner: Option<&'a std::path::Path>,
    pub delta: Option<&'a CaseDelta<'a>>,
}

pub(crate) struct CaseDelta<'a> {
    pub variant: &'a Nominal,
    pub added: &'a BTreeSet<String>,
    pub removed: &'a BTreeSet<String>,
    pub still_visible: bool,
}

impl Space<'_> {
    pub(super) fn possible(
        &self,
        ty: &Kind,
        covered: &[&Pattern],
        query: &Pattern,
        budget: &mut usize,
    ) -> Result<bool, String> {
        let rows = covered.iter().map(|p| vec![*p]).collect::<Vec<_>>();
        self.witness(std::slice::from_ref(ty), &rows, &[query], budget, 0)
            .map(|w| w.is_some())
    }

    fn heads<'a>(
        &self,
        ty: &Kind,
        patterns: impl Iterator<Item = &'a Pattern>,
    ) -> Vec<(Head, Vec<Kind>)> {
        match ty {
            Kind::Bottom => vec![],
            Kind::Option(el) => vec![
                (Head::Sum(SumCase::None), vec![]),
                (Head::Sum(SumCase::Some), vec![el.as_ref().clone()]),
            ],
            Kind::Result(ok, err) => vec![
                (Head::Sum(SumCase::Ok), vec![ok.as_ref().clone()]),
                (Head::Sum(SumCase::Err), vec![err.as_ref().clone()]),
            ],
            Kind::Bool => vec![(Head::Bool(false), vec![]), (Head::Bool(true), vec![])],
            Kind::Int(_) | Kind::I64 | Kind::U8 => {
                let mut numbers = false;
                let (min, max) = ty.interval().unwrap_or((i64::MIN, i64::MAX));
                let mut points = vec![min];
                for p in patterns {
                    if let Pattern::Int(lo, hi) = *p {
                        numbers = true;
                        if lo > min && lo <= max {
                            points.push(lo);
                        }
                        if hi >= min && hi < max {
                            points.push(hi + 1);
                        }
                    }
                }
                points.sort_unstable();
                points.dedup();
                // An Int has no first or last number, so no list of numbers and
                // ranges covers it.
                let beyond = (numbers && *ty == Kind::INT).then_some(Head::Beyond);
                points
                    .into_iter()
                    .map(Head::Int)
                    .chain(beyond)
                    .map(|head| (head, vec![]))
                    .collect()
            }
            Kind::String => {
                let mut texts = BTreeSet::new();
                for p in patterns {
                    if let Pattern::Text(text) = p {
                        texts.insert(text);
                    }
                }
                texts
                    .into_iter()
                    .map(|text| Head::Text(text.clone()))
                    .chain([Head::Other])
                    .map(|head| (head, vec![]))
                    .collect()
            }
            Kind::Rune => {
                let mut points = BTreeSet::from(['\0']);
                for p in patterns {
                    if let Pattern::Rune(lo, hi) = p {
                        points.insert(*lo);
                        points.extend((*hi..=char::MAX).nth(1));
                    }
                }
                points
                    .into_iter()
                    .map(|c| (Head::Rune(c), vec![]))
                    .collect()
            }
            Kind::Seq(_) | Kind::Dense(..) if ty.linear_element().is_some() => {
                let item = ty.linear_element().expect("a list type");
                let longest = patterns
                    .filter_map(|p| match p {
                        Pattern::List(items, _) => Some(items.len()),
                        _ => None,
                    })
                    .max();
                // Without a list pattern the items do not matter.
                let Some(longest) = longest else {
                    return vec![(Head::Other, vec![])];
                };
                let fixed = match ty {
                    Kind::Dense(_, dims) => dims[0],
                    _ => None,
                };
                (0..=longest)
                    .map(|length| (length, false))
                    .chain([(longest + 1, true)])
                    .filter(|&(length, open)| {
                        fixed.is_none_or(|n| length == n && !open || open && n >= length)
                    })
                    .map(|(length, open)| (Head::List(length, open), vec![item.clone(); length]))
                    .collect()
            }
            Kind::Unit => vec![(Head::Unit, vec![])],
            Kind::Tuple(items) => vec![(Head::Tuple, items.to_vec())],
            Kind::Record(fields) => vec![(
                Head::Record(fields.iter().map(|(key, _)| key.clone()).collect()),
                fields.iter().map(|(_, ty)| ty.clone()).collect(),
            )],
            Kind::ErrorSet(members) => members
                .iter()
                .flat_map(|member| self.heads(&Kind::Nominal(member.clone()), std::iter::empty()))
                .collect(),
            Kind::Nominal(id) | Kind::Applied(id, _)
                if !id.opaque || self.owner == Some(id.module.as_path()) =>
            {
                let delta = self.delta.filter(|delta| delta.variant == id);
                self.types.cases[id]
                    .iter()
                    .filter(|ctor| delta.is_none_or(|d| !d.removed.contains(&ctor.case)))
                    .map(|ctor| {
                        (
                            Head::Case(id.clone(), ctor.case.clone()),
                            ctor.payload_kinds(ty, &self.types.names)
                                .expect("well-formed variant payload"),
                        )
                    })
                    // Old checked patterns cannot project a constructor that
                    // did not exist. Its payload is immaterial to their coverage.
                    .chain(
                        delta
                            .into_iter()
                            .flat_map(|d| d.added)
                            .map(|name| (Head::Case(id.clone(), name.clone()), vec![])),
                    )
                    .collect()
            }
            _ => vec![(Head::Other, vec![])],
        }
    }

    /// Variants always have a value, unless an argument has none.
    fn skippable(&self, ty: &Kind) -> bool {
        match ty {
            Kind::Nominal(id) => self.delta.is_none_or(|delta| delta.variant != id),
            Kind::Applied(id, args) => {
                self.delta.is_none_or(|delta| delta.variant != id)
                    && args.iter().all(|arg| !matches!(arg, Kind::Bottom))
            }
            _ => false,
        }
    }

    fn witness(
        &self,
        kinds: &[Kind],
        rows: &[Vec<&Pattern>],
        query: &[&Pattern],
        budget: &mut usize,
        depth: usize,
    ) -> Result<Option<Vec<String>>, String> {
        *budget = budget
            .checked_sub(1 + rows.len())
            .filter(|_| depth < 256)
            .ok_or("match coverage exceeds its analysis budget")?;
        if rows
            .iter()
            .any(|row| row.iter().all(|p| matches!(p, Pattern::Any)))
        {
            return Ok(None);
        }
        let Some((first, tail)) = query.split_first() else {
            return Ok(Some(vec![]));
        };
        if let Pattern::Or(items) = first {
            for item in items {
                let query: Vec<_> = std::iter::once(item).chain(tail.iter().copied()).collect();
                if let Some(found) = self.witness(kinds, rows, &query, budget, depth + 1)? {
                    return Ok(Some(found));
                }
            }
            return Ok(None);
        }
        if rows.iter().any(|row| matches!(row[0], Pattern::Or(_))) {
            let mut split = vec![];
            for row in rows {
                let Pattern::Or(items) = row[0] else {
                    split.push(row.clone());
                    continue;
                };
                for item in items {
                    split.push(
                        std::iter::once(item)
                            .chain(row[1..].iter().copied())
                            .collect(),
                    );
                }
            }
            return self.witness(kinds, &split, query, budget, depth + 1);
        }
        // No arm looks at this part, so its cases do not matter. Going through
        // them would not end for a type that holds itself.
        if self.skippable(&kinds[0])
            && rows
                .iter()
                .map(|row| row[0])
                .chain([*first])
                .all(|pattern| matches!(pattern, Pattern::Any))
        {
            let rows: Vec<_> = rows.iter().map(|row| row[1..].to_vec()).collect();
            let found = self.witness(&kinds[1..], &rows, tail, budget, depth + 1)?;
            return Ok(found.map(|rest| std::iter::once("_".into()).chain(rest).collect()));
        }
        let qualify_case = matches!(kinds[0], Kind::ErrorSet(_));
        let heads = self.heads(&kinds[0], rows.iter().map(|row| row[0]).chain([*first]));
        let whole = heads.len() == 1 && matches!(heads[0].0, Head::Int(_) | Head::Rune(_));
        for (head, fields) in heads {
            let arity = fields.len();
            let Some(candidate) = head.specialize(first, arity) else {
                continue;
            };
            let rows = rows
                .iter()
                .filter_map(|row| {
                    let mut prefix = head.specialize(row[0], arity)?;
                    prefix.extend_from_slice(&row[1..]);
                    Some(prefix)
                })
                .collect::<Vec<_>>();
            let kinds = fields
                .into_iter()
                .chain(kinds[1..].iter().cloned())
                .collect::<Vec<_>>();
            let query = candidate
                .into_iter()
                .chain(tail.iter().copied())
                .collect::<Vec<_>>();
            if let Some(mut witness) = self.witness(&kinds, &rows, &query, budget, depth + 1)? {
                let rest = witness.split_off(arity);
                // No arm tells the values of this part apart.
                let head = if whole { Head::Other } else { head };
                return Ok(Some(
                    std::iter::once(head.witness(&witness, qualify_case))
                        .chain(rest)
                        .collect(),
                ));
            }
        }
        Ok(None)
    }

    /// Whether only a missing type keeps an arm from matching: a general
    /// helper has an arm for `Some` even where its caller wrote `None()`.
    fn reachable_if_known(
        &self,
        subject: &Kind,
        rows: &[Vec<&Pattern>],
        arm: &Pattern,
        budget: &mut usize,
    ) -> bool {
        let known = match subject {
            Kind::Option(item) if **item == Kind::Bottom => Kind::Option(Kind::Unit.into()),
            Kind::Result(ok, err) if **ok == Kind::Bottom => {
                Kind::Result(Kind::Unit.into(), err.clone())
            }
            Kind::Result(ok, err) if **err == Kind::Bottom => {
                Kind::Result(ok.clone(), Kind::Unit.into())
            }
            _ => return false,
        };
        let known = std::slice::from_ref(&known);
        matches!(self.witness(known, rows, &[arm], budget, 0), Ok(Some(_)))
    }

    pub(super) fn check(&self, subject: &Kind, arms: &[Arm], line: usize) -> Result<(), String> {
        let mut rows = Vec::new();
        let mut budget = 100_000;
        let kinds = std::slice::from_ref(subject);
        for arm in arms {
            let at_arm = |e| format!("line {}: {e}", arm.site.line);
            arm.written()
                .validate(subject, self.types)
                .map_err(at_arm)?;
            if self
                .witness(kinds, &rows, &[arm.written()], &mut budget, 0)
                .map_err(at_arm)?
                .is_none()
                && !self.reachable_if_known(subject, &rows, arm.written(), &mut budget)
            {
                return Err(at_arm("unreachable match arm".into()));
            }
            for (narrow, before) in &arm.written().alternatives() {
                let mut rows = rows.clone();
                rows.extend(before.iter().map(|before| vec![before]));
                if self
                    .witness(kinds, &rows, &[narrow], &mut budget, 0)
                    .map_err(at_arm)?
                    .is_none()
                {
                    let error = "an alternative of this arm can never match";
                    return Err(at_arm(error.into()));
                }
            }
            if !arm.given_guard {
                rows.push(vec![arm.written()]);
            }
        }
        if let Some(witness) = self
            .witness(kinds, &rows, &[&Pattern::Any], &mut budget, 0)
            .map_err(|e| format!("line {line}: {e}"))?
        {
            let missing = witness[0].replace(BEYOND, "_");
            let fix = if missing == witness[0] {
                ""
            } else {
                "; an Int has no largest value, so numbers alone cannot cover it: end with an arm `_ → …`"
            };
            return Err(format!(
                "line {line}: non-exhaustive match; missing {missing}{fix}"
            ));
        }
        Ok(())
    }

    pub(super) fn impacts(
        &self,
        subject: &Kind,
        branch: &Match,
        site: &crate::SourceSpan,
        report: &mut impl FnMut(&crate::SourceSpan, &'static str),
    ) {
        let delta = self.delta.expect("case comparison");
        let kinds = std::slice::from_ref(subject);
        let mut rows = Vec::new();
        let mut budget = 100_000;
        for arm in &branch.arms {
            if arm.written().uses_removed_case(delta) {
                report(&arm.site, "match_removed_case");
                continue;
            }
            if delta.still_visible
                && !delta.removed.is_empty()
                && matches!(
                    self.witness(kinds, &rows, &[arm.written()], &mut budget, 0),
                    Ok(None)
                )
            {
                report(&arm.site, "match_unreachable_arm");
            }
            if !arm.given_guard {
                rows.push(vec![arm.written()]);
            }
        }
        if !delta.added.is_empty()
            && matches!(
                self.witness(kinds, &rows, &[&Pattern::Any], &mut budget, 0),
                Ok(Some(_))
            )
        {
            report(site, "match_non_exhaustive");
        }
    }
}

super::stored::stored! { enum Projection { Field(name), Payload(constructor, at), SumPayload(case) } }
super::stored::stored! { enum SumCase { None, Some, Ok, Err } }
super::stored::stored! { struct Match { arms, blocks, generated, owner } }
super::stored::stored! { struct Arm { pattern, complete, site, guarded, given_guard, generated } }
super::stored::stored! {
    enum Pattern {
        Any, Bool(value), Int(low, high), Unit, Tuple(items), Record(fields),
        Case(constructor, items), Sum(case, items), Text(text), Rune(low, high),
        List(items, more), Or(items),
    }
}
