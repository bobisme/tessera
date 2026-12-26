//! Private SSA layouts for fixed, by-value aggregates. Tagged layouts reserve
//! typed lanes for each alternative; inactive lanes contain inert padding.
use super::{
    layouts::{CONVERT, Layouts},
    scalar_type,
};
use crate::composite::scalars::{Kind, LinkedTypes, Nominal, patterns::SumCase};
use crate::native_ssa::{
    BlockId, Compare, Constant, Error, Location, Metadata, Op, Problem, Type, ValueId,
    builder::Builder,
    storage::{Owner, Param},
};
use crate::products::Layout;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;

pub(super) fn result_types(results: &Layout<(usize, Shape)>) -> Vec<Type> {
    let mut types = Vec::new();
    let _: Result<_, std::convert::Infallible> = results.try_map(&mut |(_, shape)| {
        shape.append_types(&mut types);
        Ok(())
    });
    types
}

pub(super) fn owned_parameters(
    shapes: &[Shape],
    cases: &[(usize, usize)],
) -> Result<Vec<Param>, &'static str> {
    let mut tags: BTreeMap<_, _> = cases.iter().copied().collect();
    if tags.len() != cases.len() {
        return Err("duplicate owned aggregate input tag");
    }
    let mut params: Vec<_> = shapes
        .iter()
        .flat_map(Shape::types)
        .map(|ty| {
            if ty == Type::TEXT {
                Param::Read
            } else {
                Param::Scalar
            }
        })
        .collect();
    let mut offset = 0;
    for shape in shapes {
        shape.take_active(offset, &mut tags, &mut params)?;
        offset += shape.width();
    }
    if !tags.is_empty() {
        return Err("unused owned aggregate input tag");
    }
    Ok(params)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Case {
    Sum(SumCase),
    /// What the step of a loop returns.
    Continue,
    Stop,
    Named(Nominal, String),
    /// Every value of a member of an error set that contains itself. The
    /// payload is its box, so passing an error into the set does not open it.
    Member(Nominal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    Empty,
    Leaf(Type),
    /// A collection stored as `buffer<rows>` and the layout of its rows. The
    /// order of a table's rows carries no meaning.
    Rows {
        table: bool,
        item: usize,
        /// Its element type has no values, as in the type of `[]`.
        empty: bool,
    },
    /// One owner of a block whose only row, of this layout, holds a value of a
    /// type that contains itself. The block never changes, and copies share it.
    Boxed(usize),
    /// An interned I/O failure, or a RandomError, which is one at a `systemSeed`.
    /// Equality compares its error, not its site.
    Error,
    /// A file stream that was not read yet: its path, its chunk size and the
    /// step that made it. It holds no open file. It has no equality.
    Stream,
    Product(Vec<Self>),
    Tagged(Vec<(Case, Self)>),
}

/// Leaves admitted besides primitive scalars and text.
#[derive(Clone, Copy)]
pub(super) enum Leaves {
    Plain,
    /// Flat i64 spans inside tuples, records, Option and Result.
    Spans {
        tables: bool,
        /// Collections with String or Rune fields, and Rune scalars.
        rows: bool,
        /// Variant payloads, also of opaque types, hold any admitted lane,
        /// including bytes.
        values: bool,
        /// Native strings, I/O errors and handles of ordered effects.
        host: bool,
    },
}

/// What a lane holds besides its type.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Value,
    /// The number of the selected alternative.
    Tag,
    Rows {
        table: bool,
        item: usize,
    },
    Boxed(usize),
    Error,
    Stream,
}

