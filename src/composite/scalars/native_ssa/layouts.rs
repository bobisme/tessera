//! Row layouts of the collections stored as `buffer<rows>`. Each element kind
//! has one layout, named by number, whatever collection holds it: a row is the
//! element's lanes in SSA order. Two kinds share a layout only if every lane
//! agrees, so a value never changes its collection type without the storage
//! under it being the same.
use super::{
    super::{LinkedTypes, Plan},
    Kind, Type,
    aggregate::{Lane, Leaves, Shape, vacant},
    matrices,
    readers::Readers,
    rows,
    sequence::{self, Cell},
    tables,
};
use crate::native_ssa::launcher::flat::descriptor;
use std::{cell::RefCell, collections::BTreeSet};

/// Why a value cannot take a collection type that its rows do not have.
pub(super) const CONVERT: &str =
    "a collection would need every element converted to a wider element type";

/// The box of a recursive error would have to be opened where `?` passes it on.
pub(super) const ERROR_SET: &str =
    "a recursive error cannot be passed into an error set yet (bn-23smp)";

/// How many collections and boxes inside each other the runtime compares and
/// hashes without memory that can be refused (`NESTING` in `rows_v1.rs`).
const NESTING: usize = 16;

/// How many types below a variant are searched for that variant itself, and how
/// many parts each may have.
const TYPES: usize = 512;
const NODES: usize = 512;

/// Whether a kind has at most this many parts.
fn small(kind: &Kind, left: &mut usize) -> bool {
    if *left == 0 {
        return false;
    }
    *left -= 1;
    match kind {
        Kind::Seq(item)
        | Kind::Set(item)
        | Kind::Option(item)
        | Kind::Dense(item, _)
        | Kind::Branded(_, _, item)
        | Kind::Secret(item)
        | Kind::Task(item)
        | Kind::Sender(item)
        | Kind::Receiver(item) => small(item, left),
        Kind::Map(a, b) | Kind::Result(a, b) | Kind::Stream(a, b) | Kind::Transition(a, b) => {
            small(a, left) && small(b, left)
        }
        Kind::Tuple(items) | Kind::Applied(_, items) => items.iter().all(|k| small(k, left)),
        Kind::Record(fields) => fields.iter().all(|(_, k)| small(k, left)),
        _ => true,
    }
}

/// The variants whose values each have a block of their own.
pub(super) struct Boxes<'a> {
    types: &'a LinkedTypes,
    known: RefCell<Vec<(Kind, bool)>>,
}

impl<'a> Boxes<'a> {
    pub(super) fn new(types: &'a LinkedTypes) -> Self {
        Self {
            types,
            known: RefCell::default(),
        }
    }

    /// Whether a value of this variant contains another one without a
    /// collection between. Each such value has a block of its own.
    pub(super) fn is_boxed(&self, variant: &Kind) -> bool {
        let known = |(kind, boxed): &(Kind, bool)| (kind == variant).then_some(*boxed);
        let known = self.known.borrow().iter().find_map(known);
        known.unwrap_or_else(|| {
            let mut seen = Vec::new();
            let boxed = self.reaches(variant, variant, &mut seen);
            self.known.borrow_mut().push((variant.clone(), boxed));
            boxed
        })
    }

