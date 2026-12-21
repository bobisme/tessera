//! Private payload of an array launcher metadata object.
#![allow(dead_code)]
use super::wire::{Cursor, Kind};

pub const MAGIC: &[u8; 8] = b"TSLAUN02";
pub const DETAIL: &str = "\u{1f}native-launch-detail\u{1f}";

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Action {
    Input = 1,
    Scalar = 2,
    Sum = 3,
    LengthF32 = 4,
    Pointwise = 5,
    Filter = 6,
    Alias = 7,
    Matmul = 8,
    SwapAxes = 9,
}

impl Action {
    fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            1 => Self::Input,
            2 => Self::Scalar,
            3 => Self::Sum,
            4 => Self::LengthF32,
            5 => Self::Pointwise,
            6 => Self::Filter,
            7 => Self::Alias,
            8 => Self::Matmul,
            9 => Self::SwapAxes,
            _ => return None,
        })
    }
}

pub struct Diagnostic<'a> {
    pub operation: &'a str,
    pub before: &'a str,
    pub after: &'a str,
    pub declaration: &'a str,
    pub call: &'a str,
    pub related: &'a str,
}

impl<'a> Diagnostic<'a> {
    fn decode(cursor: &mut Cursor<'a>) -> Option<Self> {
        Some(Self {
            operation: cursor.text()?,
            before: cursor.text()?,
            after: cursor.text()?,
            declaration: cursor.text()?,
            call: cursor.text()?,
            related: cursor.text()?,
        })
    }
}

pub enum Extent {
    Fixed(usize),
    Axis(usize, usize),
}

impl Extent {
    fn decode(cursor: &mut Cursor<'_>) -> Option<Self> {
        match cursor.byte()? {
            0 => Some(Self::Fixed(cursor.wide()?)),
            1 => Some(Self::Axis(cursor.number()?, usize::from(cursor.byte()?))),
            _ => None,
        }
    }
}

pub struct Guard<'a> {
    pub left: Extent,
    pub right: Extent,
    pub detail: &'a str,
    pub diagnostic: Diagnostic<'a>,
}

pub struct Stage<'a> {
    pub action: Action,
    /// Input or source slot for admissions/aliases, kernel ID otherwise.
    pub index: usize,
    pub operands: Vec<usize>,
    pub axes: Option<[usize; 2]>,
    pub arithmetic: Vec<(usize, Diagnostic<'a>)>,
    pub shape_error: Option<Diagnostic<'a>>,
}

pub struct Boundary<'a> {
    pub guards: Vec<Guard<'a>>,
    pub stage: Option<Stage<'a>>,
}

pub struct Array<'a> {
    pub element: Kind,
    pub vector: bool,
    pub vector_len: Option<usize>,
    pub result: usize,
    pub label: &'a str,
    pub limit_message: &'a str,
    pub limit_json: &'a str,
    pub shape_error: Diagnostic<'a>,
    pub input_error: Diagnostic<'a>,
    pub inputs: Vec<Vec<&'a str>>,
    pub boundaries: Vec<Boundary<'a>>,
}

impl<'a> Array<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let mut cursor = Cursor(bytes.strip_prefix(MAGIC)?);
        let element = Kind::decode(cursor.byte()?)?;
        let (vector, vector_len) = match cursor.byte()? {
            0 => (false, None),
            1 => (true, None),
            2 => (true, Some(cursor.wide()?)),
            _ => return None,
        };
        let result = cursor.number()?;
        let label = cursor.text()?;
        let limit_message = cursor.text()?;
        let limit_json = cursor.text()?;
        let shape_error = Diagnostic::decode(&mut cursor)?;
        let input_error = Diagnostic::decode(&mut cursor)?;
        let input_count = cursor.number()?;
        if input_count == 0 || input_count > 64 {
            return None;
        }
        let inputs = (0..input_count)
            .map(|_| {
                let rank = cursor.byte()?;
                if rank > 8 {
                    return None;
                }
                (0..rank).map(|_| cursor.text()).collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?;
        let count = cursor.number()?;
        if count == 0 || result >= count || count > cursor.0.len() {
            return None;
        }
        let mut boundaries = Vec::new();
        boundaries.try_reserve_exact(count).ok()?;
        for index in 0..count {
            let guards = cursor.number()?;
            if guards > cursor.0.len() {
                return None;
            }
            let mut checks = Vec::new();
            checks.try_reserve_exact(guards).ok()?;
            for _ in 0..guards {
                checks.push(Guard {
                    left: Extent::decode(&mut cursor)?,
                    right: Extent::decode(&mut cursor)?,
                    detail: cursor.text()?,
                    diagnostic: Diagnostic::decode(&mut cursor)?,
                });
            }
            let stage = if index + 1 == count {
                None
            } else {
                let action = Action::decode(cursor.byte()?)?;
                let index = cursor.number()?;
                let operands = cursor.byte()?;
                if operands > 2 {
                    return None;
                }
                let operands = (0..operands)
                    .map(|_| cursor.number())
                    .collect::<Option<Vec<_>>>()?;
                let axes = if matches!(action, Action::SwapAxes) {
                    Some([usize::from(cursor.byte()?), usize::from(cursor.byte()?)])
                } else {
                    None
                };
                let count = cursor.byte()?;
                if count > 2 {
                    return None;
                }
                let arithmetic = (0..count)
                    .map(|_| Some((cursor.number()?, Diagnostic::decode(&mut cursor)?)))
                    .collect::<Option<Vec<_>>>()?;
                let shape_error = match cursor.byte()? {
                    0 => None,
                    1 => Some(Diagnostic::decode(&mut cursor)?),
                    _ => return None,
                };
                Some(Stage {
                    action,
                    index,
                    operands,
                    axes,
                    arithmetic,
                    shape_error,
                })
            };
            boundaries.push(Boundary {
                guards: checks,
                stage,
            });
        }
        if !cursor.0.is_empty() {
            return None;
        }
        Some(Self {
            element,
            vector,
            vector_len,
            result,
            label,
            limit_message,
            limit_json,
            shape_error,
            input_error,
            inputs,
            boundaries,
        })
    }
}