impl Shape {
    /// The row of a box: the tag and payloads of its variant.
    pub(super) fn of_box(
        kind: &Kind,
        types: &LinkedTypes,
        leaves: Leaves,
        layouts: &Layouts<'_>,
    ) -> Result<Self, &'static str> {
        let (Kind::Nominal(id) | Kind::Applied(id, _)) = kind else {
            unreachable!("only a variant contains itself")
        };
        let child =
            |kind: &Kind| Self::for_kind(kind, types, 1, &Cell::new(512), leaves, Some(layouts));
        let ids = std::slice::from_ref(id);
        let shape = Self::cases(kind, ids, types, true, &|_| None, &child)?;
        if shape.width() > 256 {
            return Err("aggregate layout exceeds 256 SSA values");
        }
        Ok(shape)
    }

    /// The alternatives of a variant or of a set of errors. `boxed` finds the
    /// row of a member that has a box.
    fn cases(
        kind: &Kind,
        ids: &[Nominal],
        types: &LinkedTypes,
        values: bool,
        boxed: &dyn Fn(&Nominal) -> Option<Result<usize, &'static str>>,
        payload: &dyn Fn(&Kind) -> Result<Self, &'static str>,
    ) -> Result<Self, &'static str> {
        let mut cases = Vec::new();
        for id in ids {
            if id.secret || id.opaque && !values {
                return Err("opaque variants are outside the native aggregate subset");
            }
            if let Some(item) = boxed(id) {
                cases.push((Case::Member(id.clone()), Self::Boxed(item?)));
                continue;
            }
            for ctor in types.cases.get(id).ok_or("missing linked variant layout")? {
                let fields = ctor
                    .payload_kinds(kind, &types.names)
                    .map_err(|_| "cannot specialize linked variant payload")?;
                cases.push((
                    Case::Named(id.clone(), ctor.case.clone()),
                    Self::Product(fields.iter().map(payload).collect::<Result<_, _>>()?),
                ));
                if cases.len() > 256 {
                    return Err("aggregate layout has too many alternatives");
                }
            }
        }
        Ok(Self::Tagged(cases))
    }

    pub(super) fn of_profile(
        kind: &Kind,
        types: &LinkedTypes,
        leaves: Leaves,
        layouts: Option<&Layouts<'_>>,
    ) -> Result<Self, &'static str> {
        let shape = Self::for_kind(kind, types, 0, &Cell::new(512), leaves, layouts)?;
        if shape.width() > 256 {
            return Err("aggregate layout exceeds 256 SSA values");
        }
        Ok(shape)
    }

    fn for_kind(
        kind: &Kind,
        types: &LinkedTypes,
        depth: usize,
        budget: &Cell<usize>,
        leaves: Leaves,
        layouts: Option<&Layouts<'_>>,
    ) -> Result<Self, &'static str> {
        if depth == 32 {
            return Err("recursive or deeply nested aggregate layout");
        }
        let remaining = budget
            .get()
            .checked_sub(1)
            .ok_or("aggregate layout is too complex")?;
        budget.set(remaining);
        let host = matches!(leaves, Leaves::Spans { host: true, .. });
        let rows = matches!(leaves, Leaves::Spans { rows: true, .. });
        let child = |kind: &Kind| Self::for_kind(kind, types, depth + 1, budget, leaves, layouts);
        // Outside the value profile no span owner enters a variant payload.
        let values = matches!(leaves, Leaves::Spans { values: true, .. });
        let payload_leaves = if values { leaves } else { Leaves::Plain };
        let payload =
            |kind: &Kind| Self::for_kind(kind, types, depth + 1, budget, payload_leaves, layouts);
        let nominal = |ids: &[Nominal]| {
            let set = matches!(kind, Kind::ErrorSet(_));
            let boxed = |kind: &Kind| {
                let layouts = layouts.filter(|_| values)?;
                (layouts.boxes.is_boxed(kind)).then(|| layouts.boxed(kind))
            };
            if !set && let Some(item) = boxed(kind) {
                return item.map(Self::Boxed);
            }
            let member = |id: &Nominal| {
                let item = boxed(&Kind::Nominal(id.clone())).filter(|_| set)?;
                layouts?.members.set(true);
                Some(item)
            };
            Self::cases(kind, ids, types, values, &member, &payload)
        };
        Ok(match kind {
            Kind::Unit | Kind::Bottom => Self::Empty,
            _ if matches!(leaves, Leaves::Spans { tables, .. } if super::sequence::is_span(kind, tables)) => {
                Self::Leaf(super::sequence::BUFFER)
            }
            _ if host && super::effects::file_stream(kind) => Self::Stream,
            // Row-major cells, then the extents.
            kind if values && let Some((cell, extents)) = super::matrices::parts(kind) => {
                let mut lanes = vec![child(&super::matrices::cells(cell))?];
                lanes.extend(extents.iter().map(|_| Self::Leaf(Type::I64)));
                Self::Product(lanes)
            }
            Kind::Seq(_) | Kind::Dense(..) | Kind::Map(..) | Kind::Set(_) if rows => Self::Rows {
                table: matches!(kind, Kind::Map(..) | Kind::Set(_)),
                item: layouts.ok_or(super::COLLECTIONS)?.rows(kind)?,
                empty: vacant(kind),
            },
            Kind::Rune if rows => Self::Leaf(Type::I64),
            Kind::String => Self::Leaf(Type::TEXT),
            // Names that are not UTF-8 have an injective text form.
            Kind::NativeString | Kind::Path if host => Self::Leaf(Type::TEXT),
            // A random key has one encoding, so equal bytes are equal keys.
            Kind::Bytes | Kind::RandomKey if values => Self::Leaf(Type::BYTES),
            // The offset of the first invalid byte.
            Kind::Utf8Error if values => Self::Leaf(Type::I64),
            // Nanoseconds: since the Unix epoch, as they are, and since the
            // first reading of the only monotonic clock.
            Kind::Timestamp | Kind::Duration | Kind::Instant if values => Self::Leaf(Type::I64),
            Kind::IoError | Kind::RandomSeedError if host => Self::Error,
            // Only an operation of the host makes one.
            Kind::IoError | Kind::RandomSeedError if values => Self::Empty,
            // Numbers that only the scheduler resolves.
            Kind::Task(_) | Kind::Sender(_) | Kind::Receiver(_) if host => Self::Leaf(Type::I64),
            // A number that only the table of sockets resolves.
            Kind::NetHandle if host => Self::Leaf(Type::I64),
            Kind::Tuple(fields) => {
                Self::Product(fields.iter().map(child).collect::<Result<_, _>>()?)
            }
            Kind::Record(fields) => Self::Product(
                fields
                    .iter()
                    .map(|(_, kind)| child(kind))
                    .collect::<Result<_, _>>()?,
            ),
            Kind::Option(element) => Self::Tagged(vec![
                (Case::Sum(SumCase::None), Self::Empty),
                (Case::Sum(SumCase::Some), child(element)?),
            ]),
            Kind::Result(ok, error) => Self::Tagged(vec![
                (Case::Sum(SumCase::Ok), child(ok)?),
                (Case::Sum(SumCase::Err), child(error)?),
            ]),
            Kind::Nominal(id) | Kind::Applied(id, _) => nominal(std::slice::from_ref(id))?,
            Kind::ErrorSet(ids) => nominal(ids)?,
            // A flag for `Stop`, then the value.
            Kind::Transition(state, stop) if values && layouts.is_some_and(|l| l.shared) => {
                let either = if **state == Kind::Bottom { stop } else { state };
                Self::Product(vec![Self::Leaf(Type::BOOL), child(either)?])
            }
            Kind::Transition(state, stop) if values => Self::Tagged(vec![
                (Case::Continue, child(state)?),
                (Case::Stop, child(stop)?),
            ]),
            _ => Self::Leaf(scalar_type(kind).ok_or("unsupported native aggregate leaf")?),
        })
    }

    pub(super) fn width(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Leaf(_) | Self::Rows { .. } | Self::Boxed(_) | Self::Error => 1,
            Self::Stream => 3,
            Self::Product(fields) => fields.iter().map(Self::width).sum(),
            Self::Tagged(cases) => 1 + cases.iter().map(|(_, s)| s.width()).sum::<usize>(),
        }
    }

    /// Which lanes are boxes.
    pub(super) fn boxes(&self) -> Vec<bool> {
        let mut boxes = Vec::with_capacity(self.width());
        self.lanes(&mut |_, lane| boxes.push(matches!(lane, Lane::Boxed(_))));
        boxes
    }

    pub(super) fn has_span(&self) -> bool {
        self.types().contains(&super::sequence::BUFFER)
    }

    pub(super) fn has_tagged_text(&self) -> bool {
        match self {
            Self::Tagged(_) => self.types().contains(&Type::TEXT),
            Self::Product(fields) => fields.iter().any(Self::has_tagged_text),
            _ => false,
        }
    }

    fn take_active(
        &self,
        offset: usize,
        tags: &mut BTreeMap<usize, usize>,
        params: &mut [Param],
    ) -> Result<(), &'static str> {
        match self {
            Self::Leaf(Type::TEXT) => params[offset] = Param::Take(Owner::Unique),
            Self::Product(fields) => {
                let mut offset = offset;
                for field in fields {
                    field.take_active(offset, tags, params)?;
                    offset += field.width();
                }
            }
            Self::Tagged(cases) if self.has_tagged_text() => {
                let tag = tags
                    .remove(&offset)
                    .ok_or("missing owned aggregate input tag")?;
                let (_, payload, range) = alternatives(cases)
                    .nth(tag)
                    .ok_or("invalid owned aggregate input tag")?;
                payload.take_active(offset + range.start, tags, params)?;
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn types(&self) -> Vec<Type> {
        let mut types = Vec::with_capacity(self.width());
        self.append_types(&mut types);
        types
    }

    fn padded(&self) -> Vec<(Type, Lane)> {
        let mut lanes = Vec::with_capacity(self.width());
        self.lanes(&mut |ty, lane| lanes.push((ty, lane)));
        lanes
    }

    fn append_types(&self, types: &mut Vec<Type>) {
        self.lanes(&mut |ty, _| types.push(ty));
    }

    /// The type and meaning of every lane in order.
    pub(super) fn lanes(&self, lane: &mut impl FnMut(Type, Lane)) {
        match self {
            Self::Empty => (),
            Self::Leaf(ty) => lane(*ty, Lane::Value),
            Self::Rows { table, item, .. } => {
                let (table, item) = (*table, *item);
                lane(Type::ROWS, Lane::Rows { table, item });
            }
            Self::Boxed(item) => lane(Type::ROWS, Lane::Boxed(*item)),
            Self::Error => lane(Type::I64, Lane::Error),
            Self::Stream => {
                lane(Type::TEXT, Lane::Stream);
                lane(Type::I64, Lane::Stream);
                lane(Type::I64, Lane::Stream);
            }
            Self::Product(fields) => fields.iter().for_each(|field| field.lanes(lane)),
            Self::Tagged(cases) => {
                lane(Type::I64, Lane::Tag);
                cases.iter().for_each(|(_, payload)| payload.lanes(lane));
            }
        }
    }

    pub(super) fn field(&self, index: usize) -> (&Self, Range<usize>) {
        let Self::Product(fields) = self else {
            unreachable!("typed aggregate field")
        };
        let start = fields[..index].iter().map(Self::width).sum::<usize>();
        let field = &fields[index];
        (field, start..start + field.width())
    }

    /// What a Transition holds in `Stop` or in `Continue`, in either form.
    pub(super) fn transition(&self, stop: bool) -> (&Self, Range<usize>) {
        if let Self::Product(_) = self {
            return self.field(1);
        }
        let case = if stop { Case::Stop } else { Case::Continue };
        let (_, payload, range) = self.alternative(&case);
        (payload, range)
    }

    /// The alternative of an error set for a member with a box: its number, the
    /// layout of the box and the lane of its owner.
    pub(super) fn member(&self, id: &Nominal) -> Option<(usize, usize, usize)> {
        let Self::Tagged(cases) = self else {
            return None;
        };
        alternatives(cases)
            .enumerate()
            .find_map(|(tag, (case, payload, range))| match (case, payload) {
                (Case::Member(member), Self::Boxed(item)) if member == id => {
                    Some((tag, *item, range.start))
                }
                _ => None,
            })
    }

    /// The box that holds the payload of a constructor of `id`, and its lane.
    pub(super) fn box_of(&self, id: &Nominal) -> Option<(usize, usize)> {
        match self {
            Self::Boxed(item) => Some((*item, 0)),
            _ => self.member(id).map(|(_, item, lane)| (item, lane)),
        }
    }

    pub(super) fn alternative(&self, key: &Case) -> (usize, &Self, Range<usize>) {
        let Self::Tagged(cases) = self else {
            unreachable!("typed tagged value")
        };
        alternatives(cases)
            .enumerate()
            .find_map(|(tag, (case, payload, range))| {
                (case == key).then_some((tag, payload, range))
            })
            .expect("typed alternative has a layout")
    }
}

fn alternatives(cases: &[(Case, Shape)]) -> impl Iterator<Item = (&Case, &Shape, Range<usize>)> {
    cases.iter().scan(1, |start, (key, payload)| {
        let end = *start + payload.width();
        let range = *start..end;
        *start = end;
        Some((key, payload, range))
    })
}

pub(super) struct Emit<'a, 'b> {
    pub(super) builder: &'a mut Builder<'b>,
    pub(super) block: BlockId,
    pub(super) metadata: &'a Metadata,
}

/// Whether a type has no values, so that a sequence of it is empty.
pub(super) fn uninhabited(kind: &Kind) -> bool {
    match kind {
        Kind::Bottom => true,
        Kind::Tuple(fields) => fields.iter().any(uninhabited),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| uninhabited(kind)),
        _ => false,
    }
}

