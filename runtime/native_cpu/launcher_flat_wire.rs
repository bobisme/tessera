//! Versioned metadata for the standalone flat collection entry.
#![allow(dead_code)]

use super::wire::{self, Cursor};
use std::borrow::Cow;

pub use super::wire::FLAT_MAGIC as MAGIC;
pub const FEATURE: &str = "flat-collections";
/// Structured layouts and two-lane diagnostics, which launchers that
/// advertise only [`FEATURE`] cannot decode.
pub const STRUCTURED_FEATURE: &str = "flat-structured";
/// Rune, every table, and sequences with Rune or String fields. Launchers
/// without this feature reject their tags, and String fields of a structured
/// result.
pub const TEXT_FEATURE: &str = "flat-text";
/// Variants, Result, nested products and refined Int at either side of the
/// entry, the shape diagnostic, and the text helpers that build such values.
pub const VALUES_FEATURE: &str = "flat-values";
/// Collections with elements of any published layout, recursive variants, and
/// helpers that update an owner in place.
pub const NESTED_FEATURE: &str = "flat-nested";
/// Bytes on either side of an entry without effects, Bytes arguments,
/// Utf8Error, and the helpers between String and Bytes.
pub const BYTES_FEATURE: &str = "flat-bytes";
/// The helper that appends to an owner of bytes in place.
pub const BUILDER_FEATURE: &str = "bytes-extend";
/// The helper that joins strings, and those that read and quote JSON tokens.
pub const TOKENS_FEATURE: &str = "text-tokens";
/// The helper that replaces malformed UTF-8.
pub const LOSSY_FEATURE: &str = "utf8-lossy";
/// The helper that searches bytes.
pub const FIND_FEATURE: &str = "bytes-find";
/// The helper that computes a SHA-256 digest.
pub const SHA256_FEATURE: &str = "sha256";
/// The functions behind `std.math` that return an F64.
pub const F64_MATH_FEATURE: &str = "f64-functions";
pub const UNICODE_FEATURE: &str = "unicode-text";
/// The helper behind `std.regex`, and [`Detail::Text`].
pub const REGEX_FEATURE: &str = "regular-expressions";
/// The stack for functions that call themselves.
pub const RECURSION_FEATURE: &str = "recursion";
/// The helper that formats a timestamp.
pub const TIMESTAMP_TEXT_FEATURE: &str = "timestamp-text";
/// [`REPEATED`] sites.
pub const REPEATED_FEATURE: &str = "repeated-sites";
/// Random keys on either side of an entry, and the helpers that derive keys
/// and draw from them.
pub const RANDOM_FEATURE: &str = "random-keys";
/// The helpers that make, split, save and restore keys, and draw an F64.
pub const RANDOM_OPERATIONS_FEATURE: &str = "random-operations";
/// The helpers that move a nested collection out of its block and back.
pub const MOVES_FEATURE: &str = "flat-moves";
/// The helper that appends to an owner of text in place.
pub const TEXT_EXTEND_FEATURE: &str = "text-extend";
/// The helper that keeps the text of an error for the report of a failure.
pub const TEXT_KEEP_FEATURE: &str = "text-keep";
/// The helper that adds rows to an owner in place, and a helper that sets a
/// text by the place of its lane.
pub const ROWS_GROW_FEATURE: &str = "rows-grow";
/// Text made of a sequence of runes.
pub const FROM_RUNES_FEATURE: &str = "from-runes";
/// The helper that joins the Bytes of a sequence.
pub const JOIN_BYTES_FEATURE: &str = "bytes-join";
/// The helpers between Bytes and a sequence with one row for each byte.
pub const PACK_FEATURE: &str = "bytes-pack";
/// The text of any value inside the program.
pub const SHOW_FEATURE: &str = "value-text";
/// `serializeSorted` of tables with composite keys or nested values.
pub const SORTED_FEATURE: &str = "sorted-values";
/// Recursive values, each in a block of its own that may have several owners.
pub const BOXED_FEATURE: &str = "rows-boxed";
/// Error sets with a member that contains itself: a [`Case`] without a name.
pub const MEMBER_FEATURE: &str = "boxed-members";
/// Equality of values of any depth, and keys that hold boxes.
pub const DEEP_FEATURE: &str = "rows-deep";
/// The codecs of `std.schema`.
pub const SCHEMA_FEATURE: &str = "schema-codecs";
/// Tables whose key is not one word or String, the helpers for them, and sets
/// of any key on either side of an entry.
pub const COMPOSITE_KEY_FEATURE: &str = "composite-keys";
/// Timestamp on either side of an entry.
pub const TIMESTAMP_FEATURE: &str = "timestamp-values";
/// Duration on either side of an entry, and Instant in results.
pub const DURATION_FEATURE: &str = "duration-values";
/// Named extents of arguments, which the launcher compares and reports.
pub const EXTENT_FEATURE: &str = "named-extents";
/// Rank-one arrays in arguments whose elements are not Int.
pub const ARRAY_FEATURE: &str = "flat-dense";
/// Bytes in the rows of a collection, and `takeUpTo`, which makes them.
pub const BYTE_ROWS_FEATURE: &str = "bytes-rows";
/// Arrays of rank two to eight on either side of an entry, and
/// [`Detail::Holes`], whose record is longer than that of an earlier launcher.
pub const SHAPE_FEATURE: &str = "flat-shapes";
/// [`Detail::Elements`].
pub const ELEMENTS_FEATURE: &str = "element-counts";
/// Array helpers over floats, and their fast matrix products.
pub const CELLS_FEATURE: &str = "array-cells";
/// The most integers that a failure can report.
pub const FAILURE_LANES: usize = 16;
/// What an entry may write when it fails: the site, the number of lanes and
/// the lanes. The caller of any entry with [`Detail::Holes`] reserves this.
pub const FAILURE_WORDS: usize = 2 + FAILURE_LANES;
/// The place of a lane in the message of a [`Detail::Holes`] site.
pub const HOLE: char = '\u{1}';
/// Result tag of a value described by a trailing layout.
pub const STRUCTURED: u8 = 11;
pub const MAX_FIELDS: usize = 64;
const OPTION: u8 = 12;
const TUPLE: u8 = 13;
const RUNE: u8 = 14;
/// Results of an entry with effects.
const BYTES: u8 = 15;
const IO_ERROR: u8 = 16;
const UTF8_ERROR: u8 = 18;
const TIMESTAMP: u8 = 19;
/// Introduces a general layout, or marks an argument that has one.
const VALUES: u8 = 21;
const UNIT: u8 = 22;
const RANGE: u8 = 23;
const VECTOR: u8 = 24;
const FIELDS: u8 = 25;
const RESULT: u8 = 26;
const VARIANT: u8 = 27;
const TYPED: u8 = 28;
const COLLECTION: u8 = 29;
const RECURSIVE: u8 = 30;
const MASK: u8 = 31;
const NAMED: u8 = 32;
const ARRAY: u8 = 33;
const KEY: u8 = 34;
const DURATION: u8 = 35;
const INSTANT: u8 = 36;
const BOXED: u8 = 37;
const MAX_NODES: usize = 4096;
const MAX_RANK: usize = 8;
const MAX_DEPTH: usize = 80;
/// Set in the tag of [`Kind::Rows`] only.
const ROWS: u8 = 0x40;
const UNNAMED: u8 = 0;
const RECORD: u8 = 1;
/// Decoded only with [`VALUES_FEATURE`], as every Result is.
const MAIN: u8 = 2;

