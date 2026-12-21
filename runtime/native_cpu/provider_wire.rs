//! Versioned payload of the ordered provider launcher. Integers are little endian.
#![allow(dead_code)] // The compiler writes this payload; the launcher reads it.
use super::wire::{Cursor, Kind};
use std::fmt;

/// Launcher bindings. Package ceilings cover the streams here and exact read
/// keys separately.
pub(crate) const STDOUT: u8 = 1;
pub(crate) const STDERR: u8 = 2;
pub(crate) const FILES: u8 = 4;
pub(crate) const BINDINGS: usize = 8;

/// Runtime feature required by a payload that starts with `EXTENDED`.
pub(crate) const FILES_FEATURE: &str = "ordered-files-v1";
/// Marks file and stream payloads. A stdio payload keeps the original layout,
/// so launchers that advertise only `ordered-stdio` still accept it; they
/// reject this marker.
pub(crate) const EXTENDED: u8 = 0x80;

/// Original scalar tags: `UNIT_RESULT` and `RETURNS_RESULT` bits.
pub(crate) const UNIT_RESULT: u8 = 1;
pub(crate) const RETURNS_RESULT: u8 = 2;
pub(crate) const FIELD_LAYOUT: u8 = 4;
/// Errors whose complete diagnostics an original payload carries, in order.
pub(crate) const STDIO_ERRORS: [IoError; 3] =
    [IoError::Denied, IoError::BrokenPipe, IoError::Unavailable];

const UNIT: u8 = 0;
const BYTES: u8 = 6;
const CHUNKS: u8 = 7;

/// The production `IOError` cases reachable from the packaged provider and
/// the shared filesystem sources. The compiler checks each case's spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IoError {
    Denied,
    NotFound,
    Unavailable,
    InvalidLimit,
    LimitExceeded,
    InvalidUtf8(usize),
    NoProgress,
    Interrupted,
    CommitDurabilityUnknown,
    BrokenPipe,
    InvalidText,
    DiskFull,
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8(offset) => write!(f, "InvalidUtf8(byteOffset: {offset})"),
            _ => write!(f, "{self:?}"),
        }
    }
}

/// A complete diagnostic as plain text and one JSON object.
pub(crate) type Diagnostic<'a> = (&'a str, &'a str);

/// A diagnostic whose only dynamic part is the modeled I/O error. Case names
/// need no JSON escaping, so the same text completes both forms.
pub(crate) struct Template<'a> {
    pub(crate) message: [&'a str; 2],
    pub(crate) json: [&'a str; 2],
}

impl<'a> Template<'a> {
    const EMPTY: Self = Self {
        message: [""; 2],
        json: [""; 2],
    };

    /// Isolate the I/O error in two renderings of one diagnostic.
    pub(crate) fn split(first: IoError, [found, other]: [Diagnostic<'a>; 2]) -> Option<Self> {
        let name = first.to_string();
        let split = |found: &'a str, other: &str| {
            let at = found
                .bytes()
                .zip(other.bytes())
                .position(|(left, right)| left != right)?;
            Some([found.get(..at)?, found.get(at..)?.strip_prefix(&name)?])
        };
        Some(Self {
            message: split(found.0, other.0)?,
            json: split(found.1, other.1)?,
        })
    }

    pub(crate) fn render(&self, error: IoError) -> (String, String) {
        let fill = |[before, after]: [&str; 2]| format!("{before}{error}{after}");
        (fill(self.message), fill(self.json))
    }
}

/// Provider operations selected by a typed step.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    PrintOrFail = 1,
    Print,
    PrintError,
    WithFile,
    ReadUpTo,
    ReadBytes,
    TryReadBytes,
    StreamFile,
    TakeUpTo,
    CancelStream,
    Length,
}

impl Op {
    fn decode(tag: u8) -> Option<Self> {
        use Op::*;
        [
            PrintOrFail,
            Print,
            PrintError,
            WithFile,
            ReadUpTo,
            ReadBytes,
            TryReadBytes,
            StreamFile,
            TakeUpTo,
            CancelStream,
            Length,
        ]
        .into_iter()
        .find(|&op| op as u8 == tag)
    }

    /// Whether the original stdio payload can describe this operation.
    pub(crate) fn is_stdio(self) -> bool {
        matches!(self, Self::PrintOrFail | Self::Print | Self::PrintError)
    }

    /// Whether a success returns a handle into the invocation's table.
    pub(crate) fn makes_value(self) -> bool {
        matches!(
            self,
            Self::ReadUpTo
                | Self::ReadBytes
                | Self::TryReadBytes
                | Self::StreamFile
                | Self::TakeUpTo
        )
    }

