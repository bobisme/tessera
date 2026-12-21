//! Versioned payload of the ordered provider launcher. Integers are little endian.
#![allow(dead_code)] // The compiler writes this payload; the launcher reads it.
use super::wire::{Cursor, Kind};

pub(crate) const STDOUT: u8 = 1;
pub(crate) const STDERR: u8 = 2;
pub(crate) const FIELD_LAYOUT: u8 = 4;
pub(crate) const UNIT_FIELD: u8 = 0;

pub(crate) type Diagnostic<'a> = (&'a str, &'a str);

pub(crate) struct Site<'a> {
    pub(crate) channel: u8,
    pub(crate) modeled: bool,
    pub(crate) failure: usize,
    pub(crate) errors: [Diagnostic<'a>; 3],
}

pub(crate) struct Provider<'a> {
    pub(crate) result: ResultLayout<'a>,
    pub(crate) allowed: u8,
    pub(crate) preflight: [Diagnostic<'a>; 4],
    pub(crate) entry_errors: [Diagnostic<'a>; 3],
    pub(crate) literals: Vec<&'a str>,
    pub(crate) sites: Vec<Option<Site<'a>>>,
}

pub(crate) struct Field<'a> {
    pub(crate) name: &'a str,
    pub(crate) kind: Option<Kind>, // Unit occupies no ABI word.
}

pub(crate) enum ResultLayout<'a> {
    Scalar { unit: bool, returns_result: bool },
    Fields(Vec<Field<'a>>),
}

impl ResultLayout<'_> {
    pub(crate) fn words(&self) -> usize {
        match self {
            Self::Scalar {
                unit,
                returns_result,
            } => usize::from(!unit) + 2 * usize::from(*returns_result),
            Self::Fields(fields) => fields.iter().filter(|field| field.kind.is_some()).count(),
        }
    }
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
        let result = match cursor.byte()? {
            tag @ 0..=3 => ResultLayout::Scalar {
                unit: tag & 1 != 0,
                returns_result: tag & 2 != 0,
            },
            FIELD_LAYOUT => {
                let count = cursor.number()?;
                if count == 0 {
                    return None;
                }
                let mut fields = Vec::new();
                for _ in 0..count {
                    let name = cursor.text()?;
                    if name.is_empty() {
                        return None;
                    }
                    let kind = match cursor.byte()? {
                        UNIT_FIELD => None,
                        tag => match Kind::decode(tag)? {
                            Kind::String => return None,
                            primitive => Some(primitive),
                        },
                    };
                    fields.push(Field { name, kind });
                }
                ResultLayout::Fields(fields)
            }
            _ => return None,
        };
        let allowed = cursor.byte()?;
        if allowed > STDOUT | STDERR {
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
            result,
            allowed,
            preflight,
            entry_errors,
            literals,
            sites,
        })
    }
}
