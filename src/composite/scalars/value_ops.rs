// Checked collection and text operations shared with generated CPU code.
use super::runtime::{Binary, Kind, Scalar};
use super::{items::LONG, table_storage::Key, texts::Text};
#[allow(unused_imports)]
use crate::integer::{self, prelude::*};
use crate::shared::Arc;
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

impl TryFrom<&Scalar> for Key {
    type Error = &'static str;

    fn try_from(value: &Scalar) -> Result<Self, Self::Error> {
        Ok(match value {
            Scalar::Int(x) => Self::Int(x.clone()),
            Scalar::Bool(x) => Self::Bool(*x),
            Scalar::Rune(x) => Self::Rune(*x),
            Scalar::String(x) => Self::String(x.shared()),
            Scalar::Bytes(x) => Self::Bytes(x.shared()),
            Scalar::Tuple(items) => {
                Self::Tuple(items.iter().map(Self::try_from).collect::<Result<_, _>>()?)
            }
            Scalar::Seq(items) => {
                Self::Seq(items.iter().map(Self::try_from).collect::<Result<_, _>>()?)
            }
            Scalar::Variant(id, case, items) => Self::Variant(
                id.clone(),
                case.clone(),
                items.iter().map(Self::try_from).collect::<Result<_, _>>()?,
            ),
            Scalar::Record(fields) => Self::Record(
                fields
                    .iter()
                    .map(|(label, value)| Self::try_from(value).map(|key| (label.clone(), key)))
                    .collect::<Result<_, _>>()?,
            ),
            _ => return Err("value is not a hashable key"),
        })
    }
}

