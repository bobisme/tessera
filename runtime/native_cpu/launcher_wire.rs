//! Read-only metadata shared by the compiler and the standalone launcher.
#![allow(dead_code)] // Each side uses a different half of this module.

pub const MAGIC: &[u8; 8] = b"TSLAUN01";
pub const MAX_METADATA_BYTES: usize = 4 * 1024 * 1024;

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Kind {
    I64 = 1,
    F32 = 2,
    F64 = 3,
    Bool = 4,
}

impl Kind {
    pub fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            1 => Self::I64,
            2 => Self::F32,
            3 => Self::F64,
            4 => Self::Bool,
            _ => return None,
        })
    }

    pub fn stock_name(self) -> &'static str {
        match self {
            Self::I64 => "Int",
            Self::F32 => "F32",
            Self::F64 => "Real",
            Self::Bool => "Bool",
        }
    }
}

pub struct Metadata<'a> {
    pub params: &'a [u8],
    pub result: Kind,
    pub slots: usize,
    pub message_prefix: &'a str,
    pub declaration: &'a str,
    site_count: usize,
    sites: &'a [u8],
}

impl<'a> Metadata<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() > MAX_METADATA_BYTES {
            return None;
        }
        let mut cursor = Cursor(bytes.strip_prefix(MAGIC)?);
        let param_count = cursor.number()?;
        let slots = cursor.number()?;
        let site_count = cursor.number()?;
        let result = Kind::decode(cursor.take(1)?[0])?;
        let params = cursor.take(param_count)?;
        if params.iter().any(|&tag| Kind::decode(tag).is_none()) || slots == 0 {
            return None;
        }
        let message_prefix = cursor.text()?;
        let declaration = cursor.text()?;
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
            params,
            result,
            slots,
            message_prefix,
            declaration,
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
}

pub struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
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