    /// Whether a payload of `from` holds `target`, at any depth.
    fn reaches(&self, from: &Kind, target: &Kind, seen: &mut Vec<Kind>) -> bool {
        let (Kind::Nominal(id) | Kind::Applied(id, _)) = from else {
            return false;
        };
        let mut work: Vec<Kind> = Vec::new();
        for ctor in self.types.cases.get(id).into_iter().flatten() {
            // The layout refuses a payload without a kind.
            let fields = ctor.payload_kinds(from, &self.types.names);
            work.extend(fields.iter().flat_map(|fields| fields.iter().cloned()));
        }
        while let Some(kind) = work.pop() {
            match &kind {
                Kind::Tuple(items) => work.extend(items.iter().cloned()),
                Kind::Record(fields) => work.extend(fields.iter().map(|(_, kind)| kind.clone())),
                Kind::Option(item) => work.push((**item).clone()),
                Kind::Result(ok, error) => work.extend([(**ok).clone(), (**error).clone()]),
                Kind::ErrorSet(ids) => work.extend(ids.iter().map(|id| Kind::Nominal(id.clone()))),
                Kind::Nominal(_) | Kind::Applied(..) => {
                    if kind == *target {
                        return true;
                    }
                    // The instances of a type that grows as it recurses never
                    // end. Its layout is refused as too complex.
                    if seen.len() < TYPES && small(&kind, &mut { NODES }) && !seen.contains(&kind) {
                        seen.push(kind.clone());
                        if self.reaches(&kind, target, seen) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }
}

pub(super) struct Item {
    /// The schema number of one or two Int, Rune or String fields. Others use
    /// an entry of the module's descriptor.
    pub(super) small: Option<i64>,
    pub(super) shape: Shape,
    /// How many of its lanes, from the first, are the key of a table. One for
    /// a sequence, which has the rows of a table with a key of one lane.
    /// None for the only row of a box.
    key: usize,
}

impl Item {
    /// What a descriptor says about these rows, and the names of the helpers
    /// that take their key. `child` finds the rows of nested collections.
    fn row(&self, child: impl Fn(usize) -> Option<descriptor::Child>) -> Option<descriptor::Row> {
        let mut lanes = Vec::new();
        self.shape
            .lanes(&mut |ty, kind| lanes.push(lane(ty, kind, &child)));
        Some(descriptor::Row {
            lanes: lanes.into_iter().collect::<Option<_>>()?,
            key: self.key,
        })
    }

    /// The lanes of the key, spelled.
    fn spelled(&self) -> Option<String> {
        descriptor::spell(&self.row(|_| Some(descriptor::Child::Small(0)))?)
    }
}

enum Slot {
    /// Its element kind contains itself, as in `Array(Seq Json)` or `Node(Tree)`.
    Open,
    Known(Item),
    Refused(&'static str),
}

pub(super) struct Layouts<'a> {
    types: &'a LinkedTypes,
    leaves: Leaves,
    /// By element and the lanes of its key. The row of a box has no key.
    items: RefCell<Vec<((Kind, usize), Slot)>>,
    pub(super) boxes: Boxes<'a>,
    /// The readers of each slot, which decide how a nested value is stored.
    pub(super) readers: Readers,
    /// Whether both cases of a Transition have the same lanes.
    pub(super) shared: bool,
}

/// Whether the plan makes Transitions only for its loops, and `Continue` and
/// `Stop` always hold the same type. Then one payload serves both, which keeps
/// loops with a large state small. The launcher never sees that form.
fn shares_transitions(plan: &Plan) -> bool {
    use crate::composite::scalars::{ScalarOp, Step, flow};
    let transition = |slot: usize| matches!(plan.slots[slot], Kind::Transition(..));
    let kept = plan.slots.iter().all(|kind| match kind {
        Kind::Transition(state, stop) => {
            let one = **state == Kind::Bottom || **stop == Kind::Bottom || state == stop;
            let nested = holds_transition(state) || holds_transition(stop);
            one && !nested && !super::extents::fixes(kind)
        }
        kind => !holds_transition(kind),
    });
    // A step with blocks passes one on, and the type of what it stores shows
    // that. Any other step could hide one inside of a constructor.
    let read = |step: &Step| {
        step.op.nested().is_empty()
            && !matches!(step.op, ScalarOp::Ascribe(..))
            && flow::operands(step).any(transition)
    };
    kept && !plan.output_kinds.iter().any(holds_transition) && !plan.steps.iter().any(read)
}

fn holds_transition(kind: &Kind) -> bool {
    match kind {
        Kind::Transition(..) => true,
        Kind::Seq(item)
        | Kind::Set(item)
        | Kind::Option(item)
        | Kind::Dense(item, _)
        | Kind::Branded(_, _, item)
        | Kind::Secret(item)
        | Kind::Task(item)
        | Kind::Sender(item)
        | Kind::Receiver(item) => holds_transition(item),
        Kind::Map(a, b) | Kind::Result(a, b) | Kind::Stream(a, b) => {
            holds_transition(a) || holds_transition(b)
        }
        Kind::Tuple(items) | Kind::Applied(_, items) => items.iter().any(holds_transition),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| holds_transition(kind)),
        _ => false,
    }
}

impl<'a> Layouts<'a> {
    pub(super) fn new(plan: &Plan, types: &'a LinkedTypes, leaves: Leaves) -> Self {
        Self {
            types,
            leaves,
            items: RefCell::default(),
            boxes: Boxes::new(types),
            readers: Readers::new(plan),
            shared: shares_transitions(plan),
        }
    }

    /// Whether any admitted value may be an element.
    pub(super) fn values(&self) -> bool {
        matches!(self.leaves, Leaves::Spans { values: true, .. })
    }

    /// Whether the program can hold an I/O error.
    pub(super) fn host(&self) -> bool {
        matches!(self.leaves, Leaves::Spans { host: true, .. })
    }

    pub(super) fn types(&self) -> &'a LinkedTypes {
        self.types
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
        let (element, key) = match kind {
            Kind::Seq(item) => (canonical(item), 1),
            Kind::Dense(item, shape) if shape.len() == 1 => (canonical(item), 1),
            Kind::Set(_) if vacant(kind) => (Kind::INT, 1),
            Kind::Map(..) if vacant(kind) => (Kind::Tuple([Kind::INT, Kind::INT].into()), 1),
            Kind::Set(key) => (canonical(key), self.key_lanes(key)?),
            Kind::Map(key, value) => {
                let lanes = self.key_lanes(key)?;
                (
                    Kind::Tuple([canonical(key), canonical(value)].into()),
                    lanes,
                )
            }
            _ => return Err(super::COLLECTIONS),
        };
        self.layout((element, key), small)
    }

    /// How many lanes a table key of this kind has.
    pub(super) fn key_lanes(&self, kind: &Kind) -> Result<usize, &'static str> {
        const KEYS: &str = "native tables cannot look up keys of this type";
        if matches!(kind, Kind::Rune | Kind::String) || kind.unbounded() {
            return Ok(1);
        }
        if !self.values() {
            return Err(super::COLLECTIONS);
        }
        let item = Item {
            small: None,
            shape: self.shape(&canonical(kind))?,
            key: 0,
        };
        let item = Item {
            key: item.shape.width(),
            ..item
        };
        item.spelled().map(|_| item.key).ok_or(KEYS)
    }

    /// [`Self::composite`] for a key of this kind.
    pub(super) fn composite_key(&self, kind: &Kind) -> Result<Option<String>, &'static str> {
        let id = match kind {
            // These have tables outside the general value profile too.
            kind if matches!(kind, Kind::Rune | Kind::String) || kind.unbounded() => {
                return Ok(None);
            }
            kind => self.rows(&Kind::Set(kind.clone().into()))?,
        };
        Ok(self.composite(id))
    }

