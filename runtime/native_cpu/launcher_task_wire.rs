//! Versioned metadata for effect-free native task applications.
use super::plan::Group;
use super::wire::{Cursor, MAX_METADATA_BYTES};

pub(crate) const MAGIC: &[u8; 8] = b"TSLAUK01";
#[allow(dead_code)] // Distribution/compiler feature identifier.
pub(crate) const FEATURE: &str = "task-continuations";

pub(crate) struct Metadata<'a> {
    pub(crate) program: Group,
    pub(crate) literals: Vec<String>,
    pub(crate) declaration: &'a str,
    pub(crate) sites: Vec<(&'a str, &'a str)>,
}

fn group(cursor: &mut Cursor<'_>, kernels: usize, depth: usize) -> Option<Group> {
    if depth == 64 {
        return None;
    }
    let tag = cursor.byte()?;
    let entry = cursor.number()?;
    if entry >= kernels {
        return None;
    }
    Some(match tag {
        0 => {
            let limit = cursor.number()?;
            if !(1..=256).contains(&limit) {
                return None;
            }
            Group::Map {
                kernel: entry,
                limit,
            }
        }
        1 => Group::Both {
            literal: entry,
            other: Box::new(group(cursor, kernels, depth + 1)?),
        },
        _ => return None,
    })
}

impl<'a> Metadata<'a> {
    pub(crate) fn decode(bytes: &'a [u8], kernels: usize) -> Option<Self> {
        if bytes.len() > MAX_METADATA_BYTES || !(1..=MAX_METADATA_BYTES).contains(&kernels) {
            return None;
        }
        let mut cursor = Cursor(bytes.strip_prefix(MAGIC)?);
        let declaration = cursor.text()?;
        let literal_count = cursor.number()?;
        if literal_count > cursor.0.len() / 4 {
            return None;
        }
        let literals = (0..literal_count)
            .map(|_| cursor.text().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        let site_count = cursor.number()?;
        if site_count > cursor.0.len() / 8 {
            return None;
        }
        let sites = (0..site_count)
            .map(|_| Some((cursor.text()?, cursor.text()?)))
            .collect::<Option<Vec<_>>>()?;
        let program = match cursor.byte()? {
            0 => group(&mut cursor, kernels, 0)?,
            _ => return None,
        };
        cursor.0.is_empty().then_some(Self {
            program,
            literals,
            declaration,
            sites,
        })
    }
}