/// Select one element of a Seq or one cell along a dense array's leading axis.
pub(super) fn major_item(value: &Scalar, index: usize) -> Option<Scalar> {
    match value {
        Scalar::Seq(items) => items.nth(index),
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

pub(super) fn linear_items(value: &Scalar) -> &[Scalar] {
    match value {
        Scalar::Seq(items) => items,
        Scalar::Dense { cells: items, .. } => items,
        _ => unreachable!("checked linear collection"),
    }
}

pub(super) fn linear_len(value: &Scalar) -> usize {
    match value {
        Scalar::Seq(items) => items.len(),
        _ => linear_items(value).len(),
    }
}

pub(super) fn linear_item(value: &Scalar, index: usize) -> Scalar {
    match value {
        Scalar::Seq(items) => items.nth(index).expect("index is within the items"),
        _ => linear_items(value)[index].clone(),
    }
}

/// The numbers of a range, without a list of them.
pub(super) fn range_numbers(value: &Scalar) -> Option<impl Iterator<Item = i64> + use<>> {
    let Scalar::Seq(items) = value else {
        return None;
    };
    let (start, len) = items.as_range()?;
    Some((0..len).map(move |index| start + index as i64))
}

pub(super) fn segment_offset(value: &Scalar) -> Option<usize> {
    let Scalar::Int(value) = value else {
        unreachable!("checked Int offset");
    };
    usize::try_from(value.word_or_error().ok()?).ok()
}

/// An empty offset buffer and a wrong final offset are checked separately.
pub(super) fn invalid_segment_offset(offsets: &[Scalar], len: usize) -> Option<usize> {
    let mut previous = 0;
    for (index, value) in offsets.iter().enumerate() {
        match segment_offset(value) {
            Some(at) if at >= previous && at <= len && (index != 0 || at == 0) => {
                previous = at;
            }
            _ => return Some(index),
        }
    }
    None
}

pub(super) fn valid_segment_offsets(offsets: &[Scalar], len: usize) -> bool {
    invalid_segment_offset(offsets, len).is_none()
        && offsets.last().and_then(segment_offset) == Some(len)
}

/// Join sequences. With a `mark` the first part may grow in place.
pub(super) fn concat_seq<'a, P: Borrow<Scalar>>(parts: &'a [P], mark: Option<u64>) -> Scalar {
    if let [only] = parts {
        return only.borrow().clone();
    }
    let items = |part: &'a P| linear_items(part.borrow());
    let count = |parts: &'a [P]| parts.iter().map(|part| items(part).len()).sum();
    let all = |parts: &'a [P]| parts.iter().flat_map(items).cloned();
    // An append leaves room for the next one; joining many parts does not.
    if let ([first, rest @ ..], Some(mark)) = (parts, mark)
        && let Scalar::Seq(first) = first.borrow()
        && !first.is_empty()
    {
        let added = count(rest);
        if added <= first.len() {
            return match added {
                0 => parts[0].borrow().clone(),
                _ => Scalar::Seq(first.append(mark, added, all(rest))),
            };
        }
    }
    let count = count(parts);
    if count < LONG {
        return Scalar::Seq(collect_exact(count, all(parts)).into());
    }
    let mut joined = Vec::with_capacity(count);
    for part in parts {
        joined.extend_from_slice(items(part));
    }
    Scalar::Seq(joined.into())
}

/// The strings with `separator` between each two.
pub(super) fn join_literal(pieces: &[Scalar], separator: &str) -> Scalar {
    let texts = || {
        pieces.iter().map(|piece| match piece {
            Scalar::String(text) => text.as_ref(),
            _ => unreachable!("checked String pieces"),
        })
    };
    let write = |from: usize| {
        let room = |text: &str| text.len() + separator.len();
        let mut joined = String::with_capacity(texts().skip(from).map(room).sum());
        for (index, text) in texts().enumerate().skip(from) {
            if index > 0 {
                joined.push_str(separator);
            }
            joined.push_str(text);
        }
        joined
    };
    if let Some(Scalar::String(first)) = pieces.first()
        && first.is_long()
    {
        return Scalar::String(first.followed_by(&write(1)));
    }
    let joined = write(0);
    Scalar::String(joined.into())
}

pub(super) fn concat_bytes(parts: &[Scalar]) -> Result<Scalar, String> {
    if let [only] = parts {
        return Ok(only.clone());
    }
    let chunks = parts.iter().map(|part| {
        let Scalar::Bytes(chunk) = part else {
            unreachable!("checked byte sequence");
        };
        chunk
    });
    let size = chunks
        .clone()
        .try_fold(0usize, |size, chunk| size.checked_add(chunk.len()))
        .ok_or("concatenated bytes exceed capacity")?;
    // Bytes that a loop adds to grow in their storage.
    if let [Scalar::Bytes(first), rest @ ..] = parts
        && first.len() >= LONG
        && size - first.len() <= first.len()
    {
        if let [Scalar::Bytes(more)] = rest {
            return Ok(Scalar::Bytes(first.followed_by(more)));
        }
        let more = concat_bytes(rest)?;
        let Scalar::Bytes(more) = more else {
            unreachable!("joined bytes")
        };
        return Ok(Scalar::Bytes(first.followed_by(&more)));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| "concatenated bytes exceed capacity")?;
    for chunk in chunks {
        bytes.extend_from_slice(chunk);
    }
    Ok(Scalar::Bytes(bytes.into()))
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
        if seen.insert(Key::try_from(item)?) {
            items.push(item.clone());
        }
    }
    Ok(linear_result(value, items))
}

pub(super) fn sort(value: &Scalar, keys: &Scalar) -> Result<Scalar, String> {
    let items = linear_items(value);
    let keys = linear_items(keys);
    if items.len() != keys.len() {
        return Err(sort_length_message(keys.len(), items.len()));
    }
    let mut order = (0..items.len()).collect::<Vec<_>>();
    order.sort_by(|&a, &b| keys[a].order(&keys[b]));
    Ok(linear_result(
        value,
        order.into_iter().map(|i| items[i].clone()).collect(),
    ))
}

pub(super) fn reverse(value: &Scalar) -> Scalar {
    linear_result(value, linear_items(value).iter().rev().cloned().collect())
}

pub(super) fn equal_lengths_message(left: usize, right: usize) -> String {
    format!("elementwise arithmetic needs equal lengths, got {left} and {right}")
}