/// One field of a row, numbered as in `rows_v1.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RowField {
    Int = 1,
    Rune = 2,
    String = 3,
}

impl RowField {
    fn decode(tag: u8) -> Option<Self> {
        [Self::Int, Self::Rune, Self::String]
            .into_iter()
            .find(|field| *field as u8 == tag)
    }

    pub fn stock_name(self) -> &'static str {
        match self {
            Self::Int => "Int",
            Self::Rune => "Rune",
            Self::String => "String",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Container {
    Sequence = 0,
    Map = 1,
    Set = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Scalar(wire::Kind),
    Sequence,
    Pairs,
    OptionalInt,
    Rune,
    /// Seq Bool, a word for each item.
    Mask,
    /// `buffer<rows>`: a table, or a sequence with a Rune or String field.
    Rows(Container, RowField, Option<RowField>),
    /// The lane of a [`Value::Collection`], which has no tag of its own.
    Nested(bool),
    /// The lane of a [`Value::Boxed`], which has no tag of its own either.
    Boxed,
    /// One owner of raw bytes.
    Bytes,
    /// A random key: one owner of the bytes that `random_keys.rs` describes.
    Key,
    /// An I/O failure interned by the invocation.
    IoError,
    /// The offset of the first invalid byte.
    Utf8Error,
    /// Nanoseconds since the Unix epoch.
    Timestamp,
    /// Signed nanoseconds.
    Duration,
    /// Nanoseconds of the monotonic clock, which are never shown.
    Instant,
}

impl Kind {
    pub const STRING: Self = Self::Scalar(wire::Kind::String);

    pub fn tag(self) -> u8 {
        match self {
            Self::Scalar(kind) => kind as u8,
            Self::Sequence => 6,
            Self::Pairs => 7,
            Self::OptionalInt => 10,
            Self::Rune => RUNE,
            Self::Mask => MASK,
            Self::Nested(_) => COLLECTION,
            Self::Boxed => BOXED,
            Self::Bytes => BYTES,
            Self::Key => KEY,
            Self::IoError => IO_ERROR,
            Self::Utf8Error => UTF8_ERROR,
            Self::Timestamp => TIMESTAMP,
            Self::Duration => DURATION,
            Self::Instant => INSTANT,
            Self::Rows(container, key, value) => {
                ROWS | (container as u8) << 4 | value.map_or(0, |v| v as u8) << 2 | key as u8
            }
        }
    }

    fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            6 => Self::Sequence,
            7 => Self::Pairs,
            10 => Self::OptionalInt,
            RUNE => Self::Rune,
            MASK => Self::Mask,
            BYTES => Self::Bytes,
            KEY => Self::Key,
            IO_ERROR => Self::IoError,
            UTF8_ERROR => Self::Utf8Error,
            TIMESTAMP => Self::Timestamp,
            DURATION => Self::Duration,
            INSTANT => Self::Instant,
            _ if tag & 0xc0 == ROWS => {
                let key = RowField::decode(tag & 3)?;
                let value = match tag >> 2 & 3 {
                    0 => None,
                    value => Some(RowField::decode(value)?),
                };
                let container = match (tag >> 4 & 3, value) {
                    (0, _) => Container::Sequence,
                    (1, Some(_)) => Container::Map,
                    (2, None) => Container::Set,
                    _ => return None,
                };
                // Int sequences are word spans.
                let ints = key == RowField::Int && matches!(value, None | Some(RowField::Int));
                if ints && container == Container::Sequence {
                    return None;
                }
                Self::Rows(container, key, value)
            }
            _ => Self::Scalar(wire::Kind::decode(tag)?),
        })
    }

    pub fn stock_name(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::Rows(container, key, value) => {
                let key = key.stock_name();
                return Cow::Owned(match (container, value.map(RowField::stock_name)) {
                    (Container::Sequence, None) => format!("Seq {key}"),
                    (Container::Sequence, Some(value)) => format!("Seq ({key}, {value})"),
                    (Container::Map, value) => format!("Map {key} {}", value.unwrap_or_default()),
                    (Container::Set, _) => format!("Set {key}"),
                });
            }
            Self::Rune => "Rune",
            Self::Scalar(kind) => kind.stock_name(),
            Self::Sequence => "Seq Int",
            Self::Pairs => "Seq (Int, Int)",
            Self::OptionalInt => "Option Int",
            Self::Mask => "Seq Bool",
            Self::Nested(_) => "Seq",
            Self::Boxed => "variant",
            Self::Bytes => "Bytes",
            Self::Key => "RandomKey",
            Self::IoError => "IOError",
            Self::Utf8Error => "Utf8Error",
            Self::Timestamp => "Timestamp",
            Self::Duration => "Duration",
            Self::Instant => "Instant",
        })
    }

    pub fn requires_json(self) -> bool {
        !matches!(self, Self::Scalar(kind) if !matches!(kind, wire::Kind::String))
    }

    /// Whether a structured result may contain this value.
    pub fn is_leaf(self) -> bool {
        !matches!(self, Self::OptionalInt)
    }

    pub fn is_span(self) -> bool {
        matches!(
            self,
            Self::Sequence
                | Self::Pairs
                | Self::Mask
                | Self::Rows(..)
                | Self::Nested(_)
                | Self::Boxed
        )
    }

    /// Whether only an invocation with effects makes this value.
    pub fn needs_host(self) -> bool {
        matches!(self, Self::IoError)
    }

    /// Whether only a launcher with [`TEXT_FEATURE`] decodes this tag.
    fn needs_text(self) -> bool {
        matches!(self, Self::Rune | Self::Rows(..))
    }

    pub fn words(self) -> usize {
        match self {
            Self::Scalar(kind) if !matches!(kind, wire::Kind::String) => 1,
            Self::Rune | Self::IoError | Self::Utf8Error => 1,
            Self::Timestamp | Self::Duration | Self::Instant => 1,
            _ => 2,
        }
    }

    pub fn pairs(self) -> bool {
        matches!(self, Self::Pairs)
    }
}