/// Whether a type has only the empty collection, as `[]` and an empty map have
/// before anything decides the type of their items.
pub(super) fn vacant(kind: &Kind) -> bool {
    match kind {
        Kind::Seq(item) | Kind::Set(item) => uninhabited(item),
        Kind::Map(key, value) => uninhabited(key) || uninhabited(value),
        _ => false,
    }
}

/// The alternative of an error set that takes a box as it is.
fn member_with(item: usize, cases: &[(Case, Shape)]) -> Option<(usize, &Case)> {
    let of = |(case, shape): &(Case, Shape)| {
        matches!(case, Case::Member(_)) && *shape == Shape::Boxed(item)
    };
    let tag = cases.iter().position(of)?;
    Some((tag, &cases[tag].0))
}

/// Whether widening gives some case another number.
fn renumbers(source: &Shape, dest: &Shape) -> bool {
    match (source, dest) {
        // A box has no number of its own.
        (Shape::Boxed(_), Shape::Tagged(_)) => true,
        (Shape::Product(fields), Shape::Product(targets)) => {
            fields.iter().zip(targets).any(|(a, b)| renumbers(a, b))
        }
        (Shape::Tagged(from), Shape::Tagged(_)) => {
            from.iter().enumerate().any(|(old, (case, field))| {
                let (new, target, _) = dest.alternative(case);
                new != old || renumbers(field, target)
            })
        }
        _ => false,
    }
}

