use super::runtime::{Kind, Scalar};
use std::{collections::HashSet, sync::Arc};

impl Kind {
    pub(super) fn seq(element: Self) -> Self {
        Self::Seq(element.into())
    }

    fn dense_element(&self) -> bool {
        self.numeric() || matches!(self, Self::Bool | Self::Rune)
    }

    pub(super) fn parse_collection(
        text: &str,
        depth: usize,
        names: &super::BTreeMap<String, super::Nominal>,
    ) -> Option<Self> {
        let (head, tail) = text.split_once(char::is_whitespace)?;
        let tail = tail.trim();
        match head {
            "Seq" => return Some(Self::seq(Self::parse_at(tail, depth + 1, names)?)),
            "Set" => return Some(Self::Set(Self::parse_at(tail, depth + 1, names)?.into())),
            "Option" => return Some(Self::Option(Self::parse_at(tail, depth + 1, names)?.into())),
            "Map" | "Result" => {
                let key = crate::products::split_where(tail, char::is_whitespace).next()?;
                let value = &tail[key.len()..];
                let key = Self::parse_at(key, depth + 1, names)?.into();
                let value = Self::parse_at(value, depth + 1, names)?.into();
                return Some(if head == "Map" {
                    Self::Map(key, value)
                } else {
                    Self::Result(key, value)
                });
            }
            _ => {}
        }
        let (el, dims) = tail.split_once(char::is_whitespace)?;
        let el = Self::parse_at(el, depth + 1, names)?;
        if !el.dense_element() {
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
    if let Some(Kind::Seq(el)) = hint {
        for &id in elements {
            if !el.accepts(&slots[id]) {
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
    let first = context
        .or_else(|| elements.next().cloned())
        .ok_or("empty literal needs a Seq or dense array type")?;
    let element = elements.try_fold(first, |a, b| common_element(&a, b))?;
    if !element.dense_element() && !matches!(element, Kind::Dense(..)) {
        if matches!(element, Kind::Seq(_)) {
            return Err("nested sequence literal needs an explicit Seq context".into());
        }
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
        (Kind::Dense(..), _) | (_, Kind::Dense(..)) => Err(ragged()),
        _ => a
            .common(b)
            .ok_or_else(|| format!("collection elements need one type, got {a} and {b}")),
    }
}

fn check_shape(actual: &[usize], expected: &[Option<usize>]) -> Result<(), String> {
    if actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(&actual, expected)| expected.is_none_or(|n| n == actual))
    {
        Ok(())
    } else {
        let expected = expected
            .iter()
            .map(|n| n.map_or_else(|| "_".into(), |n| n.to_string()))
            .collect::<Vec<_>>()
            .join(", ");
        Err(format!(
            "shape {actual:?} does not match expected [{expected}]"
        ))
    }
}

pub(super) fn check_value(value: &Scalar, expected: &Kind) -> Result<(), String> {
    match (value, expected) {
        (Scalar::Option(Some(value)), Kind::Option(kind))
        | (Scalar::Result(Ok(value)), Kind::Result(kind, _))
        | (Scalar::Result(Err(value)), Kind::Result(_, kind)) => check_value(value, kind),
        (Scalar::Transition { state, .. }, Kind::Transition(kind)) => check_value(state, kind),
        (Scalar::Dense { shape, .. }, Kind::Dense(_, expected)) => check_shape(shape, expected),
        (Scalar::Seq(items), Kind::Seq(el)) if el.needs_interpreter() => {
            items.iter().try_for_each(|item| check_value(item, el))
        }
        (Scalar::Map(entries), Kind::Map(_, el)) if el.needs_interpreter() => entries
            .iter()
            .try_for_each(|(_, item)| check_value(item, el)),
        (Scalar::Tuple(items), Kind::Tuple(kinds)) => items
            .iter()
            .zip(kinds.iter())
            .try_for_each(|(item, kind)| check_value(item, kind)),
        (Scalar::Record(fields), Kind::Record(kinds)) => fields
            .iter()
            .zip(kinds.iter())
            .try_for_each(|((_, item), (_, kind))| check_value(item, kind)),
        _ => Ok(()),
    }
}

/// Select one element of a Seq or one cell along a dense array's leading axis.
pub(super) fn major_item(value: &Scalar, index: usize) -> Option<Scalar> {
    match value {
        Scalar::Seq(items) => items.get(index).cloned(),
        Scalar::Dense { shape, cells } if index < shape[0] => {
            if shape.len() == 1 {
                return cells.get(index).cloned();
            }
            let stride = cells.len() / shape[0];
            let start = index * stride;
            Some(Scalar::Dense {
                shape: shape[1..].into(),
                cells: cells[start..start + stride].into(),
            })
        }
        _ => None,
    }
}

fn axes<T: Copy>(shape: &[T], unit: T, rank: usize) -> impl Iterator<Item = T> + '_ {
    std::iter::repeat_n(unit, rank - shape.len()).chain(shape.iter().copied())
}

fn merge_extent(a: usize, b: usize) -> Option<usize> {
    if a == 1 {
        Some(b)
    } else if b == 1 || a == b {
        Some(a)
    } else {
        None
    }
}

pub(super) fn mask_kind(a: &Kind, b: &Kind, numeric: bool) -> Result<Kind, String> {
    fn parts(kind: &Kind) -> (&Kind, &[Option<usize>]) {
        match kind {
            Kind::Dense(el, shape) => (el, shape),
            scalar => (scalar, &[]),
        }
    }
    let fail = || {
        format!(
            "expected compatible {}dense comparison operands, got {a} and {b}",
            if numeric { "numeric " } else { "" }
        )
    };
    let (el_a, shape_a) = parts(a);
    let (el_b, shape_b) = parts(b);
    let rank = shape_a.len().max(shape_b.len());
    if rank == 0
        || !el_a.dense_element()
        || el_a.common(el_b).is_none()
        || (numeric && !el_a.numeric())
    {
        return Err(fail());
    }
    let shape = axes(shape_a, Some(1), rank)
        .zip(axes(shape_b, Some(1), rank))
        .map(|(a, b)| match (a, b) {
            (Some(a), Some(b)) => merge_extent(a, b).map(Some).ok_or_else(fail),
            (Some(n), None) | (None, Some(n)) if n != 1 => Ok(Some(n)),
            _ => Ok(None),
        })
        .collect::<Result<_, _>>()?;
    Ok(Kind::Dense(Kind::Bool.into(), shape))
}

pub(super) fn mask(
    a: &Scalar,
    b: &Scalar,
    test: impl Fn(&Scalar, &Scalar) -> bool,
) -> Result<Scalar, String> {
    fn parts(value: &Scalar) -> (&[Scalar], &[usize]) {
        match value {
            Scalar::Dense { shape, cells } => (cells, shape),
            scalar => (std::slice::from_ref(scalar), &[]),
        }
    }
    let (a, shape_a) = parts(a);
    let (b, shape_b) = parts(b);
    let rank = shape_a.len().max(shape_b.len());
    let shape = axes(shape_a, 1, rank)
        .zip(axes(shape_b, 1, rank))
        .map(|(a, b)| merge_extent(a, b))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| format!("cannot broadcast shapes {shape_a:?} and {shape_b:?}"))?;
    let count = super::super::arrays::checked_volume(&shape)?;
    let cells = (0..count)
        .map(|mut index| {
            let mut left = 0;
            let mut right = 0;
            let mut left_stride = 1;
            let mut right_stride = 1;
            let left_axes = shape_a.iter().rev().copied().chain(std::iter::repeat(1));
            let right_axes = shape_b.iter().rev().copied().chain(std::iter::repeat(1));
            for ((&extent, m), n) in shape.iter().rev().zip(left_axes).zip(right_axes) {
                let axis = index % extent;
                index /= extent;
                left += (axis % m) * left_stride;
                right += (axis % n) * right_stride;
                left_stride *= m;
                right_stride *= n;
            }
            Scalar::Bool(test(&a[left], &b[right]))
        })
        .collect();
    Ok(Scalar::Dense {
        shape: shape.into(),
        cells,
    })
}

pub(super) fn linear_items(value: &Scalar) -> &[Scalar] {
    match value {
        Scalar::Seq(items) | Scalar::Dense { cells: items, .. } => items,
        _ => unreachable!("checked linear collection"),
    }
}

fn linear_result(template: &Scalar, items: Vec<Scalar>) -> Scalar {
    match template {
        Scalar::Seq(_) => Scalar::Seq(items.into()),
        _ => Scalar::Dense {
            shape: [items.len()].into(),
            cells: items.into(),
        },
    }
}

pub(super) fn distinct(value: &Scalar) -> Result<Scalar, String> {
    let mut seen = HashSet::new();
    let mut items = vec![];
    for item in linear_items(value) {
        if seen.insert(super::keys::Key::try_from(item)?) {
            items.push(item.clone());
        }
    }
    Ok(linear_result(value, items))
}

pub(super) fn sort(value: &Scalar, keys: &Scalar) -> Result<Scalar, String> {
    let items = linear_items(value);
    let keys = linear_items(keys);
    if items.len() != keys.len() {
        return Err(format!(
            "sortBy has {} keys for {} items",
            keys.len(),
            items.len()
        ));
    }
    let mut order = (0..items.len()).collect::<Vec<_>>();
    order.sort_by(|&a, &b| keys[a].order(&keys[b]));
    Ok(linear_result(
        value,
        order.into_iter().map(|i| items[i].clone()).collect(),
    ))
}

fn pack(
    elements: &[Scalar],
    expected: &[Option<usize>],
    stack_sequences: bool,
) -> Result<Scalar, String> {
    let mut child_shape = None;
    let mut children = Vec::with_capacity(elements.len());
    for (i, element) in elements.iter().enumerate() {
        let element = match element {
            Scalar::Seq(items) if stack_sequences => pack(items, &expected[1..], true)?,
            item => item.clone(),
        };
        let shape = match &element {
            Scalar::Dense { shape, .. } => shape.as_ref(),
            _ => &[],
        };
        if let Some(first) = &child_shape {
            if first != shape {
                return Err(format!(
                    "element {} has shape {shape:?}; expected {first:?}",
                    i + 1
                ));
            }
        } else {
            child_shape = Some(shape.to_vec());
        }
        children.push(element);
    }
    let mut shape = vec![elements.len()];
    if let Some(child_shape) = child_shape {
        shape.extend(child_shape);
    } else {
        for extent in &expected[1..] {
            shape.push(extent.ok_or("empty collection needs a known element shape")?);
        }
    }
    check_shape(&shape, expected)?;
    let count = super::super::arrays::checked_volume(&shape)?;
    let mut cells = Vec::with_capacity(count);
    for child in children {
        match child {
            Scalar::Dense { cells: source, .. } => cells.extend(source.iter().cloned()),
            scalar => cells.push(scalar),
        }
    }
    Ok(Scalar::Dense {
        shape: shape.into(),
        cells: cells.into(),
    })
}

pub(super) fn literal(elements: Vec<Scalar>, kind: &Kind) -> Result<Scalar, String> {
    match kind {
        Kind::Seq(_) => {
            let value = Scalar::Seq(elements.into());
            check_value(&value, kind)?;
            Ok(value)
        }
        Kind::Dense(_, shape) => pack(&elements, shape, false),
        _ => unreachable!("checked collection type"),
    }
}

pub(super) fn stack(value: &Scalar, kind: &Kind) -> Result<Scalar, String> {
    let (Scalar::Seq(elements), Kind::Dense(_, shape)) = (value, kind) else {
        unreachable!("checked stack types");
    };
    pack(elements, shape, true)
}

pub(super) fn filter(mask: &Scalar, value: &Scalar) -> Result<Scalar, String> {
    fn items(value: &Scalar) -> &[Scalar] {
        match value {
            Scalar::Seq(xs) | Scalar::Dense { cells: xs, .. } => xs,
            _ => unreachable!("checked filter types"),
        }
    }
    let mask = items(mask);
    let xs = items(value);
    if mask.len() != xs.len() {
        return Err(format!(
            "filter mask has length {}; expected {}",
            mask.len(),
            xs.len()
        ));
    }
    let kept = mask
        .iter()
        .zip(xs.iter())
        .filter(|(keep, _)| keep.boolean())
        .map(|(_, item)| item.clone())
        .collect::<Vec<_>>();
    Ok(match value {
        Scalar::Seq(_) => Scalar::Seq(kept.into()),
        _ => Scalar::Dense {
            shape: [kept.len()].into(),
            cells: kept.into(),
        },
    })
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
    pack(&items, shape, false)
}