/// The layout of a published value or an admitted argument, as words in SSA
/// order. A tag word precedes the lanes of every alternative; the lanes of the
/// other alternatives hold zero words and empty owners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Leaf(Kind),
    Unit,
    /// An Int argument with inclusive bounds.
    Range(i64, i64),
    /// A rank-one Int array and its extent, if fixed.
    Vector(Option<u64>),
    /// The same in an argument, whose extent has a name.
    Named(Cow<'a, str>),
    /// Any other array: `Vector` or `Named` for each extent, and the layout
    /// that a `Seq` of the element has. From rank two on, a word for each extent
    /// follows the storage. A result knows none of its extents. An argument
    /// whose items are Ints with bounds has the layout of one item instead.
    Array(Vec<Self>, Box<Self>),
    Tuple(Vec<Self>),
    Record(Vec<(Cow<'a, str>, Self)>),
    /// None is 0 and Some is 1.
    Option(Box<Self>),
    /// Ok is 0 and Err is 1.
    Result(Box<[Self; 2]>),
    Variant(Vec<Case<'a>>),
    /// `buffer<rows>` whose rows hold the lanes of this element, with a
    /// descriptor. A map's element is the pair of its key and value.
    Collection(Container, Box<Self>),
    /// The variant this many variants further out. A collection or a box lies
    /// between, so the lanes of a value stay finite.
    Recursive(usize),
    /// `buffer<rows>` whose only row holds the lanes of this variant, which
    /// contains itself without a collection between.
    Boxed(Box<Self>),
    /// The source type of an argument, which its diagnostics name.
    Typed(Cow<'a, str>, Box<Self>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case<'a> {
    /// The constructor, or the type when `opaque` hides the constructor. Empty
    /// if the only field is a [`Value::Boxed`] whose text stands for the case.
    pub name: Cow<'a, str>,
    pub opaque: bool,
    pub fields: Vec<Value<'a>>,
}

impl<'a> Value<'a> {
    /// Every lane in order; `None` is a tag word. A recursive reference occurs
    /// only below a collection or a box, which is one lane.
    pub fn lanes(&self, lane: &mut dyn FnMut(Option<Kind>)) {
        match self {
            Self::Unit => {}
            Self::Leaf(kind) => lane(Some(*kind)),
            Self::Range(..) => lane(Some(Kind::Scalar(wire::Kind::I64))),
            Self::Vector(_) | Self::Named(_) => lane(Some(Kind::Sequence)),
            Self::Tuple(items) => items.iter().for_each(|item| item.lanes(lane)),
            Self::Record(fields) => fields.iter().for_each(|(_, field)| field.lanes(lane)),
            Self::Option(item) => {
                lane(None);
                item.lanes(lane);
            }
            Self::Result(cases) => {
                lane(None);
                cases.iter().for_each(|case| case.lanes(lane));
            }
            Self::Variant(cases) => {
                lane(None);
                for field in cases.iter().flat_map(|case| &case.fields) {
                    field.lanes(lane);
                }
            }
            Self::Typed(_, value) => value.lanes(lane),
            Self::Array(extents, storage) => {
                storage.stored().lanes(lane);
                if extents.len() > 1 {
                    (extents.iter()).for_each(|_| lane(Some(Kind::Scalar(wire::Kind::I64))));
                }
            }
            Self::Collection(container, _) => {
                lane(Some(Kind::Nested(*container != Container::Sequence)));
            }
            Self::Boxed(_) => lane(Some(Kind::Boxed)),
            Self::Recursive(_) => {}
        }
    }

    /// Whether `sorted_v1.rs` writes the JSON of this value.
    pub fn has_sorted_json(&self) -> bool {
        !self.any(|layout| match layout {
            Self::Range(..)
            | Self::Named(_)
            | Self::Variant(_)
            | Self::Boxed(_)
            | Self::Recursive(_) => true,
            Self::Leaf(kind) => {
                matches!(kind, Kind::OptionalInt | Kind::IoError | Kind::Instant)
            }
            _ => false,
        })
    }

    /// Whether `test` accepts this layout or one inside it.
    fn any(&self, test: fn(&Self) -> bool) -> bool {
        test(self)
            || match self {
                Self::Leaf(_)
                | Self::Unit
                | Self::Range(..)
                | Self::Vector(_)
                | Self::Named(_)
                | Self::Recursive(_) => false,
                Self::Tuple(items) => items.iter().any(|item| item.any(test)),
                Self::Record(fields) => fields.iter().any(|(_, field)| field.any(test)),
                Self::Collection(_, item)
                | Self::Boxed(item)
                | Self::Option(item)
                | Self::Typed(_, item) => item.any(test),
                Self::Array(extents, storage) => {
                    extents.iter().any(|extent| extent.any(test)) || storage.any(test)
                }
                Self::Result(cases) => cases.iter().any(|case| case.any(test)),
                Self::Variant(cases) => {
                    (cases.iter().flat_map(|case| &case.fields)).any(|field| field.any(test))
                }
            }
    }

    /// Whether only a launcher with [`NESTED_FEATURE`] decodes this layout.
    fn needs_nested(&self) -> bool {
        self.any(|value| {
            matches!(
                value,
                Self::Leaf(Kind::Mask) | Self::Collection(..) | Self::Recursive(_)
            )
        })
    }

    /// Whether this is how a `Seq` stores the elements of an array other than
    /// Int, which has a layout of its own.
    fn stores_elements(&self) -> bool {
        match self {
            Self::Leaf(Kind::Mask) => true,
            Self::Leaf(Kind::Rows(Container::Sequence, field, None)) => *field != RowField::Int,
            Self::Collection(Container::Sequence, item) => {
                matches!(
                    **item,
                    Self::Leaf(Kind::Scalar(wire::Kind::F32 | wire::Kind::F64))
                )
            }
            _ => false,
        }
    }

    /// Whether this is an Int with bounds, as the storage of an array has it.
    fn is_bounded(&self) -> bool {
        matches!(self, Self::Typed(_, item) if matches!(**item, Self::Range(..)))
    }

    /// The layout of an array's cells. Bounds are compared on admission only.
    fn stored(&self) -> &Self {
        if self.is_bounded() {
            &Self::Leaf(Kind::Sequence)
        } else {
            self
        }
    }

    /// Whether this is an array of rank two or more.
    pub fn is_matrix(&self) -> bool {
        matches!(self, Self::Array(extents, _) if extents.len() > 1)
    }

    /// Whether this is an array whose encoding only an argument may have. The
    /// program compares every extent of a result itself.
    fn only_in_arguments(&self) -> bool {
        matches!(self, Self::Array(extents, storage)
            if extents.len() < 2
                || storage.is_bounded()
                || extents.iter().any(|extent| *extent != Self::Vector(None)))
    }

    pub fn words(&self) -> usize {
        let mut words = 0;
        self.lanes(&mut |kind| words += kind.map_or(1, Kind::words));
        words
    }

    fn needs_text(&self) -> bool {
        let mut found = false;
        self.lanes(&mut |kind| {
            found |= kind.is_some_and(|kind| kind.needs_text() || kind == Kind::STRING);
        });
        found
    }

    /// Whether only a launcher with [`VALUES_FEATURE`] decodes this layout.
    /// Option and Tuple of leaves keep their first encoding.
    fn needs_values(&self) -> bool {
        let leaf = |value: &Self| matches!(value, Self::Leaf(_));
        match self {
            Self::Leaf(_) => false,
            Self::Option(item) => !leaf(item),
            Self::Tuple(items) => {
                !(1..=MAX_FIELDS).contains(&items.len()) || !items.iter().all(leaf)
            }
            _ => true,
        }
    }

    pub fn encode(&self, bytes: &mut Vec<u8>) {
        if self.needs_values() {
            bytes.push(VALUES);
        }
        self.encode_nested(bytes);
    }

    fn encode_nested(&self, bytes: &mut Vec<u8>) {
        let count = |bytes: &mut Vec<u8>, n: usize| bytes.extend((n as u32).to_le_bytes());
        let text = |bytes: &mut Vec<u8>, text: &str| {
            count(bytes, text.len());
            bytes.extend(text.as_bytes());
        };
        match self {
            Self::Leaf(kind) => bytes.push(kind.tag()),
            Self::Unit => bytes.push(UNIT),
            Self::Range(min, max) => {
                bytes.push(RANGE);
                wire::encode_bounds(bytes, (*min, *max));
            }
            Self::Vector(extent) => {
                bytes.push(VECTOR);
                bytes.extend(extent.unwrap_or(u64::MAX).to_le_bytes());
            }
            Self::Named(name) => {
                bytes.push(NAMED);
                text(bytes, name);
            }
            Self::Array(extents, storage) => {
                bytes.push(ARRAY);
                extents
                    .iter()
                    .for_each(|extent| extent.encode_nested(bytes));
                storage.encode_nested(bytes);
            }
            Self::Option(item) => {
                bytes.push(OPTION);
                item.encode_nested(bytes);
            }
            Self::Tuple(items) => {
                bytes.push(TUPLE);
                count(bytes, items.len());
                items.iter().for_each(|item| item.encode_nested(bytes));
            }
            Self::Record(fields) => {
                bytes.push(FIELDS);
                count(bytes, fields.len());
                for (name, field) in fields {
                    text(bytes, name);
                    field.encode_nested(bytes);
                }
            }
            Self::Result(cases) => {
                bytes.push(RESULT);
                cases.iter().for_each(|case| case.encode_nested(bytes));
            }
            Self::Variant(cases) => {
                bytes.push(VARIANT);
                count(bytes, cases.len());
                for case in cases {
                    text(bytes, &case.name);
                    bytes.push(case.opaque.into());
                    count(bytes, case.fields.len());
                    case.fields
                        .iter()
                        .for_each(|field| field.encode_nested(bytes));
                }
            }
            Self::Typed(name, value) => {
                bytes.push(TYPED);
                text(bytes, name);
                value.encode_nested(bytes);
            }
            Self::Collection(container, item) => {
                bytes.extend([COLLECTION, *container as u8]);
                item.encode_nested(bytes);
            }
            Self::Boxed(variant) => {
                bytes.push(BOXED);
                variant.encode_nested(bytes);
            }
            Self::Recursive(up) => {
                bytes.push(RECURSIVE);
                count(bytes, *up);
            }
        }
    }

    /// The encoding as a constant of the program, which only holds text: one
    /// character for each byte.
    pub fn encode_text(&self) -> String {
        let mut bytes = Vec::new();
        self.encode_nested(&mut bytes);
        bytes.into_iter().map(char::from).collect()
    }

    /// The bytes that [`Self::encode_text`] wrote.
    pub fn text_bytes(text: &str) -> Option<Vec<u8>> {
        text.chars().map(|c| u8::try_from(c).ok()).collect()
    }

    pub fn read(bytes: &'a [u8]) -> Option<Self> {
        let mut cursor = Cursor(bytes);
        let value = Self::decode_nested(&mut cursor, 0, &mut Limits::default())?;
        cursor.0.is_empty().then_some(value)
    }

    /// Whether only the invocation knows the text of a value inside.
    pub fn needs_host(&self) -> bool {
        self.any(|value| matches!(value, Self::Leaf(kind) if kind.needs_host()))
    }

    fn decode(cursor: &mut Cursor<'a>) -> Option<Self> {
        let nested = cursor.0.first() == Some(&VALUES);
        if nested {
            cursor.byte()?;
        }
        let value = Self::decode_nested(cursor, 0, &mut Limits::default())?;
        // One encoding for each layout.
        (value.needs_values() == nested).then_some(value)
    }

    fn decode_nested(cursor: &mut Cursor<'a>, depth: usize, budget: &mut Limits) -> Option<Self> {
        if depth > MAX_DEPTH {
            return None;
        }
        budget.nodes = budget.nodes.checked_sub(1)?;
        Some(match cursor.byte()? {
            UNIT => Self::Unit,
            RANGE => {
                let (min, max) = cursor.bounds()?;
                Self::Range(min, max)
            }
            VECTOR => Self::Vector(Some(decode_word(cursor)?).filter(|&extent| extent != u64::MAX)),
            NAMED => Self::Named(cursor.text().filter(|name| !name.is_empty())?.into()),
            ARRAY => {
                // The first node that is not an extent is the storage.
                let mut extents = Vec::new();
                let storage = loop {
                    let node = Self::decode_nested(cursor, depth + 1, budget)?;
                    if !matches!(node, Self::Vector(_) | Self::Named(_)) {
                        break node;
                    }
                    extents.push(node);
                };
                // A rank-one array of Int has a layout of its own.
                let words = extents.len() > 1 && storage == Self::Leaf(Kind::Sequence);
                let known = words || storage.stores_elements() || storage.is_bounded();
                ((1..=MAX_RANK).contains(&extents.len()) && known)
                    .then_some(Self::Array(extents, storage.into()))?
            }
            OPTION => Self::Option(Self::decode_nested(cursor, depth + 1, budget)?.into()),
            TUPLE => Self::Tuple(Self::decode_list(cursor, depth, budget)?),
            FIELDS => {
                let mut fields = Vec::new();
                for _ in 0..cursor.number()? {
                    let name = cursor.text()?;
                    fields.push((name.into(), Self::decode_nested(cursor, depth + 1, budget)?));
                }
                Self::Record(fields)
            }
            RESULT => {
                let ok = Self::decode_nested(cursor, depth + 1, budget)?;
                let error = Self::decode_nested(cursor, depth + 1, budget)?;
                Self::Result([ok, error].into())
            }
            COLLECTION => {
                let container = match cursor.byte()? {
                    0 => Container::Sequence,
                    1 => Container::Map,
                    2 => Container::Set,
                    _ => return None,
                };
                let outer = budget.variants.clone();
                budget.variants.iter_mut().for_each(|below| *below = true);
                let item = Self::decode_nested(cursor, depth + 1, budget)?;
                budget.variants = outer;
                let pair = matches!(&item, Self::Tuple(items) if items.len() == 2);
                if container == Container::Map && !pair {
                    return None;
                }
                Self::Collection(container, item.into())
            }
            BOXED => {
                let outer = budget.variants.clone();
                budget.variants.iter_mut().for_each(|below| *below = true);
                let variant = Self::decode_nested(cursor, depth + 1, budget)?;
                budget.variants = outer;
                matches!(variant, Self::Variant(_) | Self::Recursive(_))
                    .then_some(Self::Boxed(variant.into()))?
            }
            RECURSIVE => {
                let up = cursor.number()?;
                let below = budget.variants.iter().rev().nth(up).copied()?;
                below.then_some(Self::Recursive(up))?
            }
            VARIANT => {
                budget.variants.push(false);
                let mut cases = Vec::new();
                for _ in 0..cursor.number()? {
                    let name = cursor.text()?;
                    let opaque = match cursor.byte()? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    };
                    let fields = Self::decode_list(cursor, depth, budget)?;
                    cases.push(Case {
                        name: name.into(),
                        opaque,
                        fields,
                    });
                }
                budget.variants.pop();
                Self::Variant(cases)
            }
            TYPED => {
                let name = cursor.text()?;
                Self::Typed(
                    name.into(),
                    Self::decode_nested(cursor, depth + 1, budget)?.into(),
                )
            }
            tag => Self::Leaf(Kind::decode(tag).filter(|kind| kind.is_leaf())?),
        })
    }

    fn decode_list(
        cursor: &mut Cursor<'a>,
        depth: usize,
        budget: &mut Limits,
    ) -> Option<Vec<Self>> {
        (0..cursor.number()?)
            .map(|_| Self::decode_nested(cursor, depth + 1, budget))
            .collect()
    }
}

struct Limits {
    nodes: usize,
    /// For each enclosing variant, whether a collection lies below it.
    variants: Vec<bool>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: MAX_NODES,
            variants: Vec::new(),
        }
    }
}

fn decode_word(cursor: &mut Cursor<'_>) -> Option<u64> {
    Some(u64::from_le_bytes(cursor.take(8)?.try_into().ok()?))
}

/// The tag of each argument. Layouts follow the result's in argument order.
pub fn encode_param_tags(params: &[Value<'_>], bytes: &mut Vec<u8>) {
    bytes.extend(params.iter().map(|param| match param {
        Value::Leaf(kind) => kind.tag(),
        _ => VALUES,
    }));
}

pub fn encode_param_layouts(params: &[Value<'_>], bytes: &mut Vec<u8>) {
    for param in params {
        if !matches!(param, Value::Leaf(_)) {
            param.encode_nested(bytes);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output<'a> {
    /// One leaf or Option Int, encoded by its tag alone.
    Single(Kind),
    Unnamed(Value<'a>),
    /// The Result of the entry, whose Err makes the run fail.
    Main(Value<'a>),
    /// Source-ordered fields of a named record.
    Record(Vec<(&'a str, Value<'a>)>),
}

impl<'a> Output<'a> {
    pub fn tag(&self) -> u8 {
        match self {
            Self::Single(kind) => kind.tag(),
            _ => STRUCTURED,
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &Value<'a>> {
        let (one, fields) = match self {
            Self::Single(_) => (None, &[][..]),
            Self::Unnamed(value) | Self::Main(value) => (Some(value), &[][..]),
            Self::Record(fields) => (None, fields.as_slice()),
        };
        one.into_iter().chain(fields.iter().map(|(_, value)| value))
    }

    pub fn words(&self) -> usize {
        match self {
            Self::Single(kind) => kind.words(),
            _ => self.values().map(Value::words).sum(),
        }
    }

    pub fn encode_layout(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Single(_) => {}
            Self::Unnamed(value) => {
                bytes.push(UNNAMED);
                value.encode(bytes);
            }
            Self::Main(value) => {
                bytes.push(MAIN);
                value.encode(bytes);
            }
            Self::Record(fields) => {
                bytes.push(RECORD);
                bytes.extend((fields.len() as u32).to_le_bytes());
                for (name, value) in fields {
                    bytes.extend((name.len() as u32).to_le_bytes());
                    bytes.extend(name.as_bytes());
                    value.encode(bytes);
                }
            }
        }
    }

    fn decode_layout(cursor: &mut Cursor<'a>) -> Option<Self> {
        match cursor.byte()? {
            UNNAMED => {
                let value = Value::decode(cursor)?;
                // Leaves and Option Int have a tag of their own.
                let single = match &value {
                    Value::Leaf(_) => true,
                    Value::Option(item) => **item == Value::Leaf(Kind::Scalar(wire::Kind::I64)),
                    _ => false,
                };
                (!single).then_some(Self::Unnamed(value))
            }
            MAIN => Value::decode(cursor)
                .filter(|value| matches!(value, Value::Result(_)))
                .map(Self::Main),
            RECORD => {
                let count = cursor.number()?;
                if !(1..=MAX_FIELDS).contains(&count) {
                    return None;
                }
                let mut fields = Vec::with_capacity(count);
                for _ in 0..count {
                    let name = cursor.text()?;
                    if name.is_empty() || fields.iter().any(|(other, _)| *other == name) {
                        return None;
                    }
                    fields.push((name, Value::decode(cursor)?));
                }
                Some(Self::Record(fields))
            }
            _ => None,
        }
    }
}

pub struct Metadata<'a> {
    pub params: Vec<Value<'a>>,
    pub result: Output<'a>,
    pub message_prefix: &'a str,
    pub declaration: &'a str,
    pub memory_refusal: Option<(&'a str, &'a str)>,
    site_count: usize,
    sites: &'a [u8],
}

/// How the failure words complete a site's message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Detail {
    /// The message is complete; there are no lanes.
    Static = 0,
    /// One lane: the signed source index.
    Index = 1,
    /// One lane: a negative endpoint. Two lanes: the rejected range.
    Slice = 2,
    /// Two lanes: the mask length and the source length.
    Filter = 3,
    /// Two lanes: the length and the expected extent.
    Shape = 4,
    /// One lane: the item where a reduction overflowed.
    Overflow = 5,
    /// Two lanes: the numbers of keys and items.
    SortBy = 6,
    /// One lane: the item where elementwise arithmetic failed.
    Item = 7,
    /// Two lanes: the lengths of two operands.
    Lengths = 8,
    /// A lane for each [`HOLE`] in the message, in order.
    Holes = 9,
    /// One lane: how many elements an array would have. The message is complete,
    /// and only the JSON form reports the number.
    Elements = 10,
    /// Two lanes: the address and length of UTF-8 text that a helper made for
    /// this failure. Nothing releases it: the program ends with the failure, and
    /// what it releases before that may not include the text.
    Text = 11,
}

impl Detail {
    fn decode(tag: u8) -> Option<Self> {
        [
            Self::Static,
            Self::Index,
            Self::Slice,
            Self::Filter,
            Self::Shape,
            Self::Overflow,
            Self::SortBy,
            Self::Item,
            Self::Lengths,
            Self::Holes,
            Self::Elements,
            Self::Text,
        ]
        .into_iter()
        .find(|detail| *detail as u8 == tag)
    }

    /// The dynamic end of the interpreter's message for `lanes`.
    pub fn message(self, lanes: &[u64]) -> Option<String> {
        let endpoint = |value: i64| {
            let prefix = if value < 0 { "offset" } else { "index" };
            format!("{prefix} {value} is out of bounds")
        };
        match (self, lanes) {
            (Self::Index, &[index]) => Some(endpoint(index as i64)),
            (Self::Overflow, &[index]) => Some(format!("overflow at logical index {index}")),
            (Self::Slice, &[offset]) if (offset as i64) < 0 => Some(endpoint(offset as i64)),
            (Self::Slice, &[start, end]) => Some(format!("slice {start}..{end} is out of bounds")),
            (Self::Filter, &[mask, items]) => {
                Some(format!("filter mask has length {mask}; expected {items}"))
            }
            (Self::Item, &[index]) => Some(index.to_string()),
            (Self::Elements, &[_]) => Some(String::new()),
            (Self::Text, &[address, count]) => text_at(address, count),
            (Self::Lengths, &[left, right]) => Some(format!("{left} and {right}")),
            (Self::SortBy, &[keys, items]) => {
                Some(format!("sortBy has {keys} keys for {items} items"))
            }
            (Self::Shape, &[actual, expected]) => Some(format!(
                "shape [{actual}] does not match expected [{expected}]"
            )),
            _ => None,
        }
    }
}

/// The text of a [`Detail::Text`] failure, unless its words cannot describe one.
fn text_at(address: u64, count: u64) -> Option<String> {
    if count == 0 {
        return Some(String::new());
    }
    let whole = isize::try_from(count).is_ok() && address.checked_add(count).is_some();
    if address == 0 || !whole {
        return None;
    }
    // SAFETY: a helper of the runtime returned both words together, in this
    // process. The compiler only asks for the empty text.
    let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, count as usize) };
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

/// In the place of a [`Detail`]: the site is equal to an earlier one, whose place
/// among the bytes of all sites follows. Every expanded call copies the sites of
/// its function, so large programs have the same ones many times.
pub const REPEATED: u8 = 255;

pub struct Site<'a> {
    pub detail: Detail,
    pub message: &'a str,
    pub json: &'a str,
}

impl Site<'_> {
    /// The interpreter's message for `lanes`, if the site has that many.
    pub fn complete(&self, lanes: &[u64]) -> Option<String> {
        if self.detail != Detail::Holes {
            let detail = self.detail.message(lanes)?;
            return Some(format!("{}{detail}", self.message));
        }
        fill(self.message, lanes)
    }
}

/// Write each lane where the message has a hole for it.
pub fn fill(message: &str, lanes: &[u64]) -> Option<String> {
    let mut parts = message.split(HOLE);
    let mut text = parts.next()?.to_owned();
    for lane in lanes {
        text += &lane.to_string();
        text += parts.next()?;
    }
    parts.next().is_none().then_some(text)
}

impl<'a> Metadata<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return None;
        }
        let mut cursor = Cursor(bytes.strip_prefix(MAGIC)?);
        let param_count = cursor.number()?;
        let site_count = cursor.number()?;
        let result = cursor.byte()?;
        let tags = cursor.take(param_count)?;
        let result = if result == STRUCTURED {
            Output::decode_layout(&mut cursor)?
        } else {
            Output::Single(Kind::decode(result)?)
        };
        if (result.values()).any(|value| value.any(Value::only_in_arguments)) {
            return None;
        }
        let params = tags
            .iter()
            .map(|&tag| match tag {
                VALUES => Value::decode_nested(&mut cursor, 0, &mut Limits::default())
                    .filter(|value| !matches!(value, Value::Leaf(_))),
                tag => Kind::decode(tag)
                    .filter(|kind| kind.is_leaf())
                    .map(Value::Leaf),
            })
            .collect::<Option<_>>()?;
        let message_prefix = cursor.text()?;
        let declaration = cursor.text()?;
        let memory = (cursor.text()?, cursor.text()?);
        let memory_refusal = match (memory.0.is_empty(), memory.1.is_empty()) {
            (true, true) => None,
            (false, false) => Some(memory),
            _ => return None,
        };
        let sites = cursor.0;
        for _ in 0..site_count {
            next_site(&mut cursor, sites)?;
        }
        cursor.0.is_empty().then_some(Self {
            params,
            result,
            message_prefix,
            declaration,
            memory_refusal,
            site_count,
            sites,
        })
    }

    /// All sites, each time that they occur.
    fn sites(&self) -> impl Iterator<Item = Site<'a>> {
        let (mut cursor, sites) = (Cursor(self.sites), self.sites);
        std::iter::from_fn(move || next_site(&mut cursor, sites))
    }

    /// Whether a launcher without [`REPEATED_FEATURE`] would reject it.
    pub fn needs_repeated(&self) -> bool {
        let mut cursor = Cursor(self.sites);
        while let Some(&tag) = cursor.0.first() {
            if tag == REPEATED {
                return true;
            }
            if read_site(&mut cursor).is_none() {
                break;
            }
        }
        false
    }

    /// Whether a launcher without [`TEXT_FEATURE`] would reject this metadata.
    pub fn needs_text(&self) -> bool {
        let param = |value: &Value<'_>| match value {
            Value::Leaf(kind) => kind.needs_text(),
            value => value.needs_text(),
        };
        self.params.iter().any(param)
            || match &self.result {
                Output::Single(kind) => kind.needs_text(),
                output => output.values().any(Value::needs_text),
            }
    }

    /// Whether an argument, or the result, has a lane that `test` accepts.
    fn holds(&self, test: impl Fn(Kind) -> bool) -> [bool; 2] {
        let holds = |value: &Value<'_>| {
            let mut found = false;
            value.lanes(&mut |kind| found |= kind.is_some_and(&test));
            found
        };
        [
            self.params.iter().any(holds),
            matches!(self.result, Output::Single(kind) if test(kind))
                || self.result.values().any(holds),
        ]
    }

    /// Whether an argument holds a value that only an effect makes, or a
    /// result does.
    pub fn needs_host(&self) -> [bool; 2] {
        self.holds(Kind::needs_host)
    }

    /// Whether a launcher without [`BYTES_FEATURE`] would reject it. With
    /// effects, such a launcher already publishes Bytes.
    pub fn needs_bytes(&self, provider: bool) -> bool {
        let [argument, result] = self.holds(|kind| kind == Kind::Bytes);
        argument || result && !provider || self.holds(|kind| kind == Kind::Utf8Error) != [false; 2]
    }

    /// Whether a launcher without [`RANDOM_FEATURE`] would reject it.
    pub fn needs_keys(&self) -> bool {
        self.result == Output::Single(Kind::Key)
            || (self.params.iter().chain(self.result.values()))
                .any(|value| value.any(|value| *value == Value::Leaf(Kind::Key)))
    }

    /// Whether a launcher without [`TIMESTAMP_FEATURE`] would reject it.
    pub fn needs_timestamps(&self) -> bool {
        self.result == Output::Single(Kind::Timestamp)
            || (self.params.iter().chain(self.result.values()))
                .any(|value| value.any(|value| *value == Value::Leaf(Kind::Timestamp)))
    }

    /// Whether a launcher without [`DURATION_FEATURE`] would reject it.
    pub fn needs_durations(&self) -> bool {
        matches!(self.result, Output::Single(Kind::Duration | Kind::Instant))
            || (self.params.iter().chain(self.result.values())).any(|value| {
                value.any(|value| matches!(value, Value::Leaf(Kind::Duration | Kind::Instant)))
            })
    }

    /// Whether a launcher without [`EXTENT_FEATURE`] would reject it.
    pub fn needs_extents(&self) -> bool {
        let named = |value: &Value<'_>| matches!(value, Value::Named(_));
        self.params.iter().any(|value| value.any(named))
    }

    /// Whether a launcher without [`BYTE_ROWS_FEATURE`] would misread it.
    pub fn needs_byte_rows(&self) -> bool {
        let rows = |value: &Value<'_>| {
            let Value::Collection(_, item) = value else {
                return false;
            };
            let mut found = false;
            item.lanes(&mut |kind| found |= matches!(kind, Some(Kind::Bytes | Kind::Key)));
            found
        };
        (self.params.iter().chain(self.result.values())).any(|value| value.any(rows))
    }

    /// Whether a launcher without [`COMPOSITE_KEY_FEATURE`] would reject it, or
    /// would look up its keys by their first lane alone.
    pub fn needs_composite_keys(&self) -> bool {
        let composite = |value: &Value<'_>| match value {
            Value::Collection(Container::Set, _) => true,
            Value::Collection(Container::Map, entry) => {
                let Value::Tuple(entry) = &**entry else {
                    return false;
                };
                let (mut lanes, mut plain) = (0, true);
                entry[0].lanes(&mut |kind| {
                    lanes += 1;
                    plain &= matches!(kind, None | Some(Kind::Scalar(_) | Kind::Rune));
                });
                lanes != 1 || !plain
            }
            _ => false,
        };
        (self.params.iter().chain(self.result.values())).any(|value| value.any(composite))
    }

    /// Whether a launcher without [`ARRAY_FEATURE`] would reject it.
    pub fn needs_arrays(&self) -> bool {
        let array = |value: &Value<'_>| matches!(value, Value::Array(..));
        self.params.iter().any(|value| value.any(array))
    }

    /// Whether a launcher without [`wire::BOUNDS_FEATURE`] would reject it.
    pub fn needs_bounds(&self) -> bool {
        let bounded =
            |value: &Value<'_>| matches!(value, Value::Array(_, storage) if storage.is_bounded());
        self.params.iter().any(|value| value.any(bounded))
    }

    /// Whether a launcher without [`SHAPE_FEATURE`] would reject it, or would
    /// reserve too few words for a failure. The second depends on every site of
    /// the module, also in a program without a matrix at its entry.
    pub fn needs_shapes(&self) -> bool {
        (self.params.iter().chain(self.result.values())).any(|value| value.any(Value::is_matrix))
            || self.sites().any(|site| site.detail == Detail::Holes)
    }

    /// Whether a launcher without [`ELEMENTS_FEATURE`] would reject it.
    pub fn needs_elements(&self) -> bool {
        self.sites().any(|site| site.detail == Detail::Elements)
    }

    /// Whether a launcher without [`VALUES_FEATURE`] would reject it.
    pub fn needs_values(&self) -> bool {
        self.params
            .iter()
            .any(|value| !matches!(value, Value::Leaf(_)))
            || self.result.values().any(Value::needs_values)
            || (self.sites()).any(|site| matches!(site.detail, Detail::Shape | Detail::Overflow))
    }

    /// Whether a launcher without [`BOXED_FEATURE`] would reject it.
    pub fn needs_boxes(&self) -> bool {
        let boxed = |value: &Value<'_>| matches!(value, Value::Boxed(_));
        (self.params.iter().chain(self.result.values())).any(|value| value.any(boxed))
    }

    /// Whether a launcher without [`NESTED_FEATURE`] would reject it.
    pub fn needs_nested(&self) -> bool {
        self.params.iter().any(Value::needs_nested)
            || self.result.values().any(Value::needs_nested)
            || self.result == Output::Single(Kind::Mask)
    }

    pub fn site_count(&self) -> usize {
        self.site_count
    }

    pub fn site(&self, index: usize) -> Option<Site<'a>> {
        if index >= self.site_count {
            return None;
        }
        self.sites().nth(index)
    }
}