impl Emit<'_, '_> {
    pub(super) fn one(&mut self, op: Op) -> Result<ValueId, Error> {
        Ok(self.builder.emit(self.block, op, self.metadata.clone())?[0])
    }

    pub(super) fn tag_test(&mut self, tag: ValueId, case: usize) -> Result<ValueId, Error> {
        let expected = self.one(Op::Const(Constant::I64(case as i64)))?;
        self.one(Op::Compare(Compare::Eq, tag, expected))
    }

    /// Whether a tag selects a case, within an alternative that is `held`.
    fn selected(
        &mut self,
        tag: ValueId,
        case: usize,
        held: Option<ValueId>,
    ) -> Result<ValueId, Error> {
        let matched = self.tag_test(tag, case)?;
        let Some(held) = held else {
            return Ok(matched);
        };
        let no = self.one(Op::Const(Constant::Bool(false)))?;
        self.one(Op::Select(held, matched, no))
    }

    pub(super) fn tagged(
        &mut self,
        shape: &Shape,
        key: &Case,
        payload: Vec<ValueId>,
    ) -> Result<Vec<ValueId>, Error> {
        let (tag, _, range) = shape.alternative(key);
        let lanes = shape.padded();
        let mut values = vec![self.one(Op::Const(Constant::I64(tag as i64)))?];
        values.extend(self.padding(&lanes[1..range.start])?);
        values.extend(payload);
        values.extend(self.padding(&lanes[range.end..])?);
        Ok(values)
    }