    /// The lanes of a table's key as the names of helpers spell them, unless it
    /// is one word or String.
    pub(super) fn composite(&self, id: usize) -> Option<String> {
        let Slot::Known(item) = &self.items.borrow()[id].1 else {
            return None;
        };
        composite(item)
    }

    /// The layout of the row of a box.
    pub(super) fn boxed(&self, variant: &Kind) -> Result<usize, &'static str> {
        self.layout((variant.clone(), 0), None)
    }

    /// Whether values of this shape can nest more than [`NESTING`] collections
    /// and boxes. Those of a recursive type can. To compare them or look them up
    /// can then be refused.
    pub(super) fn deep(&self, shape: &Shape) -> bool {
        let below = |shape: &Shape| {
            let mut rows = BTreeSet::new();
            shape.lanes(&mut |_, lane| match lane {
                Lane::Rows { item, .. } | Lane::Boxed(item) => {
                    rows.insert(item);
                }
                _ => {}
            });
            rows
        };
        let mut level = below(shape);
        for _ in 0..NESTING {
            level = level
                .iter()
                .filter_map(|&item| self.row_shape(item))
                .flat_map(|shape| below(&shape))
                .collect();
        }
        !level.is_empty()
    }

    /// The layout of the row that carries these values, side by side, from one
    /// task to another.
    pub(super) fn crossing(&self, kinds: &[Kind]) -> Result<usize, &'static str> {
        let row = Kind::Tuple(kinds.into());
        let small = rows::row(&Kind::seq(row.clone())).map(rows::Row::schema);
        if small.is_none() && !self.values() {
            return Err(super::COLLECTIONS);
        }
        self.layout((canonical(&row), 1), small)
    }

    fn layout(&self, element: (Kind, usize), small: Option<i64>) -> Result<usize, &'static str> {
        let known = self
            .items
            .borrow()
            .iter()
            .position(|(known, _)| *known == element);
        if let Some(id) = known {
            return match &self.items.borrow()[id].1 {
                Slot::Refused(why) => Err(why),
                _ => Ok(id),
            };
        }
        let id = self.items.borrow().len();
        let open = (element.clone(), Slot::Open);
        self.items.borrow_mut().push(open);
        let (kind, key) = element;
        let shape = match key {
            0 => Shape::of_box(&kind, self.types, self.leaves, self),
            _ => self.shape(&kind),
        };
        let slot = match &shape {
            Ok(shape) => Slot::Known(Item {
                small,
                shape: shape.clone(),
                key,
            }),
            Err(why) => Slot::Refused(why),
        };
        self.items.borrow_mut()[id].1 = slot;
        shape.map(|_| id)
    }

    /// The lanes of one row.
    pub(super) fn row_shape(&self, id: usize) -> Option<Shape> {
        match &self.items.borrow()[id].1 {
            Slot::Known(item) => Some(item.shape.clone()),
            Slot::Open | Slot::Refused(_) => None,
        }
    }

    /// Whether the rows have a small schema.
    pub(super) fn small(&self, id: usize) -> bool {
        matches!(&self.items.borrow()[id].1, Slot::Known(item) if item.small.is_some())
    }

    /// Every layout with its schema. `None` beyond the descriptor's limits.
    pub(super) fn finish(self) -> Option<Table> {
        let items: Vec<_> = self
            .items
            .into_inner()
            .into_iter()
            .map(|(_, slot)| match slot {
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
        let child = |id: usize| match (items[id].as_ref()?.small, entries[id]) {
            (Some(small), _) => Some(descriptor::Child::Small(small as usize)),
            (None, entry) => entry.map(descriptor::Child::Entry),
        };
        let mut rows: Vec<_> = described
            .iter()
            .map(|&id| items[id].as_ref().expect("described layout").row(child))
            .collect::<Option<_>>()?;
        descriptor::recursive(&mut rows);
        let (text, offsets) = descriptor::encode(&mut rows)?;
        let shared = |lane: &descriptor::Lane| {
            matches!(
                lane,
                descriptor::Lane::Boxed(_) | descriptor::Lane::Shared(..)
            )
        };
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
            shared: rows.iter().flat_map(|row| &row.lanes).any(shared),
            items,
            descriptor: text,
        })
    }
}