/// Read a site, or the earlier one that it is equal to. That one is whole.
fn next_site<'a>(cursor: &mut Cursor<'a>, sites: &'a [u8]) -> Option<Site<'a>> {
    let here = sites.len() - cursor.0.len();
    if cursor.0.first() != Some(&REPEATED) {
        return read_site(cursor);
    }
    cursor.byte()?;
    let earlier = cursor.number()?;
    read_site(&mut Cursor(sites.get(earlier..here)?))
}

fn read_site<'a>(cursor: &mut Cursor<'a>) -> Option<Site<'a>> {
    let detail = Detail::decode(cursor.byte()?)?;
    let message = cursor.text()?;
    let json = cursor.text()?;
    let holes = message.matches(HOLE).count();
    let valid = match detail {
        Detail::Holes => (1..=FAILURE_LANES).contains(&holes),
        _ => holes == 0,
    };
    (valid && !json.is_empty()).then_some(Site {
        detail,
        message,
        json,
    })
}

/// Row layouts for `buffer<rows>`, in the encoding that `rows_v1.rs` reads.
pub mod descriptor {
    use super::{Container, Kind, RowField, Value, wire};

    /// The layout of a nested collection's rows: a small schema number, or an
    /// entry of the same descriptor, possibly the one that contains it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Child {
        Small(usize),
        Entry(usize),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Lane {
        Word,
        Text,
        F32,
        F64,
        Span,
        /// The word of an I/O failure (`io_errors.rs`).
        Error,
        Bytes,
        /// Whether the rows are a table, and their layout.
        Rows(bool, Child),
        /// The same, in a block with a count of its owners, because its rows
        /// hold a box at some depth.
        Shared(bool, Child),
        /// The only row of a recursive value, in such a block.
        Boxed(Child),
    }