    /// Lanes of an alternative that is not selected. The number of a case in
    /// it must stay zero, as `widen_within` explains, so it is no padding that
    /// `merges` may replace.
    fn padding(&mut self, lanes: &[(Type, Lane)]) -> Result<Vec<ValueId>, Error> {
        lanes
            .iter()
            .map(|&(ty, lane)| {
                self.one(match ty {
                    Type::TEXT => Op::EmptyText,
                    super::sequence::BUFFER => Op::EmptySpan,
                    Type::ROWS => Op::EmptyRows,
                    Type::BYTES => Op::EmptyBytes,
                    Type::Scalar(scalar) if lane == Lane::Value => Op::Padding(scalar),
                    Type::Scalar(scalar) => Op::Const(Constant::zero(scalar)),
                    Type::Buffer(_) => unreachable!("an owned lane cannot be padding"),
                })
            })
            .collect()
    }

    /// Widen a statically checked value (e.g. None or Err) to its join layout.
    /// Only scalar padding and tags are computed; no payload is dereferenced.
    pub(super) fn widen(
        &mut self,
        source: &Shape,
        dest: &Shape,
        values: &[ValueId],
    ) -> Result<Vec<ValueId>, Error> {
        self.widen_within(source, dest, values, None)
    }

    /// `held` says whether the enclosing alternative is the one its tag
    /// selects. The lanes of any other are inert, and must stay so: a tag
    /// there is zero, which is not the number of a case.
    fn widen_within(
        &mut self,
        source: &Shape,
        dest: &Shape,
        values: &[ValueId],
        held: Option<ValueId>,
    ) -> Result<Vec<ValueId>, Error> {
        if source == dest {
            return Ok(values.to_vec());
        }
        match (source, dest) {
            (Shape::Empty, _) => self.padding(&dest.padded()),
            (Shape::Product(fields), Shape::Product(targets)) => {
                let mut result = Vec::with_capacity(dest.width());
                for (index, target) in targets.iter().enumerate() {
                    let (_, range) = source.field(index);
                    result.extend(self.widen_within(
                        &fields[index],
                        target,
                        &values[range],
                        held,
                    )?);
                }
                Ok(result)
            }
            (Shape::Tagged(from), Shape::Tagged(to)) => {
                let mut tag = values[0];
                for (old, (case, _)) in from.iter().enumerate() {
                    let (new, _, _) = dest.alternative(case);
                    if new != old {
                        let matched = self.selected(values[0], old, held)?;
                        let new = self.one(Op::Const(Constant::I64(new as i64)))?;
                        tag = self.one(Op::Select(matched, new, tag))?;
                    }
                }
                let mut result = vec![tag];
                for (case, target) in to {
                    let found = alternatives(from)
                        .enumerate()
                        .find(|(_, (key, _, _))| key == &case);
                    if let Some((old, (_, field, range))) = found {
                        let held = if renumbers(field, target) {
                            Some(self.selected(values[0], old, held)?)
                        } else {
                            None
                        };
                        result.extend(self.widen_within(field, target, &values[range], held)?);
                    } else {
                        result.extend(self.padding(&target.padded())?);
                    }
                }
                Ok(result)
            }
            (Shape::Boxed(item), Shape::Tagged(cases))
                if let Some((new, case)) = member_with(*item, cases) =>
            {
                let mut result = self.tagged(dest, case, values.to_vec())?;
                if let Some(held) = held.filter(|_| new != 0) {
                    let zero = self.one(Op::Const(Constant::I64(0)))?;
                    result[0] = self.one(Op::Select(held, result[0], zero))?;
                }
                Ok(result)
            }
            // No element has to change, and every empty collection has one form.
            (
                Shape::Rows { empty: true, .. },
                Shape::Rows { .. } | Shape::Leaf(super::sequence::BUFFER),
            ) => self.padding(&dest.padded()),
            // The kinds agree, but the rows under them do not.
            _ => Err(Location::block(self.block).error(Problem::Unsupported(CONVERT))),
        }
    }
}