fn lane(
    ty: Type,
    lane: Lane,
    child: impl Fn(usize) -> Option<descriptor::Child>,
) -> Option<descriptor::Lane> {
    use descriptor::Lane as Stored;
    Some(match (ty, lane) {
        (_, Lane::Rows { table, item }) => Stored::Rows(table, child(item)?),
        (_, Lane::Boxed(item)) => Stored::Boxed(child(item)?),
        (_, Lane::Error) => Stored::Error,
        (Type::TEXT, _) => Stored::Text,
        (Type::BYTES, _) => Stored::Bytes,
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
    /// Whether some rows have shared lanes.
    pub(super) shared: bool,
}

impl Table {
    pub(super) fn shape(&self, id: usize) -> &Shape {
        &self.items[id].as_ref().expect("admitted layout").shape
    }

    pub(super) fn small(&self, id: usize) -> bool {
        matches!(self.schemas[id], Schema::Small(_))
    }

    /// How many lanes of a row are the key of its table.
    pub(super) fn key(&self, id: usize) -> usize {
        self.items[id].as_ref().expect("admitted layout").key
    }

    /// Whether the key is anything but one word or String.
    pub(super) fn is_composite(&self, id: usize) -> bool {
        composite(self.items[id].as_ref().expect("admitted layout")).is_some()
    }

    pub(super) fn schema(&self, id: usize) -> Schema {
        self.schemas[id]
    }
}

fn composite(item: &Item) -> Option<String> {
    let key = item.spelled()?;
    (!matches!(&*key, "w" | "t")).then_some(key)
}

/// Forget what does not change the storage of an element: the bounds of an
/// Int lane and the extents of an array.
fn canonical(kind: &Kind) -> Kind {
    match kind {
        Kind::Int(_) | Kind::I64 | Kind::U8 => Kind::INT,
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
        // A `Seq` of numbers with bounds has rows and an array of them words, so
        // the items of a list of numbers stay as they are.
        Kind::Seq(item)
            if matches!(
                **item,
                Kind::Seq(_)
                    | Kind::Dense(..)
                    | Kind::Tuple(_)
                    | Kind::Record(_)
                    | Kind::Option(_)
                    | Kind::Result(..)
            ) =>
        {
            Kind::seq(canonical(item))
        }
        Kind::Option(item) => Kind::Option(canonical(item).into()),
        Kind::Result(ok, error) => Kind::Result(canonical(ok).into(), canonical(error).into()),
        kind => kind.plain(),
    }
}
