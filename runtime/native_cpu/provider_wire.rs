//! Versioned payload of the ordered provider launcher. Integers are little endian.
#![allow(dead_code)] // The compiler writes this payload; the launcher reads it.
use super::wire::Cursor;

pub(crate) const STDOUT: u8 = 1;
pub(crate) const STDERR: u8 = 2;

pub(crate) type Diagnostic<'a> = (&'a str, &'a str);

pub(crate) struct Site<'a> {
    pub(crate) channel: u8,
    pub(crate) modeled: bool,
    pub(crate) failure: usize,
    pub(crate) errors: [Diagnostic<'a>; 3],
}

pub(crate) struct Provider<'a> {
    pub(crate) unit: bool,
    pub(crate) returns_result: bool,
    pub(crate) allowed: u8,
    pub(crate) preflight: [Diagnostic<'a>; 4],
    pub(crate) entry_errors: [Diagnostic<'a>; 3],
    pub(crate) literals: Vec<&'a str>,
    pub(crate) sites: Vec<Option<Site<'a>>>,
}

fn diagnostic<'a>(cursor: &mut Cursor<'a>) -> Option<Diagnostic<'a>> {
    let pair = (cursor.text()?, cursor.text()?);
    (pair.0.is_empty() == pair.1.is_empty()).then_some(pair)
}

fn errors<'a>(cursor: &mut Cursor<'a>) -> Option<[Diagnostic<'a>; 3]> {
    Some([
        diagnostic(cursor)?,
        diagnostic(cursor)?,
        diagnostic(cursor)?,
    ])
}

impl<'a> Provider<'a> {
    pub(crate) fn decode(bytes: &'a [u8], slots: usize, failure_sites: usize) -> Option<Self> {
        let mut cursor = Cursor(bytes);
        let layout = cursor.byte()?;
        let allowed = cursor.byte()?;
        if layout > 3 || allowed > STDOUT | STDERR {
            return None;
        }
        let preflight = [
            diagnostic(&mut cursor)?,
            diagnostic(&mut cursor)?,
            diagnostic(&mut cursor)?,
            diagnostic(&mut cursor)?,
        ];
        let entry_errors = errors(&mut cursor)?;
        let count = cursor.number()?;
        let mut literals = Vec::new();
        for _ in 0..count {
            literals.push(cursor.text()?);
        }
        let mut sites = Vec::new();
        for _ in 1..slots {
            let tag = cursor.byte()?;
            sites.push(match tag {
                0 => None,
                1..=3 => {
                    let failure = cursor.number()?;
                    if failure >= failure_sites {
                        return None;
                    }
                    Some(Site {
                        channel: if tag == 3 { STDERR } else { STDOUT },
                        modeled: tag != 1,
                        failure,
                        errors: errors(&mut cursor)?,
                    })
                }
                _ => return None,
            });
        }
        cursor.0.is_empty().then_some(Self {
            unit: layout & 1 != 0,
            returns_result: layout & 2 != 0,
            allowed,
            preflight,
            entry_errors,
            literals,
            sites,
        })
    }
}