    /// The lanes of one row.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Row {
        pub lanes: Vec<Lane>,
        /// How many of them, from the first, are the key of a table. A sequence
        /// has no key; zero and one are stored alike.
        pub key: usize,
    }

    /// Bit beside the kind of a key lane that another one follows.
    const CONTINUES: usize = 16;
    /// The kinds of lanes that a key can have, and how a helper's name spells
    /// them.
    const LETTERS: [(usize, char); 7] = [
        (1, 'w'),
        (3, 't'),
        (10, 'b'),
        (6, 's'),
        (7, 'r'),
        // A box, and a sequence that holds some.
        (11, 'r'),
        (12, 'r'),
    ];

    fn letter(kind: usize) -> Option<char> {
        let found = LETTERS.iter().find(|(known, _)| *known == kind);
        found.map(|&(_, letter)| letter)
    }

    /// The key lanes of a row, spelled. `None` if no table has such a key.
    pub fn spell(row: &Row) -> Option<String> {
        let key = row.lanes.get(..row.key)?;
        let key: Option<String> = key.iter().map(|lane| letter(lane.kind())).collect();
        key.filter(|key| !key.is_empty())
    }

    /// [`spell`] for the entry at this offset of a finished descriptor.
    pub fn key(descriptor: &str, entry: usize) -> Option<String> {
        let entry = descriptor.as_bytes().get(entry..)?;
        let count = usize::from(*entry.first()?) | usize::from(*entry.get(1)?) << 7;
        let mut key = String::new();
        for index in 0..count {
            let lane = usize::from(*entry.get(4 + index * 6)?);
            key.push(letter(lane & 15)?);
            if lane & CONTINUES == 0 {
                return Some(key);
            }
        }
        None
    }

    /// Whether some row of a descriptor could have this many words.
    pub fn fits(words: usize) -> bool {
        words >> 14 == 0
    }

    impl Lane {
        fn kind(self) -> usize {
            match self {
                Self::Word => 1,
                Self::Text => 3,
                Self::F32 => 4,
                Self::F64 => 5,
                Self::Span => 6,
                Self::Rows(false, _) => 7,
                Self::Rows(true, _) => 8,
                Self::Error => 9,
                Self::Bytes => 10,
                Self::Boxed(_) => 11,
                Self::Shared(false, _) => 12,
                Self::Shared(true, _) => 13,
            }
        }

        pub fn words(self) -> usize {
            match self {
                Self::Word | Self::F32 | Self::F64 | Self::Error => 1,
                _ => 2,
            }
        }
    }

    /// Set in the kind of the first lane of an entry: a lane is shared, so the
    /// blocks of these rows count their owners.
    const COUNTED: usize = 64;
    /// The same: this is the row of a box.
    const ONLY_ROW: usize = 32;

    /// Mark every collection whose rows can hold such a collection again, at any
    /// depth, as in `Array(Seq Json)`: each has a block of its own, so that
    /// neither a copy nor a release follows the depth of a value. Only the
    /// compiler calls this, before [`encode`]: an argument holds no variant, so
    /// the launcher describes no type that contains itself.
    #[allow(dead_code)]
    pub fn recursive(entries: &mut [Row]) {
        let below = |row: &Row| {
            let child = |lane: &Lane| match *lane {
                Lane::Rows(_, Child::Entry(to)) | Lane::Shared(_, Child::Entry(to)) => Some(to),
                Lane::Boxed(Child::Entry(to)) => Some(to),
                _ => None,
            };
            row.lanes.iter().filter_map(child).collect::<Vec<_>>()
        };
        let below: Vec<_> = entries.iter().map(below).collect();
        // Every cycle has a lane that leads back.
        let back = |(at, below): (usize, &Vec<usize>)| below.iter().any(|&to| to <= at);
        if !below.iter().enumerate().any(back) {
            return;
        }
        let again = |from: usize| {
            let mut seen = vec![false; below.len()];
            let mut waiting = vec![from];
            while let Some(at) = waiting.pop() {
                for &to in &below[at] {
                    if !std::mem::replace(&mut seen[to], true) {
                        waiting.push(to);
                    }
                }
            }
            seen[from]
        };
        let again: Vec<_> = (0..below.len()).map(again).collect();
        for lane in entries.iter_mut().flat_map(|row| &mut row.lanes) {
            if let Lane::Rows(table, child @ Child::Entry(to)) = *lane
                && again[to]
            {
                *lane = Lane::Shared(table, child);
            }
        }
    }

    /// Mark every collection whose rows hold a box or a shared collection at some
    /// depth. Returns the flags of each entry.
    fn share(entries: &mut [Row]) -> Vec<usize> {
        let mut flags = vec![0; entries.len()];
        loop {
            let mut changed = false;
            for at in 0..entries.len() {
                for lane in &mut entries[at].lanes {
                    match *lane {
                        Lane::Rows(table, child @ Child::Entry(entry))
                            if flags[entry] & COUNTED != 0 =>
                        {
                            *lane = Lane::Shared(table, child);
                        }
                        Lane::Boxed(Child::Entry(entry)) => flags[entry] |= ONLY_ROW,
                        Lane::Shared(..) => {}
                        _ => continue,
                    }
                    changed |= flags[at] & COUNTED == 0;
                    flags[at] |= COUNTED;
                }
            }
            if !changed {
                return flags;
            }
        }
    }

    /// The small schema number of these fields.
    pub fn schema(key: RowField, value: Option<RowField>) -> u64 {
        key as u64 | value.map_or(0, |value| (value as u64) << 2)
    }

    /// Add the row layout of an element of a container, and of every
    /// collection inside it. An argument never holds a value of a variant, so
    /// the row of a box needs no lanes of its own.
    pub fn describe(container: Container, item: &Value<'_>, entries: &mut Vec<Row>) -> usize {
        let at = entries.len();
        entries.push(Row::default());
        let mut row = Row::default();
        match (container, item) {
            (Container::Map, Value::Tuple(entry)) => {
                for (part, layout) in entry.iter().enumerate() {
                    describe_lanes(layout, &mut row.lanes, entries);
                    if part == 0 {
                        row.key = row.lanes.len();
                    }
                }
            }
            (container, item) => {
                describe_lanes(item, &mut row.lanes, entries);
                if container == Container::Set {
                    row.key = row.lanes.len();
                }
            }
        }
        entries[at] = row;
        at
    }

    fn describe_lanes(layout: &Value<'_>, lanes: &mut Vec<Lane>, entries: &mut Vec<Row>) {
        match layout {
            Value::Collection(container, item) => {
                let child = Child::Entry(describe(*container, item, entries));
                lanes.push(Lane::Rows(*container != Container::Sequence, child));
            }
            Value::Boxed(_) => {
                let entry = entries.len();
                entries.push(Row {
                    lanes: vec![Lane::Boxed(Child::Entry(entry))],
                    key: 0,
                });
                lanes.push(Lane::Boxed(Child::Entry(entry)));
            }
            Value::Tuple(items) => {
                for item in items {
                    describe_lanes(item, lanes, entries);
                }
            }
            Value::Record(fields) => {
                for (_, item) in fields {
                    describe_lanes(item, lanes, entries);
                }
            }
            Value::Option(item) => {
                lanes.push(Lane::Word);
                describe_lanes(item, lanes, entries);
            }
            Value::Result(cases) => {
                lanes.push(Lane::Word);
                for case in cases.iter() {
                    describe_lanes(case, lanes, entries);
                }
            }
            Value::Typed(_, layout) => describe_lanes(layout, lanes, entries),
            Value::Array(extents, storage) => {
                describe_lanes(storage.stored(), lanes, entries);
                if extents.len() > 1 {
                    lanes.extend(extents.iter().map(|_| Lane::Word));
                }
            }
            // An argument with a variant is refused before it is read.
            layout => layout.lanes(&mut |kind| {
                lanes.push(match kind {
                    Some(Kind::Scalar(wire::Kind::String)) => Lane::Text,
                    Some(Kind::Bytes | Kind::Key) => Lane::Bytes,
                    Some(Kind::Scalar(wire::Kind::F32)) => Lane::F32,
                    Some(Kind::Scalar(wire::Kind::F64)) => Lane::F64,
                    Some(Kind::Rows(container, key, value)) => {
                        let child = Child::Small(schema(key, value) as usize);
                        Lane::Rows(container != Container::Sequence, child)
                    }
                    Some(kind) if kind.is_span() => Lane::Span,
                    _ => Lane::Word,
                });
            }),
        }
    }

    const BIAS: usize = 1 << 20;

    /// Append a number in groups of seven bits. One copy, because every launcher
    /// with collections has it.
    #[inline(never)]
    fn push(text: &mut String, value: usize, groups: usize) -> Option<()> {
        text.extend((0..groups).map(|i| char::from((value >> (7 * i) & 127) as u8)));
        (value >> (7 * groups) == 0).then_some(())
    }

    /// The descriptor and the offset of each entry. Its bytes are ASCII, so it
    /// can be a text constant. `None` if a number does not fit.
    pub fn encode(entries: &mut [Row]) -> Option<(String, Vec<usize>)> {
        let flags = share(entries);
        let mut offsets = Vec::with_capacity(entries.len());
        let mut size = 0;
        for row in &*entries {
            offsets.push(size);
            size += 4 + row.lanes.len() * 6;
        }
        let mut text = String::with_capacity(size);
        for ((Row { lanes, key }, &start), mut flags) in entries.iter().zip(&offsets).zip(flags) {
            push(&mut text, lanes.len(), 2)?;
            push(&mut text, lanes.iter().map(|lane| lane.words()).sum(), 2)?;
            let mut at = 0;
            for (index, lane) in lanes.iter().enumerate() {
                let continues = if index + 1 < *key { CONTINUES } else { 0 };
                let kind = lane.kind() | continues | std::mem::take(&mut flags);
                push(&mut text, kind, 1)?;
                push(&mut text, at, 2)?;
                push(
                    &mut text,
                    match lane {
                        Lane::Rows(_, child) | Lane::Shared(_, child) | Lane::Boxed(child) => {
                            match child {
                                Child::Small(schema) => *schema,
                                Child::Entry(entry) => {
                                    (BIAS + offsets[*entry]).checked_sub(start)?
                                }
                            }
                        }
                        _ => 0,
                    },
                    3,
                )?;
                at += lane.words();
            }
        }
        Some((text, offsets))
    }
}
