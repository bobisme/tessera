//! Read-only metadata shared by the compiler and the standalone launcher.
#![allow(dead_code)] // Each side uses a different half of this module.

/// What an Int reports in a native build instead of an overflow. An index can
/// follow. `native_failure.rs` has the same text for stock builds.
pub const INT_LIMIT: &str =
    "this Int needs more than 64 bits, the limit of native builds; tessera run has no such limit";

pub const MAGIC: &[u8; 8] = b"TSLAUN01";
pub const TEXT_MAGIC: &[u8; 8] = b"TSLAUNT1";
pub const SNAPSHOT_MAGIC: &[u8; 8] = b"TSLAUNS1";
/// The payloads of `provider_wire` and then of `launcher_flat_wire`.
pub const PROVIDER_MAGIC: &[u8; 8] = b"TSLAUNE2";
/// The same, for a program that handles signals.
pub const STOP_MAGIC: &[u8; 8] = b"TSLAUNG2";
/// Advertised by launchers that have [`Form::FlatStop`].
pub const STOP_FEATURE: &str = "launcher-signals-v1";
pub const ARRAY_MAGIC: &[u8; 8] = b"TSLAUN02";
pub const FLAT_MAGIC: &[u8; 8] = b"TSLAUNF1";
/// The words of a benchmark (`launcher_bench.rs`).
pub const BENCH_MAGIC: &[u8; 8] = b"TSLAUNB1";
/// Warnings of the compiler, and then the metadata of any form. A program
/// without warnings has none of this.
pub const WARNED_MAGIC: &[u8; 8] = b"TSLAUNW1";
/// Advertised by launchers that print such warnings.
pub const WARNINGS_FEATURE: &str = "launcher-warnings-v1";
pub const MAX_METADATA_BYTES: usize = 4 * 1024 * 1024;
/// Advertised by launchers that run only the form that a program names.
pub const PARTS_FEATURE: &str = "launcher-parts-v1";
/// What a program names of its launcher: the signed 32-bit distance from this
/// constant to the form that its metadata needs, or 0. Nothing else in a
/// launcher refers to a form, so a linker leaves the others out.
pub const PARTS: &str = "tessera_launcher_parts_v1";

/// The part of a launcher that decodes one kind of metadata and runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Scalar,
    Arrays,
    /// Texts, records and collections, and everything with a provider.
    Flat,
    /// A provider program with something to finish or release when a signal
    /// comes. Only the provider launchers have this.
    FlatStop,
    /// Times a function. Only the launcher without a provider has this.
    Bench,
}

impl Form {
    /// The forms of every launcher.
    pub const ALL: [Self; 3] = [Self::Scalar, Self::Arrays, Self::Flat];

    /// The form that metadata needs. The compiler names it and the launcher
    /// checks it, both with this function.
    pub fn of(metadata: &[u8]) -> Option<Self> {
        let (_, metadata) = split_warnings(metadata)?;
        Some(match metadata.first_chunk()? {
            MAGIC | TEXT_MAGIC | SNAPSHOT_MAGIC => Self::Scalar,
            ARRAY_MAGIC => Self::Arrays,
            FLAT_MAGIC | PROVIDER_MAGIC => Self::Flat,
            STOP_MAGIC => Self::FlatStop,
            BENCH_MAGIC => Self::Bench,
            _ => return None,
        })
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Scalar => "tessera_launcher_form_scalar_v1",
            Self::Arrays => "tessera_launcher_form_arrays_v1",
            Self::Flat => "tessera_launcher_form_flat_v1",
            Self::FlatStop => "tessera_launcher_form_flat_stop_v1",
            Self::Bench => "tessera_launcher_form_bench_v1",
        }
    }

    /// The eight bytes before a form's code. They tell a launcher that the
    /// place it was given is this form.
    pub const fn tag(self) -> u64 {
        u64::from_le_bytes(*match self {
            Self::Scalar => b"TSFORMS1",
            Self::Arrays => b"TSFORMA1",
            Self::Flat => b"TSFORMF1",
            Self::FlatStop => b"TSFORMG1",
            Self::Bench => b"TSFORMB1",
        })
    }
}
/// Advertised by a launcher that compares the items of an array argument with
/// the bounds of their type: a ranked input of `TSLAUN02`, and an array of a
/// flat layout.
pub const BOUNDS_FEATURE: &str = "array-bounds";
/// The first and the last Int of a type such as `Int[0..9]`.
pub type Bounds = (i64, i64);

pub fn encode_bounds(bytes: &mut Vec<u8>, (min, max): Bounds) {
    bytes.extend(min.to_le_bytes());
    bytes.extend(max.to_le_bytes());
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    I64 = 1,
    F32 = 2,
    F64 = 3,
    Bool = 4,
    String = 5,
}

impl Kind {
    pub fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            1 => Self::I64,
            2 => Self::F32,
            3 => Self::F64,
            4 => Self::Bool,
            5 => Self::String,
            _ => return None,
        })
    }

    pub fn stock_name(self) -> &'static str {
        match self {
            Self::I64 => "Int",
            Self::F32 => "F32",
            Self::F64 => "F64",
            Self::Bool => "Bool",
            Self::String => "String",
        }
    }
}

pub struct Metadata<'a> {
    pub text: bool,
    pub params: &'a [u8],
    pub result: Kind,
    pub slots: usize,
    pub message_prefix: &'a str,
    pub declaration: &'a str,
    pub memory_refusal: Option<(&'a str, &'a str)>,
    pub snapshot_map: Option<&'a str>,
    site_count: usize,
    sites: &'a [u8],
}

