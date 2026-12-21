//! Versioned metadata for effect-free native task applications.
use super::plan::{Group, OwnerAction, Program};
use super::wire::{Cursor, MAX_METADATA_BYTES};

pub(crate) const MAGIC: &[u8; 8] = b"TSLAUK01";
#[allow(dead_code)] // Distribution/compiler feature identifier.
pub(crate) const FEATURE: &str = "task-continuations";

pub(crate) struct Metadata<'a> {
    pub(crate) program: Program,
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

fn scope(cursor: &mut Cursor<'_>, kernels: usize) -> Option<Program> {
    let result = cursor.number()?;
    let single_yielding_child = match cursor.byte()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let count = cursor.number()?;
    if count > cursor.0.len() / 5 {
        return None;
    }
    let mut actions = Vec::with_capacity(count);
    let mut live = Vec::new();
    let mut joins = 0;
    for _ in 0..count {
        let tag = cursor.byte()?;
        let word = cursor.number()?;
        actions.push(match tag {
            0 if word < kernels && live.len() < 256 => {
                live.push(true);
                OwnerAction::Spawn(word)
            }
            1 if word == 0 => OwnerAction::Yield,
            2 if live.get(word) == Some(&true) => OwnerAction::Cancel(word),
            3 if live.get(word) == Some(&true) => {
                live[word] = false;
                joins += 1;
                OwnerAction::Join(word)
            }
            _ => return None,
        });
    }
    (result < joins && (!single_yielding_child || live.len() == 1)).then_some(Program::Scope {
        actions,
        result,
        single_yielding_child,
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
            0 => Program::Group(group(&mut cursor, kernels, 0)?),
            1 => scope(&mut cursor, kernels)?,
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
