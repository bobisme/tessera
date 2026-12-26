use super::super::arrays::checked_volume;
use super::runtime::{Binary, Kind, Scalar};
use super::value_ops::{axes, merge_extent};
pub(super) use super::value_ops::{distinct, filter, linear_items, major_item, sort};
use std::sync::Arc;
include!("dense_runtime.rs");

impl Kind {
    pub(super) fn seq(element: Self) -> Self {
        Self::Seq(element.into())
    }

    fn dense_element(&self) -> bool {
        self.numeric() || matches!(self, Self::Bool | Self::Rune)
    }

    pub(super) fn parse_collection(
        text: &str,
        parse: impl Fn(&str) -> Option<Self>,
    ) -> Option<Self> {
        let (head, tail) = text.split_once(char::is_whitespace)?;
        let tail = tail.trim();
        match head {
            "Seq" => return Some(Self::seq(parse(tail)?)),
            "Set" => return Some(Self::Set(parse(tail)?.into())),
            "Option" => return Some(Self::Option(parse(tail)?.into())),
            "ErrorSet" => return super::error_sets::parse(tail, parse),
            "Map" | "Result" | "Stream" => {
                let key = crate::products::split_where(tail, char::is_whitespace).next()?;
                let value = &tail[key.len()..];
                let key = parse(key)?.into();
                let value = parse(value)?.into();
                return Some(match head {
                    "Map" => Self::Map(key, value),
                    "Result" => Self::Result(key, value),
                    _ => Self::Stream(key, value),
                });
            }
            _ => {}
        }
        let el = crate::products::split_where(tail, char::is_whitespace).next()?;
        let dims = &tail[el.len()..];
        let el = parse(el)?;
        if !(el.dense_element() || head == "Vec" && el == Self::String) {
            return None;
        }
        let shape = match head {
            "Vec" | "Matrix" => dims.split_whitespace().collect::<Vec<_>>(),
            "Array" => dims
                .trim()
                .strip_prefix('[')?
                .strip_suffix(']')?
                .split(',')
                .map(str::trim)
                .collect(),
            _ => return None,
        };
        if !matches!(shape.len(), 1..=8)
            || (head == "Vec" && shape.len() != 1)
            || (head == "Matrix" && shape.len() != 2)
        {
            return None;
        }
        let shape = shape
            .into_iter()
            .map(|dim| {
                if dim == "_" {
                    Some(None)
                } else {
                    crate::source::natural(dim).ok().map(Some)
                }
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self::Dense(el.into(), shape.into()))
    }

    pub(super) fn element(&self) -> Option<Self> {
        match self {
            Self::Seq(el) => Some(el.as_ref().clone()),
            Self::Dense(el, shape) => match &shape[1..] {
                [] => Some(el.as_ref().clone()),
                tail => Some(Self::Dense(el.clone(), tail.into())),
            },
            _ => None,
        }
    }

    /// The element kind of a collection, or the kind itself.
    pub(super) fn cell(&self) -> &Self {
        match self {
            Self::Seq(el) | Self::Dense(el, _) => el,
            kind => kind,
        }
    }

    pub(super) fn linear_element(&self) -> Option<&Self> {
        match self {
            Self::Seq(el) => Some(el),
            Self::Dense(el, dims) if dims.len() == 1 => Some(el),
            _ => None,
        }
    }

    pub(super) fn with_dynamic_length(&self) -> Self {
        match self {
            Self::Seq(_) => self.clone(),
            Self::Dense(el, _) => Self::Dense(el.clone(), [None].into()),
            _ => unreachable!("checked linear collection"),
        }
    }

    pub(super) fn stack_kind(&self, hint: Option<&Self>) -> Result<Self, String> {
        let Self::Seq(el) = self else {
            return Err(format!("stack needs a Seq, got {self}"));
        };
        let mut shape = vec![None];
        let mut leaf = el.as_ref();
        while let Self::Seq(el) = leaf {
            shape.push(None);
            leaf = el;
        }
        if let Self::Dense(el, dims) = leaf {
            shape.extend(dims.iter().copied());
            leaf = el;
        }
        if !leaf.dense_element() || shape.len() > 8 {
            return Err(format!("stack cannot form a dense array from {self}"));
        }
        // A result annotation can supply the element extents missing from an
        // empty sequence. The leading extent still comes from the input.
        if let Some(Self::Dense(_, expected)) = hint
            && shape.len() == expected.len()
        {
            for (dim, expected) in shape[1..].iter_mut().zip(&expected[1..]) {
                *dim = dim.or(*expected);
            }
        }
        Ok(Self::Dense(Arc::new(leaf.clone()), shape.into()))
    }
}

pub(super) fn literal_kind(
    elements: &[usize],
    slots: &[Kind],
    hint: Option<&Kind>,
) -> Result<Kind, String> {
    let len = elements.len();
    // `Seq Never` as a hint asks for a sequence of whatever the items are, and
    // `Seq (Seq Never)` for sequences to join, which can be Bytes.
    if let Some(Kind::Seq(el)) = hint
        && (**el == Kind::Bottom
            || matches!(el.as_ref(), Kind::Seq(inner) if **inner == Kind::Bottom)
                && !elements.is_empty()
                && elements.iter().all(|&id| slots[id] == Kind::Bytes))
        && let Some((&first, rest)) = elements.split_first()
    {
        let element = rest.iter().try_fold(slots[first].clone(), |kind, &id| {
            common_element(&kind, &slots[id])
        })?;
        // Rows of an array have one length, which one of them can tell. Items of
        // a sequence need not, so it has to be the length of each (bn-207x4).
        let proved = elements
            .iter()
            .fold(element, |kind, &id| kind.proved_by(&slots[id]));
        return Ok(Kind::seq(proved));
    }
    if let Some(Kind::Seq(el)) = hint {
        for &id in elements {
            if !el.takes(&slots[id]) {
                return Err(format!("expected sequence element {el}, got {}", slots[id]));
            }
        }
        return Ok(Kind::Seq(el.clone()));
    }
    let context = match hint {
        Some(kind @ Kind::Dense(_, shape)) => {
            if let Some(n) = shape[0]
                && n != len
            {
                return Err(format!(
                    "array literal extent {len} does not match expected {n}"
                ));
            }
            Some(kind.element().expect("dense element type"))
        }
        _ => None,
    };
    let mut elements = elements.iter().map(|&id| &slots[id]);
    let Some(first) = context.or_else(|| elements.next().cloned()) else {
        // Its surroundings may still say what it holds.
        return Ok(Kind::seq(Kind::Bottom));
    };
    let element = elements.try_fold(first, |a, b| common_element(&a, b))?;
    if !element.dense_element()
        && !matches!(element, Kind::Dense(..))
        && !matches!(hint, Some(Kind::Dense(leaf, shape)) if **leaf == Kind::String && shape.len() == 1)
    {
        return Ok(Kind::seq(element));
    }
    let mut shape = vec![Some(len)];
    let leaf = match element {
        Kind::Dense(el, dims) => {
            shape.extend(dims.iter().copied());
            el
        }
        leaf => leaf.into(),
    };
    if shape.len() > 8 {
        return Err("maximum dense array rank is 8".into());
    }
    if *leaf == Kind::String && shape.len() != 1 {
        return Err("dense String collections must be vectors".into());
    }
    if len == 0 && shape.iter().any(Option::is_none) {
        return Err("empty dense literal needs a known element shape".into());
    }
    Ok(Kind::Dense(leaf, shape.into()))
}

fn common_element(a: &Kind, b: &Kind) -> Result<Kind, String> {
    let ragged =
        || "ragged array literal: element shapes differ; use an explicit nested Seq".into();
    match (a, b) {
        (Kind::Dense(el, a), Kind::Dense(other, b)) => {
            if a.len() != b.len()
                || a.iter()
                    .zip(b.iter())
                    .any(|(x, y)| x.is_some() && y.is_some() && x != y)
            {
                return Err(ragged());
            }
            let el = common_element(el, other)?;
            let shape = a.iter().zip(b.iter()).map(|(x, y)| x.or(*y)).collect();
            Ok(Kind::Dense(el.into(), shape))
        }
        (Kind::Dense(..), _) | (_, Kind::Dense(..)) => a.joined(b).ok_or_else(ragged),
        _ => a
            .common(b)
            .ok_or_else(|| format!("collection elements need one type, got {a} and {b}")),
    }
}

fn dense_parts(kind: &Kind) -> (&Kind, &[Option<usize>]) {
    match kind {
        Kind::Dense(el, shape) => (el, shape),
        scalar => (scalar, &[]),
    }
}

/// The shape of two operands after broadcasting, or None if they do not fit.
fn broadcast_shape(a: &Kind, b: &Kind) -> Option<Arc<[Option<usize>]>> {
    let [(_, a), (_, b)] = [dense_parts(a), dense_parts(b)];
    let rank = a.len().max(b.len());
    axes(a, Some(1), rank)
        .zip(axes(b, Some(1), rank))
        .map(|(a, b)| match (a, b) {
            (Some(a), Some(b)) => merge_extent(a, b).map(Some),
            (Some(n), None) | (None, Some(n)) if n != 1 => Some(Some(n)),
            _ => Some(None),
        })
        .collect()
}

pub(super) fn mask_kind(a: &Kind, b: &Kind, numeric: bool) -> Result<Kind, String> {
    let fail = || {
        format!(
            "expected compatible {}dense comparison operands, got {a} and {b}",
            if numeric { "numeric " } else { "" }
        )
    };
    let [(el_a, shape_a), (el_b, shape_b)] = [dense_parts(a), dense_parts(b)];
    if shape_a.len().max(shape_b.len()) == 0
        || !el_a.dense_element()
        || el_a.common(el_b).is_none()
        || (numeric && !el_a.numeric())
    {
        return Err(fail());
    }
    let shape = broadcast_shape(a, b).ok_or_else(fail)?;
    Ok(Kind::Dense(Kind::Bool.into(), shape))
}

/// The kind of elementwise arithmetic, or None if neither side is a collection.
pub(super) fn elementwise_kind(op: Binary, a: &Kind, b: &Kind) -> Result<Option<Kind>, String> {
    let collection = |kind: &Kind| matches!(kind, Kind::Seq(_) | Kind::Dense(..));
    if !matches!(op, Binary::Add | Binary::Sub | Binary::Mul | Binary::Div)
        || !collection(a) && !collection(b)
    {
        return Ok(None);
    }
    let (left, right) = (a.cell(), b.cell());
    if !left.numeric() || !right.numeric() {
        return Err(format!("{} needs numbers, got {a} and {b}", op.name()));
    }
    let result = op.kind(left, right)?;
    Ok(Some(match (a, b) {
        (Kind::Seq(_), Kind::Dense(..)) | (Kind::Dense(..), Kind::Seq(_)) => {
            return Err(format!(
                "{} cannot mix a Seq with an array, got {a} and {b}; use stack to convert the Seq",
                op.name()
            ));
        }
        (Kind::Seq(_), _) | (_, Kind::Seq(_)) => Kind::seq(result),
        _ => {
            let shape = broadcast_shape(a, b)
                .ok_or_else(|| format!("{} cannot combine {a} and {b}", op.name()))?;
            Kind::Dense(result.into(), shape)
        }
    }))
}

pub(super) fn mask(
    a: &Scalar,
    b: &Scalar,
    test: impl Fn(&Scalar, &Scalar) -> bool,
) -> Result<Scalar, String> {
    super::value_ops::mask(a, b, test, checked_volume)
}

pub(super) fn literal(elements: Vec<Scalar>, kind: &Kind) -> Result<Scalar, String> {
    match kind {
        Kind::Seq(_) => {
            let value = Scalar::Seq(elements.into());
            check_value(&value, kind)?;
            Ok(value)
        }
        Kind::Dense(_, shape) => pack(&elements, shape, false, checked_volume),
        _ => unreachable!("checked collection type"),
    }
}

pub(super) fn stack(value: &Scalar, kind: &Kind) -> Result<Scalar, String> {
    let (Scalar::Seq(elements), Kind::Dense(_, shape)) = (value, kind) else {
        unreachable!("checked stack types");
    };
    pack(elements, shape, true, checked_volume)
}

pub(super) fn dense_input(
    element: &Kind,
    shape: &[Option<usize>],
    value: &serde_json::Value,
) -> Result<Scalar, String> {
    let items = value
        .as_array()
        .ok_or("expected a JSON array for a dense axis")?;
    if let Some(expected) = shape[0]
        && items.len() != expected
    {
        return Err(format!(
            "array extent {} does not match expected {expected}",
            items.len()
        ));
    }
    let items = items
        .iter()
        .map(|item| match &shape[1..] {
            [] => super::text::input(element, item),
            tail => dense_input(element, tail, item),
        })
        .collect::<Result<Vec<_>, _>>()?;
    pack(&items, shape, false, checked_volume)
}
