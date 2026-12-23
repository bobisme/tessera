//! Row layouts of the collections stored as `buffer<rows>`. Each element kind
//! has one layout, named by number, whatever collection holds it: a row is the
//! element's lanes in SSA order. Two kinds share a layout only if every lane
//! agrees, so a value never changes its collection type without the storage
//! under it being the same.
use super::{
    super::{LinkedTypes, Plan},
    Kind, Type,
    aggregate::{Lane, Leaves, Shape},
    matrices,
    readers::Readers,
    rows,
    sequence::{self, Cell},
    tables,
};
use crate::native_ssa::launcher::flat::descriptor;
use std::cell::RefCell;

/// Why a value cannot take a collection type that its rows do not have.
pub(super) const CONVERT: &str =
    "a collection would need every element converted to a wider element type";

pub(super) struct Item {
    /// The schema number of one or two Int, Rune or String fields. Others use
    /// an entry of the module's descriptor.
    pub(super) small: Option<i64>,
    pub(super) shape: Shape,
}

/// What the rows are for. A refusal names it, so a layout found for one never
/// answers for the other.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    /// The elements of a collection, which programs compare.
    Collection,
    /// One row that carries values between tasks.
    Crossing,
}

enum Slot {
    /// Its element kind contains itself, as in `Array(Seq Json)`.
    Open,
    Known(Item),
    Refused(&'static str),
}

pub(super) struct Layouts<'a> {
    types: &'a LinkedTypes,
    leaves: Leaves,
    items: RefCell<Vec<(Use, Kind, Slot)>>,
    /// The readers of each slot, which decide how a nested value is stored.
    pub(super) readers: Readers,
}

impl<'a> Layouts<'a> {
    pub(super) fn new(plan: &Plan, types: &'a LinkedTypes, leaves: Leaves) -> Self {
        Self {
            types,
            leaves,
            items: RefCell::default(),
            readers: Readers::new(plan),
        }
    }

    /// Whether any admitted value may be an element.
    pub(super) fn values(&self) -> bool {
        matches!(self.leaves, Leaves::Spans { values: true, .. })
    }

    pub(super) fn shape(&self, kind: &Kind) -> Result<Shape, &'static str> {
        Shape::of_profile(kind, self.types, self.leaves, Some(self))
    }

    /// How a collection stores one item, if this profile admits it.
    pub(super) fn cell(&self, kind: &Kind) -> Option<Cell> {
        if sequence::is_flat(kind) {
            Some(Cell::Int)
        } else if sequence::is_mask(kind) {
            Some(Cell::Bool)
        } else if tables::is_pairs(kind) {
            Some(Cell::Pair)
        } else {
            self.rows(kind).ok().map(Cell::Row)
        }
    }

    /// Whether one item of a `collection` can be written from this kind.
    pub(super) fn fills(&self, collection: &Kind, kind: &Kind) -> bool {
        match (self.cell(collection), collection) {
            (Some(Cell::Row(_)), Kind::Seq(item) | Kind::Dense(item, _)) => rows::row(collection)
                .map_or_else(
                    || super::extents::proves(item, kind),
                    |row| row.accepts(kind),
                ),
            (Some(cell), _) => cell.accepts(kind),
            (None, _) => false,
        }
    }

    /// The layout of the rows of a table or sequence. Outside the general
    /// value profile only small rows have one.
    pub(super) fn rows(&self, kind: &Kind) -> Result<usize, &'static str> {
        // The cells of a matrix have rows, but not the matrix.
        if matrices::is_matrix(kind) {
            return Err(super::COLLECTIONS);
        }
        // An array has the rows of a sequence.
        let small = match kind {
            Kind::Dense(item, _) => rows::row(&Kind::Seq(item.clone())),
            kind => rows::row(kind),
        };
        let small = small.map(rows::Row::schema);
        if small.is_none() && !self.values() {
            return Err(super::COLLECTIONS);
        }
        let element = match kind {
            Kind::Seq(item) => canonical(item),
            Kind::Dense(item, shape) if shape.len() == 1 => canonical(item),
            Kind::Set(key) => canonical(table_key(key)?),
            Kind::Map(key, value) => {
                table_key(key)?;
                Kind::Tuple([canonical(key), canonical(value)].into())
            }
            _ => return Err(super::COLLECTIONS),
        };
        self.layout(Use::Collection, element, small)
    }

    /// The layout of the row that carries these values, side by side, from one
    /// task to another.
    pub(super) fn crossing(&self, kinds: &[Kind]) -> Result<usize, &'static str> {
        let row = Kind::Tuple(kinds.into());
        let small = rows::row(&Kind::seq(row.clone())).map(rows::Row::schema);
        if small.is_none() && !self.values() {
            return Err(super::COLLECTIONS);
        }
        self.layout(Use::Crossing, canonical(&row), small)
    }

    fn layout(&self, of: Use, element: Kind, small: Option<i64>) -> Result<usize, &'static str> {
        let known = self
            .items
            .borrow()
            .iter()
            .position(|(known, kind, _)| *known == of && *kind == element);
        if let Some(id) = known {
            return match &self.items.borrow()[id].2 {
                Slot::Refused(why) => Err(why),
                _ => Ok(id),
            };
        }
        let id = self.items.borrow().len();
        let open = (of, element.clone(), Slot::Open);
        self.items.borrow_mut().push(open);
        let shape = self.shape(&element).and_then(|shape| storable(of, shape));
        let slot = match &shape {
            Ok(shape) => Slot::Known(Item {
                small,
                shape: shape.clone(),
            }),
            Err(why) => Slot::Refused(why),
        };
        self.items.borrow_mut()[id].2 = slot;
        shape.map(|_| id)
    }

    /// The lanes of one row.
    pub(super) fn row_shape(&self, id: usize) -> Option<Shape> {
        match &self.items.borrow()[id].2 {
            Slot::Known(item) => Some(item.shape.clone()),
            Slot::Open | Slot::Refused(_) => None,
        }
    }

    /// Whether the rows have a small schema.
    pub(super) fn small(&self, id: usize) -> bool {
        matches!(&self.items.borrow()[id].2, Slot::Known(item) if item.small.is_some())
    }

    /// Every layout with its schema. `None` beyond the descriptor's limits.
    pub(super) fn finish(self) -> Option<Table> {
        let items: Vec<_> = self
            .items
            .into_inner()
            .into_iter()
            .map(|(_, _, slot)| match slot {
                Slot::Known(item) => Some(item),
                Slot::Open | Slot::Refused(_) => None,
            })
            .collect();
        // Small rows need no entry.
        let mut entries = vec![None; items.len()];
        let mut described = Vec::new();
        for (id, item) in items.iter().enumerate() {
            if item.as_ref().is_some_and(|item| item.small.is_none()) {
                entries[id] = Some(described.len());
                described.push(id);
            }
        }
        let lanes: Vec<Vec<_>> = described
            .iter()
            .map(|&id| {
                let mut lanes = Vec::new();
                let shape = &items[id].as_ref().expect("described layout").shape;
                shape.lanes(&mut |ty, kind| lanes.push(lane(ty, kind, &items, &entries)));
                lanes.into_iter().collect::<Option<_>>()
            })
            .collect::<Option<_>>()?;
        let (text, offsets) = descriptor::encode(&lanes)?;
        Some(Table {
            schemas: items
                .iter()
                .zip(&entries)
                .map(|(item, entry)| match (item, entry) {
                    (Some(Item { small: Some(n), .. }), _) => Schema::Small(*n),
                    (_, Some(entry)) => Schema::Entry(offsets[*entry] as i64),
                    _ => Schema::Small(0),
                })
                .collect(),
            items,
            descriptor: text,
        })
    }
}