    /// The binding this operation needs, if it can dispatch an effect.
    pub(crate) fn binding(self) -> u8 {
        match self {
            Self::PrintOrFail | Self::Print => STDOUT,
            Self::PrintError => STDERR,
            Self::WithFile
            | Self::ReadUpTo
            | Self::ReadBytes
            | Self::TryReadBytes
            | Self::StreamFile => FILES,
            Self::TakeUpTo | Self::CancelStream | Self::Length => 0,
        }
    }

    /// The capability a dispatch exercises, as the dependency inventory names it.
    pub(crate) fn effect(self) -> Option<&'static str> {
        Some(match self {
            Self::PrintOrFail | Self::Print => "io.stdout",
            Self::PrintError => "io.stderr",
            Self::WithFile | Self::ReadUpTo | Self::StreamFile => "fs.readFile",
            Self::ReadBytes | Self::TryReadBytes => "fs.read",
            Self::TakeUpTo | Self::CancelStream | Self::Length => return None,
        })
    }

    /// Names of this operation's I/O diagnostics, in `Site::io` order.
    pub(crate) fn io(self) -> &'static [&'static str] {
        match self {
            Self::PrintOrFail
            | Self::Print
            | Self::PrintError
            | Self::ReadUpTo
            | Self::ReadBytes
            | Self::TryReadBytes => &[""],
            Self::WithFile => &["acquire", "join", "release"],
            Self::StreamFile => &["acquire", "read", "join", "release"],
            Self::TakeUpTo | Self::CancelStream | Self::Length => &[],
        }
    }

    /// Number of static argument or move diagnostics in `Site::checks`.
    pub(crate) fn checks(self) -> usize {
        match self {
            Self::ReadUpTo | Self::StreamFile | Self::CancelStream => 1,
            Self::TakeUpTo => 2, // the bound, then the consumed stream
            _ => 0,
        }
    }
}

pub(crate) struct Site<'a> {
    pub(crate) op: Op,
    pub(crate) failure: usize,
    /// Lexical file scope of `withFile` and `readUpTo`.
    pub(crate) scope: usize,
    /// Last step that can use this site's value. No step runs twice, so the
    /// launcher frees the value when a later site makes another.
    pub(crate) last_use: usize,
    pub(crate) io: Vec<Template<'a>>,
    pub(crate) checks: Vec<Diagnostic<'a>>,
}

pub(crate) struct Provider<'a> {
    pub(crate) result: ResultLayout<'a>,
    pub(crate) allowed: u8,
    /// Exact read keys of every reachable package ceiling.
    pub(crate) packages: Vec<Vec<&'a [u8]>>,
    pub(crate) preflight: Vec<Diagnostic<'a>>,
    pub(crate) entry_error: Option<Template<'a>>,
    pub(crate) literals: Vec<&'a str>,
    pub(crate) sites: Vec<Option<Site<'a>>>,
}

/// A published value. `Unit` occupies no ABI word; byte values are handles
/// into the invocation's table.
#[derive(Clone, Copy)]
pub(crate) enum Value {
    Unit,
    Word(Kind),
    Bytes,
    Chunks,
}

impl Value {
    pub(crate) fn encode(self) -> u8 {
        match self {
            Self::Unit => UNIT,
            Self::Word(kind) => kind as u8,
            Self::Bytes => BYTES,
            Self::Chunks => CHUNKS,
        }
    }

    fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            UNIT => Self::Unit,
            BYTES => Self::Bytes,
            CHUNKS => Self::Chunks,
            tag => match Kind::decode(tag)? {
                Kind::String => return None,
                kind => Self::Word(kind),
            },
        })
    }

    pub(crate) fn words(self) -> usize {
        usize::from(!matches!(self, Self::Unit))
    }
}

pub(crate) struct Field<'a> {
    pub(crate) name: &'a str,
    pub(crate) value: Value,
}

pub(crate) enum ResultLayout<'a> {
    Scalar { value: Value, returns_result: bool },
    Fields(Vec<Field<'a>>),
}

impl ResultLayout<'_> {
    pub(crate) fn words(&self) -> usize {
        match self {
            Self::Scalar {
                value,
                returns_result,
            } => value.words() + 2 * usize::from(*returns_result),
            Self::Fields(fields) => fields.iter().map(|field| field.value.words()).sum(),
        }
    }
}

fn diagnostic<'a>(cursor: &mut Cursor<'a>) -> Option<Diagnostic<'a>> {
    let pair = (cursor.text()?, cursor.text()?);
    (pair.0.is_empty() == pair.1.is_empty()).then_some(pair)
}

fn template<'a>(cursor: &mut Cursor<'a>) -> Option<Template<'a>> {
    let mut text = || cursor.text();
    let template = Template {
        message: [text()?, text()?],
        json: [text()?, text()?],
    };
    (template.json[0].starts_with('{') && template.json[1].ends_with('}')).then_some(template)
}

