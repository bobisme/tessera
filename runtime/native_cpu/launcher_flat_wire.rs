//! Versioned metadata for the standalone flat collection entry.
#![allow(dead_code)]

use super::wire::{self, Cursor};
use std::borrow::Cow;

pub const MAGIC: &[u8; 8] = b"TSLAUNF1";
pub const FEATURE: &str = "flat-collections";
/// Structured layouts and two-lane diagnostics, which launchers that
/// advertise only [`FEATURE`] cannot decode.
pub const STRUCTURED_FEATURE: &str = "flat-structured";
/// Rune, every table, and sequences with Rune or String fields. Launchers
/// without this feature reject their tags, and String fields of a structured
/// result.
pub const TEXT_FEATURE: &str = "flat-text";
/// Result tag of a value described by a trailing layout.
pub const STRUCTURED: u8 = 11;
pub const MAX_FIELDS: usize = 64;
const OPTION: u8 = 12;
const TUPLE: u8 = 13;
const RUNE: u8 = 14;
/// Set in the tag of [`Kind::Rows`] only.
const ROWS: u8 = 0x40;
const UNNAMED: u8 = 0;
const RECORD: u8 = 1;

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
    /// `buffer<rows>`: a table, or a sequence with a Rune or String field.
    Rows(Container, RowField, Option<RowField>),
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
        !matches!(self, Self::Scalar(_) | Self::OptionalInt | Self::Rune)
    }

    /// Whether only a launcher with [`TEXT_FEATURE`] decodes this tag.
    fn needs_text(self) -> bool {
        matches!(self, Self::Rune | Self::Rows(..))
    }

    pub fn words(self) -> usize {
        match self {
            Self::Scalar(kind) if !matches!(kind, wire::Kind::String) => 1,
            Self::Rune => 1,
            _ => 2,
        }
    }

    pub fn pairs(self) -> bool {
        matches!(self, Self::Pairs)
    }
}

/// One published field. Its leaves are scalars, Strings or flat collections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Leaf(Kind),
    /// A tag word (0 for None, 1 for Some), then the payload words. An
    /// absent span payload is an empty owner.
    Option(Kind),
    Tuple(Vec<Kind>),
}

impl Value {
    pub fn leaves(&self) -> &[Kind] {
        match self {
            Self::Leaf(kind) | Self::Option(kind) => std::slice::from_ref(kind),
            Self::Tuple(kinds) => kinds,
        }
    }

    pub fn words(&self) -> usize {
        usize::from(matches!(self, Self::Option(_)))
            + self.leaves().iter().map(|kind| kind.words()).sum::<usize>()
    }

    pub fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Leaf(kind) => bytes.push(kind.tag()),
            Self::Option(kind) => bytes.extend([OPTION, kind.tag()]),
            Self::Tuple(kinds) => {
                bytes.push(TUPLE);
                bytes.extend((kinds.len() as u32).to_le_bytes());
                bytes.extend(kinds.iter().map(|kind| kind.tag()));
            }
        }
    }

    fn decode(cursor: &mut Cursor<'_>) -> Option<Self> {
        let leaf = |tag| Kind::decode(tag).filter(|kind| kind.is_leaf());
        Some(match cursor.byte()? {
            OPTION => Self::Option(leaf(cursor.byte()?)?),
            TUPLE => {
                let count = cursor.number()?;
                if !(1..=MAX_FIELDS).contains(&count) {
                    return None;
                }
                Self::Tuple(
                    cursor
                        .take(count)?
                        .iter()
                        .map(|&tag| leaf(tag))
                        .collect::<Option<_>>()?,
                )
            }
            tag => Self::Leaf(leaf(tag)?),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output<'a> {
    /// One leaf or Option Int, encoded by its tag alone.
    Single(Kind),
    Unnamed(Value),
    /// Source-ordered fields of a named record.
    Record(Vec<(&'a str, Value)>),
}

impl<'a> Output<'a> {
    pub fn tag(&self) -> u8 {
        match self {
            Self::Single(kind) => kind.tag(),
            _ => STRUCTURED,
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &Value> {
        let (one, fields) = match self {
            Self::Single(_) => (None, &[][..]),
            Self::Unnamed(value) => (Some(value), &[][..]),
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
            UNNAMED => match Value::decode(cursor)? {
                // These have a tag of their own.
                Value::Leaf(_) | Value::Option(Kind::Scalar(wire::Kind::I64)) => None,
                value => Some(Self::Unnamed(value)),
            },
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
    params: &'a [u8],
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
}

impl Detail {
    fn decode(tag: u8) -> Option<Self> {
        [Self::Static, Self::Index, Self::Slice, Self::Filter]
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
            (Self::Slice, &[offset]) if (offset as i64) < 0 => Some(endpoint(offset as i64)),
            (Self::Slice, &[start, end]) => Some(format!("slice {start}..{end} is out of bounds")),
            (Self::Filter, &[mask, items]) => {
                Some(format!("filter mask has length {mask}; expected {items}"))
            }
            _ => None,
        }
    }
}

pub struct Site<'a> {
    pub detail: Detail,
    pub message: &'a str,
    pub json: &'a str,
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
        let params = cursor.take(param_count)?;
        if params
            .iter()
            .any(|&tag| matches!(Kind::decode(tag), None | Some(Kind::OptionalInt)))
        {
            return None;
        }
        let result = if result == STRUCTURED {
            Output::decode_layout(&mut cursor)?
        } else {
            Output::Single(Kind::decode(result)?)
        };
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
            read_site(&mut cursor)?;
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

    pub fn params(&self) -> impl ExactSizeIterator<Item = Kind> + '_ {
        self.params
            .iter()
            .map(|&tag| Kind::decode(tag).expect("validated flat kind"))
    }

    /// Whether an older launcher would reject this metadata.
    pub fn needs_text(&self) -> bool {
        self.params().any(Kind::needs_text)
            || match &self.result {
                Output::Single(kind) => kind.needs_text(),
                output => output
                    .values()
                    .flat_map(Value::leaves)
                    .any(|&kind| kind.needs_text() || kind == Kind::STRING),
            }
    }

    pub fn site(&self, index: usize) -> Option<Site<'a>> {
        if index >= self.site_count {
            return None;
        }
        let mut cursor = Cursor(self.sites);
        for _ in 0..index {
            read_site(&mut cursor)?;
        }
        read_site(&mut cursor)
    }
}

fn read_site<'a>(cursor: &mut Cursor<'a>) -> Option<Site<'a>> {
    let detail = Detail::decode(cursor.byte()?)?;
    let message = cursor.text()?;
    let json = cursor.text()?;
    (!json.is_empty()).then_some(Site {
        detail,
        message,
        json,
    })
}