/// Rows hold and compare plain storage. Bytes have no lane there and a handle
/// is used once. The word of an I/O error names a failure that the invocation
/// keeps to its end, so any row can hold it and any task can read it.
fn storable(of: Use, shape: Shape) -> Result<Shape, &'static str> {
    let mut plain = true;
    shape.lanes(&mut |ty, lane| {
        plain &= ty != Type::BYTES && lane != Lane::Handle;
    });
    match of {
        _ if plain => Ok(shape),
        Use::Collection => Err("native collections cannot hold Bytes or streams"),
        Use::Crossing => Err("Bytes and streams cannot pass between native tasks"),
    }
}

fn lane(
    ty: Type,
    lane: Lane,
    items: &[Option<Item>],
    entries: &[Option<usize>],
) -> Option<descriptor::Lane> {
    use descriptor::Lane as Stored;
    Some(match (ty, lane) {
        (_, Lane::Rows { table, item: id }) => {
            let child = match (items[id].as_ref()?.small, entries[id]) {
                (Some(small), _) => descriptor::Child::Small(small as usize),
                (None, entry) => descriptor::Child::Entry(entry?),
            };
            Stored::Rows(table, child)
        }
        (_, Lane::Error) => Stored::Error,
        (Type::TEXT, _) => Stored::Text,
        (Type::F32, _) => Stored::F32,
        (Type::F64, _) => Stored::F64,
        (sequence::BUFFER, _) => Stored::Span,
        _ => Stored::Word,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Schema {
    Small(i64),
    /// The offset of an entry in the descriptor.
    Entry(i64),
}

/// The finished layouts of one module.
pub(super) struct Table {
    items: Vec<Option<Item>>,
    schemas: Vec<Schema>,
    pub(super) descriptor: String,
}

impl Table {
    pub(super) fn shape(&self, id: usize) -> &Shape {
        &self.items[id].as_ref().expect("admitted layout").shape
    }

    pub(super) fn small(&self, id: usize) -> bool {
        matches!(self.schemas[id], Schema::Small(_))
    }

    pub(super) fn schema(&self, id: usize) -> Schema {
        self.schemas[id]
    }
}

fn table_key(kind: &Kind) -> Result<&Kind, &'static str> {
    if matches!(kind, Kind::Rune | Kind::String) || *kind == Kind::INT {
        Ok(kind)
    } else {
        Err("native tables need Int, Rune or String keys")
    }
}

/// Forget what does not change the storage of an element: the bounds of an
/// Int lane and the extents of an array.
fn canonical(kind: &Kind) -> Kind {
    match kind {
        Kind::Int(_) => Kind::INT,
        Kind::Dense(item, shape) if shape.len() == 1 => Kind::seq(canonical(item)),
        Kind::Dense(item, shape) => {
            Kind::Dense(canonical(item).into(), shape.iter().map(|_| None).collect())
        }
        Kind::Tuple(items) => Kind::Tuple(items.iter().map(canonical).collect()),
        Kind::Record(fields) => Kind::Record(
            fields
                .iter()
                .map(|(name, kind)| (name.clone(), canonical(kind)))
                .collect(),
        ),
        Kind::Option(item) => Kind::Option(canonical(item).into()),
        Kind::Result(ok, error) => Kind::Result(canonical(ok).into(), canonical(error).into()),
        kind => kind.clone(),
    }
}