impl<'a> Metadata<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() > MAX_METADATA_BYTES {
            return None;
        }
        let (text, snapshots, payload) = if let Some(payload) = bytes.strip_prefix(TEXT_MAGIC) {
            (true, false, payload)
        } else if let Some(payload) = bytes.strip_prefix(SNAPSHOT_MAGIC) {
            (false, true, payload)
        } else {
            (false, false, bytes.strip_prefix(MAGIC)?)
        };
        let mut cursor = Cursor(payload);
        let param_count = cursor.number()?;
        let slots = cursor.number()?;
        let site_count = cursor.number()?;
        let result = Kind::decode(cursor.take(1)?[0])?;
        let params = cursor.take(param_count)?;
        if params.iter().any(|&tag| Kind::decode(tag).is_none()) || slots == 0 {
            return None;
        }
        let has_text = matches!(result, Kind::String) || params.contains(&(Kind::String as u8));
        if has_text != text {
            return None;
        }
        let message_prefix = cursor.text()?;
        let declaration = cursor.text()?;
        let memory_refusal = if text {
            let message = cursor.text()?;
            let json = cursor.text()?;
            match (message.is_empty(), json.is_empty()) {
                (true, true) => None,
                (false, false) => Some((message, json)),
                _ => return None,
            }
        } else {
            None
        };
        let snapshot_map = if snapshots {
            Some(cursor.text()?)
        } else {
            None
        };
        let sites = cursor.0;
        for _ in 0..site_count {
            cursor.text()?;
            if cursor.text()?.is_empty() {
                return None;
            }
        }
        if !cursor.0.is_empty() {
            return None;
        }
        Some(Self {
            text,
            params,
            result,
            slots,
            message_prefix,
            declaration,
            memory_refusal,
            snapshot_map,
            site_count,
            sites,
        })
    }

    pub fn site(&self, index: usize) -> Option<(&'a str, &'a str)> {
        if index >= self.site_count {
            return None;
        }
        let mut cursor = Cursor(self.sites);
        for _ in 0..index {
            cursor.text()?;
            cursor.text()?;
        }
        Some((cursor.text()?, cursor.text()?))
    }

    pub fn site_count(&self) -> usize {
        self.site_count
    }
}

/// Put warnings, one on each line, before the metadata of a form.
pub fn join_warnings(warnings: &str, metadata: &[u8]) -> Vec<u8> {
    let length = u32::try_from(warnings.len()).expect("bounded warnings");
    [
        WARNED_MAGIC,
        &length.to_le_bytes()[..],
        warnings.as_bytes(),
        metadata,
    ]
    .concat()
}

/// The warnings, if any, and the metadata of the form.
pub fn split_warnings(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let Some(rest) = bytes.strip_prefix(WARNED_MAGIC) else {
        return Some(("", bytes));
    };
    let mut cursor = Cursor(rest);
    let warnings = cursor.text().filter(|warnings| !warnings.is_empty())?;
    Some((warnings, cursor.0))
}

/// Split a provider entry into its slot count, its provider payload and the
/// flat metadata of its boundary.
pub fn split_provider(bytes: &[u8]) -> Option<(usize, &[u8], &[u8])> {
    if bytes.len() > MAX_METADATA_BYTES {
        return None;
    }
    let payload = bytes.strip_prefix(PROVIDER_MAGIC);
    let mut cursor = Cursor(payload.or_else(|| bytes.strip_prefix(STOP_MAGIC))?);
    let slots = cursor.number().filter(|&slots| slots != 0)?;
    let len = cursor.number()?;
    Some((slots, cursor.take(len)?, cursor.0))
}

/// What a word of a benchmark's values is, or the two words of a buffer.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Word = 0,
    Text = 1,
    Bytes = 2,
    Ints = 3,
    Rows = 4,
}

impl Lane {
    pub fn words(self) -> usize {
        1 + usize::from(self != Self::Word)
    }

    fn decode(tag: u8) -> Option<Self> {
        let all = [Self::Word, Self::Text, Self::Bytes, Self::Ints, Self::Rows];
        all.into_iter().find(|&lane| lane as u8 == tag)
    }
}

/// What a benchmark that fails prints before its failure record: the site, the
/// number of lanes, and the lanes.
pub const BENCH_FAILURE: &str = "benchmark failure";

/// The lanes of the inputs and of the result.
pub fn encode_bench(lanes: &[Vec<Lane>; 2]) -> Vec<u8> {
    let mut bytes = BENCH_MAGIC.to_vec();
    for lanes in lanes {
        bytes.extend((lanes.len() as u32).to_le_bytes());
        bytes.extend(lanes.iter().map(|&lane| lane as u8));
    }
    bytes
}

pub fn decode_bench(bytes: &[u8]) -> Option<[Vec<Lane>; 2]> {
    let mut cursor = Cursor(bytes.strip_prefix(BENCH_MAGIC)?);
    let mut lanes = || {
        let count = cursor.number()?;
        let tags = cursor.take(count)?;
        let lanes: Option<Vec<_>> = tags.iter().map(|&tag| Lane::decode(tag)).collect();
        lanes
    };
    let lanes = [lanes()?, lanes()?];
    cursor.0.is_empty().then_some(lanes)
}

pub struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn bounds(&mut self) -> Option<Bounds> {
        let mut word = || Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?));
        Some((word()?, word()?))
    }

    pub fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(bytes)
    }

    pub fn number(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize)
    }

    pub fn wide(&mut self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(self.take(8)?.try_into().ok()?)).ok()
    }

    pub fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub fn text(&mut self) -> Option<&'a str> {
        let len = self.number()?;
        str::from_utf8(self.take(len)?).ok()
    }
}