/// An original payload renders each stdio error in full, or none of them.
fn stdio_template<'a>(cursor: &mut Cursor<'a>) -> Option<Option<Template<'a>>> {
    let mut rendered = [("", ""); STDIO_ERRORS.len()];
    for diagnostic in &mut rendered {
        *diagnostic = self::diagnostic(cursor)?;
    }
    if rendered == [("", ""); STDIO_ERRORS.len()] {
        return Some(None);
    }
    let template = Template::split(STDIO_ERRORS[0], [rendered[0], rendered[1]])?;
    STDIO_ERRORS
        .iter()
        .zip(rendered)
        .all(|(&error, (message, json))| {
            let found = template.render(error);
            (found.0.as_str(), found.1.as_str()) == (message, json)
        })
        .then_some(Some(template))
}

impl<'a> Provider<'a> {
    /// `word` is the result kind in the launcher header; an original payload
    /// does not repeat it.
    pub(crate) fn decode(
        bytes: &'a [u8],
        word: Kind,
        slots: usize,
        failure_sites: usize,
    ) -> Option<Self> {
        let extended = bytes.first() == Some(&EXTENDED);
        let mut cursor = Cursor(&bytes[usize::from(extended)..]);
        let result = match cursor.byte()? {
            tag if tag <= UNIT_RESULT | RETURNS_RESULT => ResultLayout::Scalar {
                value: if tag & UNIT_RESULT != 0 {
                    Value::Unit
                } else if extended {
                    Value::decode(cursor.byte()?)?
                } else {
                    Value::Word(word)
                },
                returns_result: tag & RETURNS_RESULT != 0,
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
                    let value = Value::decode(cursor.byte()?)?;
                    fields.push(Field { name, value });
                }
                ResultLayout::Fields(fields)
            }
            _ => return None,
        };
        let allowed = cursor.byte()?;
        if allowed > STDOUT | STDERR {
            return None;
        }
        let mut packages = Vec::new();
        for _ in 0..if extended { cursor.number()? } else { 0 } {
            let mut keys = Vec::new();
            for _ in 0..cursor.number()? {
                let len = cursor.number()?;
                keys.push(cursor.take(len)?);
            }
            packages.push(keys);
        }
        let mut preflight = Vec::new();
        for mask in 0..BINDINGS {
            // Stdio preflight does not depend on the file binding.
            preflight.push(if extended || mask < usize::from(FILES) {
                diagnostic(&mut cursor)?
            } else {
                preflight[mask - usize::from(FILES)]
            });
        }
        let entry_error = if extended {
            match cursor.byte()? {
                0 => None,
                1 => Some(template(&mut cursor)?),
                _ => return None,
            }
        } else {
            stdio_template(&mut cursor)?
        };
        if entry_error.is_some()
            != matches!(
                result,
                ResultLayout::Scalar {
                    returns_result: true,
                    ..
                }
            )
        {
            return None;
        }
        let count = cursor.number()?;
        let mut literals = Vec::new();
        for _ in 0..count {
            literals.push(cursor.text()?);
        }
        let mut sites = Vec::new();
        for _ in 1..slots {
            let tag = cursor.byte()?;
            if tag == 0 {
                sites.push(None);
                continue;
            }
            let op = Op::decode(tag).filter(|op| extended || op.is_stdio())?;
            let failure = cursor.number()?;
            if failure >= failure_sites {
                return None;
            }
            if !extended {
                // Modeled writes reach a diagnostic only through the entry error.
                let template = stdio_template(&mut cursor)?;
                if template.is_some() != (op == Op::PrintOrFail) {
                    return None;
                }
                sites.push(Some(Site {
                    op,
                    failure,
                    scope: 0,
                    last_use: 0,
                    io: vec![template.unwrap_or(Template::EMPTY)],
                    checks: Vec::new(),
                }));
                continue;
            }
            let scope = cursor.number()?;
            let last_use = if op.makes_value() {
                cursor.number()?
            } else {
                0
            };
            let mut io = Vec::new();
            for _ in op.io() {
                io.push(template(&mut cursor)?);
            }
            let mut checks = Vec::new();
            for _ in 0..op.checks() {
                checks.push(diagnostic(&mut cursor).filter(|check| !check.0.is_empty())?);
            }
            sites.push(Some(Site {
                op,
                failure,
                scope,
                last_use,
                io,
                checks,
            }));
        }
        cursor.0.is_empty().then_some(Self {
            result,
            allowed,
            packages,
            preflight,
            entry_error,
            literals,
            sites,
        })
    }
}
