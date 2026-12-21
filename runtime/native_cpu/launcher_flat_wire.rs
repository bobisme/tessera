//! Versioned metadata for the standalone flat collection entry.
#![allow(dead_code)]

use super::wire::{self, Cursor};

pub const MAGIC: &[u8; 8] = b"TSLAUNF1";
pub const FEATURE: &str = "flat-collections";

#[derive(Clone, Copy)]
pub enum Kind {
    Scalar(wire::Kind),
    Sequence,
    Pairs,
    Map,
    Set,
    OptionalInt,
}

impl Kind {
    pub const STRING: Self = Self::Scalar(wire::Kind::String);

    pub fn tag(self) -> u8 {
        match self {
            Self::Scalar(kind) => kind as u8,
            Self::Sequence => 6,
            Self::Pairs => 7,
            Self::Map => 8,
            Self::Set => 9,
            Self::OptionalInt => 10,
        }
    }

    fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            6 => Self::Sequence,
            7 => Self::Pairs,
            8 => Self::Map,
            9 => Self::Set,
            10 => Self::OptionalInt,
            _ => Self::Scalar(wire::Kind::decode(tag)?),
        })
    }

    pub fn stock_name(self) -> &'static str {
        match self {
            Self::Scalar(kind) => kind.stock_name(),
            Self::Sequence => "Seq Int",
            Self::Pairs => "Seq (Int, Int)",
            Self::Map => "Map Int Int",
            Self::Set => "Set Int",
            Self::OptionalInt => "Option Int",
        }
    }

    pub fn requires_json(self) -> bool {
        !matches!(self, Self::Scalar(kind) if !matches!(kind, wire::Kind::String))
    }

    pub fn pairs(self) -> bool {
        matches!(self, Self::Pairs | Self::Map)
    }
}

pub struct Metadata<'a> {
    params: &'a [u8],
    pub result: Kind,
    pub message_prefix: &'a str,
    pub declaration: &'a str,
    pub memory_refusal: Option<(&'a str, &'a str)>,
    site_count: usize,
    sites: &'a [u8],
}

pub struct Site<'a> {
    pub index: bool,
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
        let result = Kind::decode(cursor.byte()?)?;
        let params = cursor.take(param_count)?;
        if params
            .iter()
            .any(|&tag| matches!(Kind::decode(tag), None | Some(Kind::OptionalInt)))
        {
            return None;
        }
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
    let index = match cursor.byte()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let message = cursor.text()?;
    let json = cursor.text()?;
    (!json.is_empty()).then_some(Site {
        index,
        message,
        json,
    })
}