pub(super) fn sort_length_message(keys: usize, items: usize) -> String {
    format!("sortBy has {keys} keys for {items} items")
}

pub(super) fn filter_length_message(mask: usize, items: usize) -> String {
    format!("filter mask has length {mask}; expected {items}")
}

pub(super) fn filter(mask: &Scalar, value: &Scalar) -> Result<Scalar, String> {
    let mask = linear_items(mask);
    if let Scalar::Seq(items) = value
        && items.as_range().is_some()
        && mask.len() == items.len()
    {
        let kept = mask
            .iter()
            .zip(items.values())
            .filter(|(keep, _)| keep.boolean());
        return Ok(Scalar::Seq(
            kept.map(|(_, item)| item).collect::<Vec<_>>().into(),
        ));
    }
    if linear_len(value) != mask.len() {
        return Err(filter_length_message(mask.len(), linear_len(value)));
    }
    let items = linear_items(value);
    let kept = mask
        .iter()
        .zip(items)
        .filter(|(keep, _)| keep.boolean())
        .map(|(_, item)| item.clone())
        .collect();
    Ok(linear_result(value, kept))
}

pub(super) fn axes<T: Copy>(shape: &[T], unit: T, rank: usize) -> impl Iterator<Item = T> + '_ {
    std::iter::repeat_n(unit, rank - shape.len()).chain(shape.iter().copied())
}

pub(super) fn merge_extent(a: usize, b: usize) -> Option<usize> {
    if a == 1 {
        Some(b)
    } else if b == 1 || a == b {
        Some(a)
    } else {
        None
    }
}

/// Arithmetic on two numbers of one type, if the result is one too. In every
/// other case [`Binary::apply`] has to decide: it knows the failures,
/// conversions and Ints beyond 64 bits.
#[inline(always)]
fn real(op: Binary, x: f64, y: f64) -> Option<f64> {
    let value = match op {
        Binary::Add => x + y,
        Binary::Sub => x - y,
        Binary::Mul => x * y,
        // Not finite if `y` is zero.
        Binary::Div => x / y,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// An operand of F64 arithmetic, unless it is an Int above 2^53.
#[inline(always)]
fn exact(value: &Scalar) -> Option<f64> {
    match value {
        &Scalar::Real(x) => Some(x),
        Scalar::Int(x) => match x.word_or_error() {
            Ok(x) if x.unsigned_abs() <= 1 << 53 => Some(x as f64),
            _ => None,
        },
        _ => None,
    }
}

/// See [`real`].
#[inline(always)]
fn single(op: Binary, x: f32, y: f32) -> Option<f32> {
    let value = match op {
        Binary::Add => x + y,
        Binary::Sub => x - y,
        Binary::Mul => x * y,
        Binary::Div => x / y,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// See [`real`]. A quotient of two Ints is an F64.
#[inline(always)]
fn whole(op: Binary, x: i64, y: i64, narrow: bool) -> Option<i64> {
    let value = match op {
        Binary::Add => x.checked_add(y)?,
        Binary::Sub => x.checked_sub(y)?,
        Binary::Mul => x.checked_mul(y)?,
        _ => return None,
    };
    (!narrow || value & !255 == 0).then_some(value)
}

/// Pairs of cells that follow each other in the result.
#[derive(Clone, Copy)]
struct Row<'a> {
    count: usize,
    cells: [&'a [Scalar]; 2],
    /// How far one step goes in each operand. One that is stretched stays.
    steps: [usize; 2],
}

impl<'a> Row<'a> {
    #[inline(always)]
    fn pairs(self) -> impl ExactSizeIterator<Item = (&'a Scalar, &'a Scalar)> {
        let ([a, b], [left, right]) = (self.cells, self.steps);
        (0..self.count).map(move |step| (&a[step * left], &b[step * right]))
    }
}

/// Append a row of elementwise arithmetic.
fn arithmetic(
    op: Binary,
    cell: &Kind,
    cells: &mut Vec<Scalar>,
    row: Row<'_>,
) -> Result<(), String> {
    let start = cells.len();
    // One pass that notes whether every cell is a plain number, and no jump out
    // of it, takes a fraction of the time of a decision for each cell.
    let mut plain = true;
    match (cell, row.pairs().next()) {
        (Kind::Real, Some(_)) => {
            cells.extend(row.pairs().map(|pair| {
                let value = match pair {
                    (&Scalar::Real(x), &Scalar::Real(y)) => real(op, x, y),
                    // Two Ints are only divided. Both are exact, so the F64
                    // nearest to the quotient of the two is that of the Ints.
                    (Scalar::Int(_), Scalar::Int(_)) if op != Binary::Div => None,
                    (x, y) => match (exact(x), exact(y)) {
                        (Some(x), Some(y)) => real(op, x, y),
                        _ => None,
                    },
                };
                plain &= value.is_some();
                Scalar::Real(value.unwrap_or_default())
            }));
        }
        (Kind::F32, Some((Scalar::F32(_), Scalar::F32(_)))) => {
            cells.extend(row.pairs().map(|pair| {
                let value = match pair {
                    (&Scalar::F32(x), &Scalar::F32(y)) => single(op, x, y),
                    _ => None,
                };
                plain &= value.is_some();
                Scalar::F32(value.unwrap_or_default())
            }));
        }
        // A quotient of two Ints is an F64.
        (Kind::Int(_) | Kind::I64 | Kind::U8, Some((Scalar::Int(_), Scalar::Int(_)))) => {
            let narrow = *cell == Kind::U8;
            cells.extend(row.pairs().map(|pair| {
                let value = match pair {
                    (Scalar::Int(x), Scalar::Int(y)) => {
                        match (x.word_or_error(), y.word_or_error()) {
                            (Ok(x), Ok(y)) => whole(op, x, y, narrow),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                plain &= value.is_some();
                Scalar::int(value.unwrap_or_default())
            }));
        }
        _ => plain = false,
    }
    let ruled = |at: usize, (a, b): (&Scalar, &Scalar)| {
        op.apply(a.clone(), b.clone(), cell.clone())
            .map_err(|e| format!("{e} at logical index {at}"))
    };
    if plain {
        debug_assert!((start..).zip(row.pairs()).all(|(at, pair)| {
            cells
                .get(at)
                .is_none_or(|value| same(&ruled(at, pair), value))
        }));
        return Ok(());
    }
    cells.truncate(start);
    for (at, pair) in (start..).zip(row.pairs()) {
        cells.push(ruled(at, pair)?);
    }
    Ok(())
}

/// Whether the rules give this number, bit for bit.
fn same(ruled: &Result<Scalar, String>, value: &Scalar) -> bool {
    match (ruled, value) {
        (Ok(Scalar::Real(x)), Scalar::Real(y)) => x.to_bits() == y.to_bits(),
        (Ok(Scalar::F32(x)), Scalar::F32(y)) => x.to_bits() == y.to_bits(),
        (Ok(Scalar::Int(x)), Scalar::Int(y)) => x == y,
        _ => false,
    }
}

/// Neighbouring axes that are walked as one: how many items, and how far one
/// step goes in each operand. An operand that is stretched stays where it is.
type Walk = [usize; 3];

/// From the innermost axis outwards, without axes of one item.
fn walks(shape: &[usize], [a, b]: [&[usize]; 2]) -> Vec<Walk> {
    let mut walks: Vec<Walk> = Vec::with_capacity(shape.len());
    let mut strides = [1; 2];
    let extents = |own| axes(own, 1, shape.len()).collect::<Vec<_>>();
    let (a, b) = (extents(a), extents(b));
    for (&extent, own) in shape.iter().zip(a.into_iter().zip(b)).rev() {
        let own = [own.0, own.1];
        let [left, right] = [0, 1].map(|side| if own[side] == 1 { 0 } else { strides[side] });
        if extent != 1 {
            match walks.last_mut() {
                Some([count, a, b]) if [*a * *count, *b * *count] == [left, right] => {
                    *count *= extent;
                }
                _ => walks.push([extent, left, right]),
            }
        }
        strides = [0, 1].map(|side| strides[side] * own[side]);
    }
    walks
}

/// Combine `count` pairs of cells in the order of the result, row by row.
#[inline(always)]
fn rows(
    count: usize,
    walks: &[Walk],
    [a, b]: [&[Scalar]; 2],
    mut combine: impl FnMut(&mut Vec<Scalar>, Row<'_>) -> Result<(), String>,
) -> Result<Arc<[Scalar]>, String> {
    let mut cells = Vec::with_capacity(count);
    if count == 0 {
        return Ok(cells.into());
    }
    let (&[inner, left, right], outer) = walks.split_first().unwrap_or((&[1, 0, 0], &[]));
    let mut turns = vec![0; outer.len()];
    let mut at = [0; 2];
    'rows: loop {
        let row = Row {
            count: inner,
            cells: [&a[at[0]..], &b[at[1]..]],
            steps: [left, right],
        };
        combine(&mut cells, row)?;
        for (turn, [extent, left, right]) in turns.iter_mut().zip(outer) {
            *turn += 1;
            at = [at[0] + left, at[1] + right];
            if *turn < *extent {
                continue 'rows;
            }
            *turn = 0;
            at = [at[0] - left * extent, at[1] - right * extent];
        }
        return Ok(cells.into());
    }
}

/// Combine cells in logical order, stretching axes of extent one.
#[inline(always)]
fn broadcast(
    a: &Scalar,
    b: &Scalar,
    combine: impl FnMut(&mut Vec<Scalar>, Row<'_>) -> Result<(), String>,
    volume: fn(&[usize]) -> Result<usize, String>,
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
    let count = volume(&shape)?;
    let cells = rows(count, &walks(&shape, [shape_a, shape_b]), [a, b], combine)?;
    Ok(Scalar::Dense {
        shape: shape.into(),
        cells,
    })
}

pub(super) fn mask(
    a: &Scalar,
    b: &Scalar,
    test: impl Fn(&Scalar, &Scalar) -> bool,
    volume: fn(&[usize]) -> Result<usize, String>,
) -> Result<Scalar, String> {
    let combine = |cells: &mut Vec<Scalar>, row: Row<'_>| {
        cells.extend(row.pairs().map(|(a, b)| Scalar::Bool(test(a, b))));
        Ok(())
    };
    broadcast(a, b, combine, volume)
}

/// Arithmetic between a collection and a number, or two collections of the
/// same shape. `cell` is the kind of one result.
pub(super) fn elementwise(
    op: Binary,
    a: &Scalar,
    b: &Scalar,
    cell: &Kind,
    volume: fn(&[usize]) -> Result<usize, String>,
) -> Result<Scalar, String> {
    let combine = |cells: &mut Vec<Scalar>, row: Row<'_>| arithmetic(op, cell, cells, row);
    let (count, walk, items): (usize, Walk, [&[Scalar]; 2]) = match (a, b) {
        (Scalar::Seq(a), Scalar::Seq(b)) => {
            if a.len() != b.len() {
                return Err(equal_lengths_message(a.len(), b.len()));
            }
            (a.len(), [a.len(), 1, 1], [a, b])
        }
        (Scalar::Seq(a), b) => (a.len(), [a.len(), 1, 0], [a, std::slice::from_ref(b)]),
        (a, Scalar::Seq(b)) => (b.len(), [b.len(), 0, 1], [std::slice::from_ref(a), b]),
        _ => return broadcast(a, b, combine, volume),
    };
    Ok(Scalar::Seq(rows(count, &[walk], items, combine)?.into()))
}

/// A checked left fold with add or multiply, as for arrays.
pub(super) fn overflow_message(name: &str, index: usize) -> String {
    format!("{name} overflow at logical index {index}")
}

/// A total of whole numbers has no item that is at fault.
pub(super) fn total_overflow(op: Binary) -> String {
    let name = if op == Binary::Mul { "product" } else { "sum" };
    format!("{name} overflow")
}

/// The same for items that are U8.
pub(super) fn u8_total(op: Binary) -> String {
    let name = if op == Binary::Mul { "product" } else { "sum" };
    format!("{name} overflow: the result is above 255 ({name}(map(toInt, xs)) gives an Int)")
}

pub(super) fn reduce(op: Binary, value: &Scalar, cell: &Kind) -> Result<Scalar, String> {
    let name = if op == Binary::Mul { "product" } else { "sum" };
    let start = i32::from(op == Binary::Mul);
    let items = match cell {
        Kind::Real | Kind::F32 => linear_items(value),
        _ => return whole_total(op, value, cell),
    };
    // Bare numbers up to the first item that is not that simple.
    let mut done = 0;
    let start = if *cell == Kind::F32 {
        let mut total = start as f32;
        for item in items {
            let &Scalar::F32(x) = item else { break };
            let Some(next) = single(op, total, x) else {
                break;
            };
            (total, done) = (next, done + 1);
        }
        Scalar::F32(total)
    } else {
        let mut total = f64::from(start);
        for item in items {
            let &Scalar::Real(x) = item else { break };
            let Some(next) = real(op, total, x) else {
                break;
            };
            (total, done) = (next, done + 1);
        }
        Scalar::Real(total)
    };
    items
        .iter()
        .enumerate()
        .skip(done)
        .try_fold(start, |total, (index, item)| {
            op.apply(total, item.clone(), cell.clone())
                .map_err(|_| overflow_message(name, index))
        })
}

/// The total of whole numbers stops only if the result itself does not fit.
fn whole_total(op: Binary, value: &Scalar, cell: &Kind) -> Result<Scalar, String> {
    let total = word_total(op, value);
    match cell {
        Kind::U8 => total
            .filter(|total| (0..=255).contains(total))
            .ok_or_else(|| u8_total(op)),
        Kind::Int(_) if total.is_none() => return large_total(op, value),
        _ => total.ok_or_else(|| total_overflow(op)),
    }
    .map(Scalar::int)
}

/// None if it, or an item, needs more than 64 bits.
fn word_total(op: Binary, value: &Scalar) -> Option<i64> {
    let multiply = op == Binary::Mul;
    if let Scalar::Seq(items) = value
        && let Some((start, count)) = items.as_range()
    {
        return if multiply {
            crate::totals::range_product(start, count as u64)
        } else {
            crate::totals::range_sum(start, count as u64)
        };
    }
    let word = |item: &Scalar| match item {
        Scalar::Int(item) => item.word_or_error().ok(),
        _ => unreachable!("checked whole items"),
    };
    let items = linear_items(value);
    let quick = items.iter().try_fold(i64::from(multiply), |total, item| {
        if multiply {
            total.checked_mul(word(item)?)
        } else {
            total.checked_add(word(item)?)
        }
    });
    quick.or_else(|| {
        let words = items.iter().map(word).collect::<Option<Vec<_>>>()?;
        if multiply {
            crate::totals::product(words.into_iter())
        } else {
            crate::totals::sum(words.into_iter())
        }
    })
}

/// The total of Ints that needs more than 64 bits. In a stock build this only
/// finds the words for it.
#[cold]
fn large_total(op: Binary, value: &Scalar) -> Result<Scalar, String> {
    use integer::{Integer, arithmetic};
    let multiply = op == Binary::Mul;
    let mut total = Integer::from(i64::from(multiply));
    if let Scalar::Seq(items) = value
        && let Some((start, count)) = items.as_range()
    {
        if multiply {
            for number in (0..count).map(|at| start + at as i64) {
                total = arithmetic(op, &total, &number.into())?;
            }
            return Ok(Scalar::Int(total));
        }
        // count × (first + last) ÷ 2
        let (start, count) = (Integer::from(start), Integer::from(count as i64));
        let mut twice = start.clone();
        for (op, with) in [
            (Binary::Add, start),
            (Binary::Add, count.clone()),
            (Binary::Sub, 1.into()),
            (Binary::Mul, count),
            (Binary::Quotient, 2.into()),
        ] {
            twice = arithmetic(op, &twice, &with)?;
        }
        return Ok(Scalar::Int(twice));
    }
    for item in linear_items(value) {
        let Scalar::Int(item) = item else {
            unreachable!("checked Int items");
        };
        total = arithmetic(op, &total, item)?;
    }
    Ok(Scalar::Int(total))
}

pub(super) fn offset(value: &Scalar) -> Result<usize, String> {
    let Scalar::Int(i) = value else {
        unreachable!("checked Int offset");
    };
    let word = i.word_or_error();
    let word = word.map_err(|_| format!("index {i} is out of bounds"))?;
    usize::try_from(word).map_err(|_| index_bounds_message(word))
}

pub(super) fn byte_offsets(starts: impl Iterator<Item = usize>, end: usize) -> Scalar {
    Scalar::Seq(
        starts
            .chain([end])
            .map(|at| Scalar::int(at as i64))
            .collect(),
    )
}

pub(super) fn slice_bytes(text: &str, start: &Scalar, end: &Scalar) -> Scalar {
    let part = offset(start)
        .ok()
        .zip(offset(end).ok())
        .and_then(|(start, end)| text.get(start..end));
    Scalar::Option(part.map(|s| Scalar::String(s.into()).into()))
}

/// The nearest binary64 to a decimal spelling, or `None` if the text is not one
/// or the number is not finite.
pub(super) fn real_from_decimal(text: &str) -> Scalar {
    let value = is_decimal(text.as_bytes()).then(|| text.parse::<f64>().ok());
    let finite = value.flatten().filter(|x| x.is_finite());
    Scalar::Option(finite.map(|x| Scalar::Real(x).into()))
}

/// Whether a text is `[+-]?([0-9]+(.[0-9]*)?|.[0-9]+)([eE][+-]?[0-9]+)?`. Rust also reads
/// names such as `inf`. The native `utf8_v1.rs` has a copy.
fn is_decimal(text: &[u8]) -> bool {
    /// How many digits the text starts with, and the rest.
    fn digits(text: &[u8]) -> (usize, &[u8]) {
        let count = text.iter().take_while(|b| b.is_ascii_digit()).count();
        (count, &text[count..])
    }
    fn unsigned(text: &[u8]) -> &[u8] {
        match text {
            [b'+' | b'-', rest @ ..] => rest,
            _ => text,
        }
    }
    let (mut count, mut rest) = digits(unsigned(text));
    if let [b'.', fraction @ ..] = rest {
        let (more, after) = digits(fraction);
        (count, rest) = (count + more, after);
    }
    let mut valid = count > 0;
    if let [b'e' | b'E', exponent @ ..] = rest {
        (count, rest) = digits(unsigned(exponent));
        valid &= count > 0;
    }
    valid && rest.is_empty()
}

pub(super) fn split_literal(text: &Text, separator: &str) -> Scalar {
    let mut chars = separator.chars();
    match (chars.next(), chars.next()) {
        (None, _) => split_counted(text, None, text.split("")),
        // Searching for a character is much faster than for a string.
        (Some(only), None) => {
            split_counted(text, Some(text.matches(only).count() + 1), text.split(only))
        }
        _ => split_counted(
            text,
            Some(text.matches(separator).count() + 1),
            text.split(separator),
        ),
    }
}

fn split_counted<'a>(
    text: &Text,
    count: Option<usize>,
    parts: impl Iterator<Item = &'a str>,
) -> Scalar {
    let mut parts = parts.map(|part| Scalar::String(part.into()));
    Scalar::Seq(match count {
        // Without a separator, the only part is the text itself.
        Some(1) => [Scalar::String(text.clone())].into(),
        Some(count) => collect_exact(count, parts).into(),
        None => parts.by_ref().collect(),
    })
}

/// Collect `count` items with one allocation.
fn collect_exact(count: usize, mut items: impl Iterator<Item = Scalar>) -> Arc<[Scalar]> {
    (0..count)
        .map(|_| items.next().expect("counted items"))
        .collect()
}

pub(super) fn index(value: &Scalar, index: &Scalar) -> Result<Scalar, String> {
    let index = offset(index)?;
    match value {
        Scalar::String(s) => s.chars().nth(index).map(Scalar::Rune),
        Scalar::Bytes(b) => b.get(index).map(|&byte| Scalar::int(i64::from(byte))),
        _ => major_item(value, index),
    }
    .ok_or_else(|| index_bounds_message(index as i64))
}

pub(super) fn index_bounds_message(index: i64) -> String {
    if usize::try_from(index).is_err() {
        format!("offset {index} is out of bounds")
    } else {
        format!("index {index} is out of bounds")
    }
}

pub(super) fn slice_bounds_message(start: usize, end: usize) -> String {
    format!("slice {start}..{end} is out of bounds")
}

pub(super) fn slice(value: &Scalar, start: &Scalar, end: &Scalar) -> Result<Scalar, String> {
    let (start, end) = (offset(start)?, offset(end)?);
    let range = start..end;
    match value {
        Scalar::String(s) => rune_slice(s, start, end).map(|part| Scalar::String(part.into())),
        Scalar::Bytes(b) => b.get(range).map(|part| Scalar::Bytes(part.into())),
        Scalar::Seq(xs) => xs.part(range).map(Scalar::Seq),
        _ => unreachable!("checked slice operand"),
    }
    .ok_or_else(|| slice_bounds_message(start, end))
}

fn rune_slice(text: &str, start: usize, end: usize) -> Option<&str> {
    let count = end.checked_sub(start)?;
    let mut boundaries = text.char_indices().map(|(i, _)| i).chain([text.len()]);
    let first = boundaries.nth(start)?;
    let last = if count == 0 {
        first
    } else {
        boundaries.nth(count - 1)?
    };
    Some(&text[first..last])
}

pub(super) fn interpolate(text: &mut String, value: &Scalar) {
    match value {
        Scalar::String(value) => text.push_str(value),
        Scalar::Rune(value) => text.push(*value),
        value => write!(text, "{value}").unwrap(),
    }
}

pub(super) fn decode_utf8(bytes: &[u8]) -> Scalar {
    Scalar::Result(
        std::str::from_utf8(bytes)
            .map(|text| Scalar::String(text.into()).into())
            .map_err(|error| Scalar::Utf8Error(error.valid_up_to()).into()),
    )
}

pub(super) fn from_runes(runes: &[Scalar]) -> Scalar {
    let text = runes.iter().map(|value| match value {
        Scalar::Rune(ch) => *ch,
        _ => unreachable!("checked rune sequence"),
    });
    Scalar::String(text.collect::<String>().into())
}

pub(super) fn utf8_error_offset(value: &Scalar) -> Result<Scalar, String> {
    match value {
        Scalar::Result(Err(error)) => match error.as_ref() {
            Scalar::Utf8Error(offset) => Ok(Scalar::int(*offset as i64)),
            _ => unreachable!("checked Utf8Error"),
        },
        Scalar::Result(Ok(_)) => Err("successful UTF-8 decode has no error offset".into()),
        _ => unreachable!("checked UTF-8 result"),
    }
}

pub(super) fn rune_ids(text: &str, alphabet: &str) -> Scalar {
    let mut ids = HashMap::new();
    for (index, rune) in alphabet.chars().enumerate() {
        ids.entry(rune).or_insert(index as i64);
    }
    let tokens = text
        .chars()
        .enumerate()
        .map(|(offset, rune)| {
            ids.get(&rune)
                .copied()
                .map(Scalar::int)
                .ok_or(Scalar::int(offset as i64))
        })
        .collect::<Result<_, _>>();
    Scalar::Result(
        tokens
            .map(|items| Scalar::Seq(items).into())
            .map_err(Into::into),
    )
}
